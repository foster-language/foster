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

fn inline(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    prepared: &NativeFunction,
    arguments: &[ClifValue],
    backend: &NativeBackend<'_>,
) -> Result<ClifValue, FosterError> {
    let body = &prepared.ir;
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
            let result = super::lowering::lower_native_instruction(
                builder,
                module,
                &entry.instruction,
                NativeLowering {
                    function: body,
                    ownership: &prepared.ownership()[index][position],
                    values: &values,
                    homes: &homes,
                    mutable_parameter_homes: &prepared.mutable_parameter_homes,
                    backend,
                    inline_aggregates,
                },
            )?;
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

/// The code guard also excludes reference adapters and foreign/unknown targets.
/// The descriptor guard proves the capture layout independently of code folding.
pub(super) fn guarded(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    code: ClifValue,
    environment: ClifValue,
    ordinary: &[ClifValue],
    signature: &ir::Signature,
    backend: &NativeBackend<'_>,
) -> Result<Option<cranelift_codegen::ir::Block>, FosterError> {
    if !backend.callable_specialization {
        return Ok(None);
    }
    let mut candidates = Vec::new();
    for ((layout, adapter), thunk) in ordered_entries(backend.callable_thunks) {
        if adapter.is_some() {
            continue;
        }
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
        if actual.parameters[captures.len()..] != signature.parameters
            || actual.result != signature.result
        {
            continue;
        }
        let prepared = backend
            .prepared_functions
            .iter()
            .find(|p| p.instance.ir_function == target)
            .unwrap();
        candidates.push((!inlineable(prepared), layout, thunk));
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
    for (_, layout, thunk) in candidates {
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
        let value = invoke(builder, module, layout, environment, ordinary, backend)?;
        builder.ins().jump(done, &[value.into()]);
        builder.switch_to_block(next);
    }
    Ok(Some(done))
}
