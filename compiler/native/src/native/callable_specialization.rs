//! Bounded, guarded specialization of the existing callable ABI. Environments
//! remain owned by their original wrappers; no capture is moved or shortened.
use super::*;

fn scalar(ty: NativeType) -> bool {
    matches!(
        ty,
        NativeType::Unit
            | NativeType::Bool
            | NativeType::Int
            | NativeType::Float
            | NativeType::Byte
            | NativeType::CodePoint
    )
}

pub(super) fn inlineable(prepared: &NativeFunction) -> bool {
    let body = &prepared.ir;
    if !prepared.mutable_parameter_homes.is_empty()
        || !body.values.iter().copied().all(scalar)
        || body
            .blocks
            .iter()
            .map(|b| b.instructions.len() + 1)
            .sum::<usize>()
            > 32
        || !body
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .all(|e| match &e.instruction {
                ir::Instruction::Constant { .. }
                | ir::Instruction::Unary { .. }
                | ir::Instruction::Binary { .. }
                | ir::Instruction::IntegerExtend { .. } => true,
                ir::Instruction::RuntimeCall { helper, .. } => *helper == abi::CANCELLATION_POINT,
                ir::Instruction::Portable(
                    Instruction::Move { .. }
                    | Instruction::Drop { .. }
                    | Instruction::LoadConstant { .. }
                    | Instruction::Unary { .. }
                    | Instruction::Binary { .. },
                ) => true,
                _ => false,
            })
    {
        return false;
    }
    bounded_acyclic(body)
}

/// Code growth is bounded independently of the ownership proof.
pub(super) fn borrowed_inlineable(prepared: &NativeFunction) -> bool {
    prepared.mutable_parameter_homes.is_empty()
        && prepared.ir.blocks.len() <= 8
        && prepared
            .ir
            .blocks
            .iter()
            .map(|b| b.instructions.len() + 1)
            .sum::<usize>()
            <= 32
        && bounded_acyclic(&prepared.ir)
}

fn bounded_acyclic(body: &ir::Function) -> bool {
    // Bounded acyclic regions only. Keep every original poll, including entry.
    fn visit(body: &ir::Function, index: usize, state: &mut [u8]) -> bool {
        if state[index] != 0 {
            return state[index] == 2;
        }
        state[index] = 1;
        let targets = match body.blocks[index].terminator {
            ir::Terminator::Jump { target, .. } => vec![target],
            ir::Terminator::Branch {
                then_target,
                else_target,
                ..
            } => vec![then_target, else_target],
            _ => vec![],
        };
        if !targets
            .into_iter()
            .all(|b| visit(body, b.0 as usize, state))
        {
            return false;
        }
        state[index] = 2;
        true
    }
    let mut state = vec![0; body.blocks.len()];
    (0..body.blocks.len()).all(|i| visit(body, i, &mut state))
}

pub(super) fn inline(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    prepared: &NativeFunction,
    arguments: &[ClifValue],
    backend: &NativeBackend<'_>,
) -> Result<ClifValue, FosterError> {
    inline_body(builder, module, prepared, arguments, backend, None, None)
}

/// The caller's surviving owner and failure path protect the non-owning view.
/// Only call sites already admitted by borrowed_callees may use this entry.
pub(super) fn inline_borrowed(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    prepared: &NativeFunction,
    arguments: &[ClifValue],
    backend: &NativeBackend<'_>,
    view: &super::borrowed_callees::View,
) -> Result<ClifValue, FosterError> {
    inline_body(
        builder,
        module,
        prepared,
        arguments,
        backend,
        Some(view),
        None,
    )
}

pub(super) fn inline_unique(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    prepared: &NativeFunction,
    arguments: &[ClifValue],
    backend: &NativeBackend<'_>,
    plan: &super::unique_inlining::Plan,
) -> Result<ClifValue, FosterError> {
    inline_body(
        builder,
        module,
        prepared,
        arguments,
        backend,
        None,
        Some(plan),
    )
}

#[allow(clippy::too_many_arguments)]
fn inline_body(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    prepared: &NativeFunction,
    arguments: &[ClifValue],
    backend: &NativeBackend<'_>,
    view: Option<&super::borrowed_callees::View>,
    unique: Option<&super::unique_inlining::Plan>,
) -> Result<ClifValue, FosterError> {
    let body = &prepared.ir;
    let caller_cleanup = builder.cleanup().to_vec();
    let caller_promoted = builder.promoted_records.clone();
    let caller_constructor = builder.promote_constructor;
    builder.promote_constructor = false;
    let word = module.target_config().pointer_type();
    let mut values = body
        .captures
        .iter()
        .map(|c| c.value)
        .chain(body.parameters.iter().copied())
        .zip(arguments.iter().copied())
        .collect::<HashMap<_, _>>();
    for seed in &body.entry_seeds {
        let ty = body.value_type(*seed);
        let zero = if ty == NativeType::Float {
            builder.ins().f64const(0.0)
        } else {
            builder.ins().iconst(cranelift_type(ty, word), 0)
        };
        values.insert(*seed, zero);
    }
    let blocks = body
        .blocks
        .iter()
        .map(|b| {
            let block = builder.create_block();
            for v in &b.parameters {
                builder.append_block_param(block, cranelift_type(body.value_type(*v), word));
            }
            block
        })
        .collect::<Vec<_>>();
    let done = builder.create_block();
    builder.append_block_param(done, cranelift_type(body.signature.result, word));
    let inputs = body
        .entry_arguments
        .iter()
        .map(|v| values[v].into())
        .collect::<Vec<_>>();
    builder.ins().jump(blocks[body.entry.0 as usize], &inputs);
    let homes = HashMap::new();
    let inline_aggregates = &backend.inline_aggregates[&prepared.instance.ir_function];
    for (index, block) in body.blocks.iter().enumerate() {
        builder.switch_to_block(blocks[index]);
        for (v, lowered) in block
            .parameters
            .iter()
            .zip(builder.block_params(blocks[index]).to_vec())
        {
            values.insert(*v, lowered);
        }
        for (position, entry) in block.instructions.iter().enumerate() {
            builder.promoted_records = caller_promoted.clone();
            if let Some(plan) = unique
                && caller_promoted.contains(&values[&plan.root])
            {
                builder
                    .promoted_records
                    .extend(plan.aliases.iter().filter_map(|v| values.get(v).copied()));
                builder
                    .reference_facts
                    .private_records
                    .extend(&builder.promoted_records);
            }
            let mut effects = unique.map_or_else(
                || prepared.ownership()[index][position].clone(),
                |plan| plan.ownership[index][position].clone(),
            );
            if unique.is_some() {
                let mut cleanup = effects
                    .failure
                    .releases
                    .iter()
                    .map(|r| {
                        let OwnershipSource::Value(value) = r.source else {
                            unreachable!()
                        };
                        (
                            super::cleanup::CleanupSource::Value(values[&value]),
                            backend.release_thunks[&r.layout],
                        )
                    })
                    .collect::<Vec<_>>();
                cleanup.extend_from_slice(&caller_cleanup);
                builder.set_cleanup(cleanup);
            }
            let release_elided = view.is_some_and(|view| view.release_elided(&effects));
            if let Some(view) = view {
                view.apply(&mut effects);
            }
            let result = if unique.is_some_and(|plan| plan.copies.contains(&(index, position))) {
                let ir::Instruction::Portable(Instruction::CopyOnWrite { source, .. }) =
                    entry.instruction
                else {
                    unreachable!()
                };
                Some(values[&source])
            } else {
                super::lowering::lower_native_instruction(
                    builder,
                    module,
                    &entry.instruction,
                    NativeLowering {
                        function: body,
                        ownership: &effects,
                        values: &values,
                        homes: &homes,
                        mutable_parameter_homes: &prepared.mutable_parameter_homes,
                        scalar_snapshots: &prepared.scalar_snapshots,
                        known_predicate: None,
                        backend,
                        inline_aggregates,
                    },
                )?
            };
            if release_elided || unique.is_some_and(|plan| plan.drops.contains(&(index, position)))
            {
                propagate_native_failure(builder, module)?;
            }
            if let Some(result) = result {
                for v in entry.destinations() {
                    values.insert(v, result);
                }
            }
        }
        if let ir::Terminator::Return(value) = block.terminator {
            builder.ins().jump(done, &[values[&value].into()]);
        } else {
            lower_native_terminator(builder, &block.terminator, &blocks, &values);
        }
    }
    builder.switch_to_block(done);
    builder.set_cleanup(caller_cleanup);
    builder.promoted_records = caller_promoted;
    builder.promote_constructor = caller_constructor;
    Ok(builder.block_params(done)[0])
}

/// Invoke exactly as the ordinary thunk does: retain managed captures for this
/// invocation and let the original callee release them. The environment stays live.
pub(super) fn invoke(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    layout: LayoutId,
    environment: ClifValue,
    ordinary: &[ClifValue],
    backend: &NativeBackend<'_>,
) -> Result<ClifValue, FosterError> {
    let LayoutKind::Closure {
        function,
        specialization,
        ..
    } = &backend.ir.layouts.get(layout).kind
    else {
        unreachable!()
    };
    let target = backend.ir.instances[&SpecializationKey {
        function: *function,
        substitutions: specialization.clone(),
    }];
    let PhysicalKind::Closure { captures, .. } = &backend.objects.layouts.physical.get(layout).kind
    else {
        unreachable!()
    };
    let mut arguments = Vec::new();
    for field in captures {
        let value = load_physical_value(builder, module, environment, field.offset, field.value);
        if let Some(pointee) = field.value.pointee
            && backend.objects.layouts.is_managed(pointee)
        {
            backend.objects.retain(builder, value, pointee);
        }
        arguments.push(value);
    }
    arguments.extend_from_slice(ordinary);
    if backend.callable_specialization {
        let prepared = backend
            .prepared_functions
            .iter()
            .find(|p| p.instance.ir_function == target)
            .unwrap();
        if inlineable(prepared) {
            let value = inline(builder, module, prepared, &arguments, backend)?;
            // Keep the call-completion failure boundary even after its body is inlined.
            propagate_native_failure(builder, module)?;
            return Ok(value);
        }
    }
    super::call_regions::call(builder, module, target, arguments, backend)
}

/// A private scalar snapshot whose ABI address may never be needed.
#[derive(Clone, Copy)]
pub(super) struct ArgumentSnapshot {
    pub(super) value: ClifValue,
    pub(super) ty: NativeType,
}

/// Keep address-taking outside the caller's loop, including after machine LICM.
/// This helper owns only POD temporaries. The caller retains its original call
/// completion boundary and all managed argument/result cleanup obligations.
pub(super) fn snapshot_call(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    code: ClifValue,
    environment: ClifValue,
    ordinary: &[Option<ClifValue>],
    snapshots: &[Option<ArgumentSnapshot>],
    expected: &ir::Signature,
) -> Result<ClifValue, FosterError> {
    // Keep the environment and ordinary arguments in their original ABI
    // positions; the extra code pointer follows them rather than displacing them.
    let mut parameters = vec![NativeType::Opaque];
    parameters.extend(
        expected
            .parameters
            .iter()
            .zip(snapshots)
            .map(|(ty, snapshot)| snapshot.map_or(*ty, |snapshot| snapshot.ty)),
    );
    parameters.push(NativeType::Opaque);
    let helper_signature = signature(
        module,
        &ir::Signature {
            parameters,
            result: expected.result,
        },
    );
    let name = format!(
        "foster_snapshot_call_{}",
        module.declarations().get_functions().count()
    );
    let id = module
        .declare_function(&name, Linkage::Local, &helper_signature)
        .map_err(|error| native_error(format!("cannot declare snapshot call: {error}")))?;
    let mut context = module.make_context();
    context.func.signature = helper_signature;
    let mut frontend = FunctionBuilderContext::new();
    {
        let mut body = cranelift_frontend::FunctionBuilder::new(&mut context.func, &mut frontend);
        let entry = body.create_block();
        body.append_block_params_for_function_params(entry);
        body.switch_to_block(entry);
        let inputs = body.block_params(entry).to_vec();
        let word = module.target_config().pointer_type();
        let mut arguments = vec![inputs[0]];
        for (input, snapshot) in inputs[1..inputs.len() - 1].iter().zip(snapshots) {
            if let Some(snapshot) = snapshot {
                let size = cranelift_type(snapshot.ty, word).bytes();
                let slot = body.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    size,
                    size.trailing_zeros() as u8,
                ));
                body.ins().stack_store(word, *input, slot, 0);
                arguments.push(body.ins().stack_addr(word, slot, 0));
            } else {
                arguments.push(*input);
            }
        }
        let mut parameters = vec![NativeType::Opaque];
        parameters.extend_from_slice(&expected.parameters);
        let abi = signature(
            module,
            &ir::Signature {
                parameters,
                result: expected.result,
            },
        );
        let abi = body.import_signature(abi);
        let call = body
            .ins()
            .call_indirect(abi, *inputs.last().unwrap(), &arguments);
        let result = body.inst_results(call)[0];
        body.ins().return_(&[result]);
        body.seal_all_blocks();
        body.finalize(module.target_config());
    }
    module.plan_function(id, &mut context)?;
    module.clear_context(&mut context);
    let target = module.declare_func_in_func(id, builder.func);
    let mut arguments = vec![environment];
    arguments.extend(ordinary.iter().zip(snapshots).map(|(ordinary, snapshot)| {
        snapshot.map_or_else(
            || ordinary.expect("ordinary argument or snapshot"),
            |snapshot| snapshot.value,
        )
    }));
    arguments.push(code);
    let call = builder.ins().call(target, &arguments);
    Ok(builder.inst_results(call)[0])
}

/// The code guard proves the exact ordinary or reference-adapter entry.
/// The descriptor guard proves the capture layout independently of code folding.
pub(super) fn guarded(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    code: ClifValue,
    environment: ClifValue,
    ordinary: &[Option<ClifValue>],
    signature: &ir::Signature,
    snapshots: &[Option<ArgumentSnapshot>],
    backend: &NativeBackend<'_>,
) -> Result<Option<cranelift_codegen::ir::Block>, FosterError> {
    if !backend.callable_specialization {
        return Ok(None);
    }
    let mut candidates = Vec::new();
    for ((layout, adapter), thunk) in ordered_entries(backend.callable_thunks) {
        let LayoutKind::Closure {
            function,
            specialization,
            captures,
        } = &backend.ir.layouts.get(layout).kind
        else {
            continue;
        };
        let target = backend.ir.instances[&SpecializationKey {
            function: *function,
            substitutions: specialization.clone(),
        }];
        let actual = &backend.ir.function_types[&target];
        let ordinary_types = &actual.parameters[captures.len()..];
        let expected = if let Some(callable) = adapter {
            let Some(expected) = super::thunks::reference_callable_signature(
                backend.objects.layouts,
                callable,
                ordinary_types,
                actual.result,
            )?
            else {
                continue;
            };
            expected
        } else {
            ordinary_types.to_vec()
        };
        if expected != signature.parameters || actual.result != signature.result {
            continue;
        }
        // Reference-taking targets use the original ABI through snapshot_call.
        // Their adaptation must not introduce an address into the fast caller.
        if snapshots
            .iter()
            .zip(&expected)
            .zip(ordinary_types)
            .any(|((snapshot, expected), actual)| snapshot.is_some() && expected == actual)
        {
            continue;
        }
        let prepared = backend
            .prepared_functions
            .iter()
            .find(|p| p.instance.ir_function == target)
            .unwrap();
        candidates.push((
            !inlineable(prepared),
            layout,
            thunk,
            ordinary_types.to_vec(),
        ));
    }
    candidates.sort_by_key(|c| (c.0, c.1));
    // Avoid a long dispatch chain at megamorphic sites. Scalar inline candidates
    // still get a bounded fast path; every other target uses the original ABI.
    if candidates.len() > 4 && builder.allocation_region.is_none() {
        candidates.retain(|c| !c.0);
        candidates.truncate(4);
    }
    if builder.allocation_region.is_some() {
        candidates.truncate(16);
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    let word = module.target_config().pointer_type();
    let done = builder.create_block();
    builder.append_block_param(done, cranelift_type(signature.result, word));
    for (_, layout, thunk, actual) in candidates {
        let next = builder.create_block();
        let check = builder.create_block();
        let selected = builder.create_block();
        let thunk = module.declare_func_in_func(thunk, builder.func);
        let expected = builder.ins().func_addr(word, thunk);
        let matches = builder.ins().icmp(IntCC::Equal, code, expected);
        builder.ins().brif(matches, check, &[], next, &[]);
        builder.switch_to_block(check);
        let descriptor = builder.ins().load(
            word,
            MemFlagsData::trusted(),
            environment,
            backend.objects.layouts.physical.header().descriptor_offset as i32,
        );
        let expected =
            module.declare_data_in_func(backend.objects.descriptors[&layout], builder.func);
        let expected = builder.ins().symbol_value(word, expected);
        let matches = builder.ins().icmp(IntCC::Equal, descriptor, expected);
        builder.ins().brif(matches, selected, &[], next, &[]);
        builder.switch_to_block(selected);
        // Reproduce the selected thunk's entry loads and ownership transfer.
        // Managed snapshots are retained here and released by the callee, just
        // like captures loaded by invoke; the original slots stay borrowed.
        let mut adapted = Vec::with_capacity(ordinary.len());
        for (((input, expected), actual), snapshot) in ordinary
            .iter()
            .zip(&signature.parameters)
            .zip(actual)
            .zip(snapshots)
        {
            let value = if let Some(snapshot) = snapshot {
                debug_assert_ne!(*expected, actual);
                snapshot.value
            } else {
                let input = input.expect("ordinary argument or scalar snapshot");
                if *expected != actual {
                    builder.ins().load(
                        cranelift_type(actual, word),
                        MemFlagsData::trusted(),
                        input,
                        0,
                    )
                } else {
                    input
                }
            };
            if *expected != actual {
                if let Some(layout) = backend.objects.layouts.managed_layout(actual) {
                    backend.objects.retain(builder, value, layout);
                }
            }
            adapted.push(value);
        }
        let value = invoke(builder, module, layout, environment, &adapted, backend)?;
        builder.ins().jump(done, &[value.into()]);
        builder.switch_to_block(next);
    }
    Ok(Some(done))
}
