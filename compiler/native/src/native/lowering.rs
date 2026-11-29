//! Lower native IR blocks, patterns, and instructions to Cranelift.
use super::{
    ClifValue, FloatCC, FosterError, FunctionBuilder, HashMap, HashSet, InstBuilder, IntCC,
    LayoutKind, LayoutRegistry, MemFlagsData, Module, NativeBackend, NativeFunction,
    NativeLowering, NativeType, ObjectRuntime, Pattern, PatternSubject, PhysicalKind,
    PhysicalModule, ScalarKind, StackSlotData, StackSlotKind, UnaryOp, ValueLayout, ValueSemantic,
    abi, cranelift_type, fail_if, ir, load_physical_value, lower_binary, lower_native_terminator,
    lower_portable_native, lower_result_error_conversion, native_error, propagate_native_failure,
    runtime_call, store_physical_value, types, zero_i64,
};

pub(super) fn lower_native_ir(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    prepared: &NativeFunction,
    backend: &NativeBackend<'_>,
    result_constructor: Option<ir::Value>,
    regional_body: bool,
    version: Option<&super::loop_versioning::Version>,
) -> Result<(), FosterError> {
    let function = &prepared.ir;
    builder.memory_effects.unit_result = function.signature.result == NativeType::Unit;
    let rc = if backend.ownership_optimization {
        super::rc_elision::extended_plan(prepared)
    } else {
        super::rc_elision::plan(prepared)
    };
    let unique_entry = backend
        .unique_entry
        .filter(|(id, _)| *id == prepared.instance.ir_function);
    let specialized_uniqueness = if let Some((_, parameter)) = unique_entry {
        super::uniqueness::plan_with_entry(
            prepared,
            backend.ir.layouts,
            &rc,
            backend.uniqueness_summaries,
            Some(parameter),
        )
    } else {
        super::uniqueness::Plan::default()
    };
    let uniqueness = if unique_entry.is_some() {
        &specialized_uniqueness
    } else {
        backend
            .uniqueness_plans
            .get(&prepared.instance.ir_function)
            .unwrap_or(&specialized_uniqueness)
    };
    let mut forwarded_sites = 0;
    let private_records = super::record_promotion::private_values(prepared, uniqueness, backend);
    let mut borrowed_inline_sites = 0;
    let mut unique_inline_sites = 0;
    let mut stored_scalar_homes = super::optimization::addressable_homes(function);
    stored_scalar_homes.extend(&prepared.mutable_parameter_homes);
    let snapshot_values = prepared
        .scalar_snapshots
        .values()
        .copied()
        .collect::<HashSet<_>>();
    let snapshot_homes = snapshot_values
        .iter()
        .filter_map(|value| function.values.hint(value.index()))
        .collect::<HashSet<_>>();
    let placement = &backend.result_placements[&prepared.instance.ir_function];
    let inline = &backend.inline_aggregates[&prepared.instance.ir_function];
    let arena = &backend.scope_arenas[&prepared.instance.ir_function];
    let borrowed_view = backend
        .borrowed_entry
        .filter(|id| *id == prepared.instance.ir_function)
        .and_then(|id| backend.borrowed_analysis.bodies.get(&id));
    let borrowed_calls = if result_constructor.is_none() && borrowed_view.is_none() {
        backend
            .borrowed_analysis
            .callers
            .get(&prepared.instance.ir_function)
    } else {
        None
    };
    let borrowed_retains = borrowed_calls.map(|calls| &calls.retains);

    // Address-taken locals are memory-backed. A call can replace an aggregate
    // as well as mutate a scalar without producing a new SSA definition.
    let referenced_homes = function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter_map(|entry| match &entry.instruction {
            ir::Instruction::Portable(ir::PortableInstruction::MakeWholeReference {
                object,
                ..
            }) => function.values.hint(object.index()),
            _ => None,
        })
        .collect::<HashSet<_>>();
    let mutable_parameter_homes = &prepared.mutable_parameter_homes;
    let pointer_type = module.target_config().pointer_type();
    let homes = prepared
        .home_types
        .iter()
        .filter(|(home, _)| !snapshot_homes.contains(home))
        .map(|(home, ty)| {
            let lowered = cranelift_type(*ty, pointer_type);
            let size = lowered.bytes();
            let align_shift = u8::try_from(size.trailing_zeros()).unwrap_or(0);
            let slot = builder.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                size,
                align_shift,
            ));
            (*home, slot)
        })
        .collect::<HashMap<_, _>>();
    let prologue = builder.create_block();
    builder.append_block_params_for_function_params(prologue);
    let blocks = function
        .blocks
        .iter()
        .map(|block| {
            let lowered = builder.create_block();
            for parameter in &block.parameters {
                builder.append_block_param(
                    lowered,
                    cranelift_type(function.value_type(*parameter), pointer_type),
                );
            }
            lowered
        })
        .collect::<Vec<_>>();

    builder.switch_to_block(prologue);
    if arena.size != 0 {
        let slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            arena.size,
            arena.align.trailing_zeros() as u8,
        ));
        for object in &arena.slots {
            let address = builder
                .ins()
                .stack_addr(pointer_type, slot, object.offset as i32);
            builder
                .inline_destinations
                .insert(object.constructor, address);
        }
    }
    for cluster in &inline.clusters {
        let slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            cluster.size,
            cluster.align.trailing_zeros() as u8,
        ));
        for &(object, offset) in &cluster.objects {
            let address = builder.ins().stack_addr(pointer_type, slot, offset as i32);
            builder.inline_destinations.insert(object, address);
        }
    }
    // Initialize each storage home once, before installing incoming arguments.
    // Synthetic SSA seeds must never overwrite those arguments.
    for (home, ty) in &prepared.home_types {
        if !homes.contains_key(home) {
            continue;
        }
        let zero = match *ty {
            NativeType::Float => builder.ins().f64const(0.0),
            _ => builder.ins().iconst(cranelift_type(*ty, pointer_type), 0),
        };
        builder
            .ins()
            .stack_store(pointer_type, zero, homes[home], 0);
    }
    let mut function_parameters = builder.block_params(prologue).to_vec();
    if regional_body {
        builder.allocation_region = Some(
            function_parameters
                .pop()
                .expect("borrowed allocation region"),
        );
        builder.region_layouts = backend.call_regions.layouts.clone();
    }
    if let Some(constructor) = result_constructor {
        builder.result_destination = Some((
            constructor,
            function_parameters.pop().expect("result destination"),
        ));
    }
    builder.failure_state = Some(function_parameters.pop().expect("hidden execution context"));
    builder.context_is_shared = true;
    let local_tables = super::table_borrows::local_tables(builder, module, function, backend)?;
    if function.parameters.len() != function_parameters.len() {
        return Err(native_error(format!(
            "native function `{}` has inconsistent parameter lowering",
            function.name
        )));
    }
    let mut values = function
        .parameters
        .iter()
        .copied()
        .zip(function_parameters)
        .collect::<HashMap<_, _>>();
    let logical = prepared.logical_signature();
    if logical.captures.len() + logical.parameters.len() == function.parameters.len() {
        for (value, parameter) in function.parameters[logical.captures.len()..]
            .iter()
            .zip(&logical.parameters)
        {
            if parameter.mode != crate::ast::ParameterMode::Borrow {
                continue;
            }
            // Scalar-reference legalization retains a Reference in the logical schema.
            let pointee = match &parameter.ty {
                super::ExecutableType::Reference(inner) => inner.as_ref(),
                ty => ty,
            };
            let reference = match function.value_type(*value) {
                NativeType::Opaque => true,
                NativeType::Object(layout) => matches!(&backend.ir.layouts.get(layout).kind,
                    LayoutKind::Pointer { pointee: actual, ownership: crate::codegen::layout::Ownership::Borrowed }
                    if actual == pointee),
                _ => false,
            };
            if !reference {
                continue;
            }
            let ty = match pointee {
                super::ExecutableType::Integer => types::I64,
                super::ExecutableType::Float => types::F64,
                super::ExecutableType::Bool | super::ExecutableType::Byte => types::I8,
                super::ExecutableType::CodePoint => types::I32,
                _ => continue,
            };
            builder
                .reference_facts
                .stable_borrows
                .insert(values[value], ty);
        }
    }
    let known_predicate = version.map(|version| {
        let NativeType::Object(layout) = function.value_type(version.parameter) else {
            unreachable!()
        };
        let PhysicalKind::Callable {
            environment_offset, ..
        } = backend.objects.layouts.physical.get(layout).kind
        else {
            unreachable!()
        };
        let environment = builder.ins().load(
            pointer_type,
            MemFlagsData::trusted(),
            values[&version.parameter],
            environment_offset as i32,
        );
        super::loop_versioning::KnownPredicate {
            aliases: &version.aliases,
            layout: version.layout,
            environment,
        }
    });
    for seed in &function.entry_seeds {
        let ty = function.value_type(*seed);
        let value = match ty {
            NativeType::Float => builder.ins().f64const(0.0),
            _ => builder.ins().iconst(cranelift_type(ty, pointer_type), 0),
        };
        values.insert(*seed, value);
    }
    for value in function.parameters.iter().chain(&function.entry_seeds) {
        if let Some(slot) = function
            .values
            .hint(value.index())
            .and_then(|home| homes.get(&home).copied())
        {
            builder
                .ins()
                .stack_store(pointer_type, values[value], slot, 0);
        }
    }
    let entry_arguments = function
        .entry_arguments
        .iter()
        .map(|value| values[value].into())
        .collect::<Vec<_>>();
    builder
        .ins()
        .jump(blocks[function.entry.0 as usize], &entry_arguments);

    let mut window_joins = Vec::new();
    for (index, block) in function.blocks.iter().enumerate() {
        let lowered_block = blocks[index];
        builder.switch_to_block(lowered_block);
        for (parameter, lowered) in block
            .parameters
            .iter()
            .zip(builder.block_params(lowered_block).to_vec())
        {
            values.insert(*parameter, lowered);
            if let Some(slot) = function
                .values
                .hint(parameter.index())
                .and_then(|home| homes.get(&home).copied())
            {
                builder.ins().stack_store(pointer_type, lowered, slot, 0);
            }
        }
        if backend.fixed_windows
            && pointer_type == types::I64
            && referenced_homes.is_empty()
            && homes.is_empty()
        {
            super::affine_window::emit(builder, prepared, index, &blocks, &values, backend);
        }
        let window =
            (backend.fixed_windows && pointer_type == types::I64 && referenced_homes.is_empty())
                .then(|| super::strided_window::plan(prepared, index, backend.ir.physical_layouts))
                .flatten();
        if window.as_ref().is_some_and(|p| p.adjacent()) && homes.is_empty() {
            super::count_window::emit(builder, module, prepared, index, &blocks, &values, backend)?;
        }
        let end = block.instructions.len();
        let start = window.as_ref().map_or(end, |plan| plan.start);
        let mut fast = None;
        let mut join = None;
        let mut checked_loop = None;
        // Emit the ordinary prefix once, then both versions of the eligible suffix.
        for position in 0..end + (end - start) {
            if position == 1
                && backend.fixed_windows
                && window.is_none()
                && pointer_type == types::I64
                && homes.is_empty()
                && referenced_homes.is_empty()
            {
                checked_loop = super::checked_record_loop::enter(
                    builder,
                    prepared,
                    index,
                    &mut values,
                    backend,
                );
            }
            if position == start
                && let Some(plan) = &window
            {
                fast = Some(plan.guard(builder, &values));
            }
            if position == end
                && let Some(path) = fast.take()
            {
                join = Some(path.begin_checked(builder, &block.instructions[start..], &values));
            }
            let instruction_index = if position < end {
                position
            } else {
                start + position - end
            };
            let instruction = &block.instructions[instruction_index];
            builder.promoted_records = uniqueness
                .records
                .get(&(index, instruction_index))
                .into_iter()
                .flatten()
                .filter(|v| private_records.contains(v))
                .filter_map(|v| values.get(v).copied())
                .collect();
            builder.reference_facts.private_records.extend(
                private_records
                    .iter()
                    .filter_map(|v| values.get(v).copied()),
            );
            builder.promote_constructor = instruction
                .destinations()
                .iter()
                .any(|v| private_records.contains(v))
                && matches!(
                    instruction.instruction,
                    ir::Instruction::Portable(ir::PortableInstruction::MakeRecord { .. })
                );
            if instruction_index == 1
                && backend.fixed_windows
                && pointer_type == types::I64
                && referenced_homes.is_empty()
                && let Some(plan) =
                    super::fixed_window::plan(prepared, index, backend.ir.physical_layouts)
            {
                plan.emit(builder, module, &values, backend.ir.layouts)?;
            }
            let previous_region = builder.allocation_region;
            if !regional_body
                && instruction.destinations().iter().any(|v| {
                    !placement.calls.contains_key(v)
                        && backend
                            .call_regions
                            .sites
                            .get(&prepared.instance.ir_function)
                            .is_some_and(|sites| sites.contains(v))
                })
            {
                builder.allocation_region =
                    Some(super::call_regions::create(builder, pointer_type));
            }
            for operand in instruction.operands() {
                if let Some(home) = function.values.hint(operand.index())
                    && referenced_homes.contains(&home)
                    && !snapshot_values.contains(&operand)
                {
                    let loaded = builder.ins().stack_load(
                        pointer_type,
                        cranelift_type(function.value_type(operand), pointer_type),
                        homes[&home],
                        0,
                    );
                    values.insert(operand, loaded);
                }
            }
            let mut effects =
                placement.omit_trivial_storage(&prepared.ownership()[index][instruction_index]);
            effects = inline.omit_trivial_storage(&effects);
            rc.apply(index, instruction_index, &mut effects);
            let borrowed_release = borrowed_view.is_some_and(|view| view.release_elided(&effects));
            if let Some(view) = borrowed_view {
                view.apply(&mut effects);
            }
            if borrowed_retains.is_some_and(|retains| retains.contains(&(index, instruction_index)))
            {
                effects.retain_result = None;
            }

            if instruction
                .destinations()
                .iter()
                .any(|v| placement.is_trivial_stack(*v) || inline.is_stack(*v))
            {
                effects.retain_result = None;
            }
            // An identity move replacing its own SSA owner transfers that token.
            // Addressable homes have a distinct release source and stay checked.
            if let ir::Instruction::Portable(ir::PortableInstruction::Move {
                source,
                destination,
            }) = &instruction.instruction
                && function.value_type(*source) == function.value_type(*destination)
                && let [release] = effects.overwrites.as_slice()
                && release.source == super::OwnershipSource::Value(*source)
                && effects.retain_result == Some(release.layout)
            {
                effects.retain_result = None;
                effects.overwrites.clear();
            }
            let effects = &effects;
            set_failure_path(
                builder,
                &effects.failure,
                &values,
                &homes,
                backend,
                placement,
                arena,
            );
            if instruction
                .destinations()
                .iter()
                .any(|value| prepared.scalar_snapshots.contains_key(value))
            {
                // This native-created reference is consumed only by its call.
                // The call materializes its address on fallback/reference paths.
                debug_assert!(matches!(
                    instruction.instruction,
                    ir::Instruction::Portable(ir::PortableInstruction::MakeWholeReference { .. })
                ));
                continue;
            }
            if let ir::Instruction::Portable(ir::PortableInstruction::MatchPattern {
                destination,
                subject,
                pattern,
                bindings,
            }) = &instruction.instruction
            {
                let ownership = effects
                    .pattern
                    .as_ref()
                    .expect("verified pattern ownership");
                let (matched, lowered_bindings) = lower_native_pattern(
                    builder,
                    module,
                    PatternSubject {
                        value: values[subject],
                        ty: function.value_type(*subject),
                    },
                    pattern,
                    backend.objects,
                    backend.ir.runtime_literal_indices,
                    backend,
                    ownership,
                )?;
                if lowered_bindings.len() != bindings.len() {
                    return Err(native_error(
                        "native pattern binding arity changed during lowering",
                    ));
                }
                lower_pattern_ownership(
                    builder,
                    module,
                    ownership.commit.as_ref().expect("verified pattern commit"),
                    matched,
                    &lowered_bindings,
                    backend.objects,
                )?;
                let mut results = vec![(*destination, matched)];
                for (binding, value) in bindings.iter().zip(lowered_bindings) {
                    // Failed bindings are null, so later frame cleanup can safely
                    // handle a branch whose other payload test did not match.
                    let ty = builder.func.dfg.value_type(value);
                    let zero = if ty == types::F64 {
                        builder.ins().f64const(0.0)
                    } else {
                        builder.ins().iconst(ty, 0)
                    };
                    let value = builder.ins().select(matched, value, zero);
                    results.push((*binding, value));
                }
                finish_native_results(
                    builder,
                    module,
                    function,
                    effects,
                    &results,
                    &mut values,
                    &homes,
                    &snapshot_values,
                    backend,
                    placement,
                    arena,
                )?;
                continue;
            }
            let projected = instruction
                .destinations()
                .first()
                .and_then(|v| inline.projections.get(v))
                .copied();
            let specialized = fast
                .as_ref()
                .and_then(|path| path.lower(builder, &instruction.instruction, &values));
            let stored = (backend.ownership_optimization && window.is_none())
                .then(|| {
                    super::stored_scalar::source(
                        prepared,
                        index,
                        instruction_index,
                        &stored_scalar_homes,
                        backend,
                    )
                })
                .flatten()
                .and_then(|source| values.get(&source).copied());
            let cached = checked_loop.as_ref().and_then(|plan| {
                instruction
                    .destinations()
                    .first()
                    .and_then(|value| plan.bindings.get(value))
                    .copied()
            });
            let result = if let Some(value) = cached.or(stored) {
                Some(value)
            } else if uniqueness.copies.contains(&(index, instruction_index)) {
                let ir::Instruction::Portable(ir::PortableInstruction::CopyOnWrite {
                    source, ..
                }) = instruction.instruction
                else {
                    unreachable!("uniqueness proof must name a copy-on-write site")
                };
                Some(values[&source])
            } else if let Some(result) = specialized {
                result
            } else if let ir::Instruction::Portable(ir::PortableInstruction::MakeList {
                destination,
                ..
            }) = &instruction.instruction
                && let Some(&(address, layout)) = local_tables.get(destination)
            {
                backend.objects.retain(builder, address, layout);
                Some(address)
            } else if let Some(origin) = projected {
                Some(builder.inline_destinations[&origin])
            } else if let ir::Instruction::Call {
                destination,
                arguments,
                ..
            } = &instruction.instruction
                && let Some(target) = placement.calls.get(destination)
            {
                let layout = backend.fresh_results[target].layout;
                let physical = backend.objects.layouts.physical.get(layout);
                let slot = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    physical.size,
                    physical.align.trailing_zeros() as u8,
                ));
                let address = builder.ins().stack_addr(pointer_type, slot, 0);
                let mut args = arguments.iter().map(|v| values[v]).collect::<Vec<_>>();
                args.push(super::operations::context_argument(builder, module)?);
                args.push(address);
                let target =
                    module.declare_func_in_func(backend.result_functions[target], builder.func);
                let call = builder.ins().call(target, &args);
                propagate_native_failure(builder, module)?;
                Some(builder.inst_results(call)[0])
            } else if let ir::Instruction::Call {
                function: target,
                arguments,
                ..
            } = &instruction.instruction
                && forwarded_sites < super::owned_forwarding::MAX_SITES
                && arguments.len() == 1
                && effects.transfers.contains(&arguments[0])
                && let Some(&layout) = backend.owned_forwarders.get(target)
            {
                forwarded_sites += 1;
                Some(super::owned_forwarding::inline(
                    builder,
                    module,
                    values[&arguments[0]],
                    layout,
                    backend,
                )?)
            } else if let ir::Instruction::Call {
                function: target,
                arguments,
                ..
            } = &instruction.instruction
                && let Some(&variant) = backend.unique_callees.get(target)
                && uniqueness
                    .calls
                    .contains(&(index, instruction_index, variant.parameter))
            {
                let callee = backend
                    .prepared_functions
                    .iter()
                    .find(|f| f.instance.ir_function == *target)
                    .unwrap();
                let plan = (backend.callable_specialization
                    && unique_inline_sites < super::unique_inlining::MAX_SITES
                    && effects.transfers.contains(&arguments[variant.parameter]))
                .then(|| super::unique_inlining::plan(callee, variant.parameter, backend))
                .flatten();
                let arguments = arguments.iter().map(|v| values[v]).collect::<Vec<_>>();
                if let Some(plan) = plan {
                    unique_inline_sites += 1;
                    let result = super::callable_specialization::inline_unique(
                        builder, module, callee, &arguments, backend, &plan,
                    )?;
                    propagate_native_failure(builder, module)?;
                    Some(result)
                } else {
                    Some(super::unique_callees::call(
                        builder, module, variant, arguments,
                    )?)
                }
            } else if let Some((target, copy)) =
                borrowed_calls.and_then(|calls| calls.targets.get(&(index, instruction_index)))
                && borrowed_retains.is_some_and(|retains| retains.contains(&(index, *copy)))
                && let Some(&variant) = backend.borrowed_variants.get(target)
                && let ir::Instruction::Call { arguments, .. } = &instruction.instruction
            {
                let arguments = arguments.iter().map(|v| values[v]).collect::<Vec<_>>();
                let callee = backend
                    .prepared_functions
                    .iter()
                    .find(|f| f.instance.ir_function == *target)
                    .unwrap();
                if backend.callable_specialization
                    && borrowed_inline_sites < 16
                    && super::callable_specialization::borrowed_inlineable(callee)
                {
                    borrowed_inline_sites += 1;
                    let view = &backend.borrowed_analysis.bodies[target];
                    let result = super::callable_specialization::inline_borrowed(
                        builder, module, callee, &arguments, backend, view,
                    )?;
                    propagate_native_failure(builder, module)?;
                    Some(result)
                } else {
                    Some(super::unique_callees::call(
                        builder, module, variant, arguments,
                    )?)
                }
            } else {
                lower_native_instruction(
                    builder,
                    module,
                    instruction,
                    NativeLowering {
                        function,
                        ownership: effects,
                        values: &values,
                        homes: &homes,
                        mutable_parameter_homes,
                        scalar_snapshots: &prepared.scalar_snapshots,
                        known_predicate,
                        backend,
                        inline_aggregates: inline,
                    },
                )?
            };
            builder.allocation_region = previous_region;
            if let Some((source, layout)) = effects.retain_source {
                backend.objects.retain(builder, values[&source], layout);
            }
            if let Some(layout) = effects.retain_result {
                backend
                    .objects
                    .retain(builder, result.expect("planned owned result"), layout);
            }
            if let Some(release) = effects.release {
                let super::OwnershipSource::Value(value) = release.source else {
                    unreachable!()
                };
                release_placed_object(
                    builder,
                    module,
                    values[&value],
                    release,
                    backend,
                    placement,
                    arena,
                )?;
                propagate_native_failure(builder, module)?;
            }
            let results = instruction.destinations().first().map(|destination| {
                (
                    *destination,
                    result.expect("value-producing native instruction"),
                )
            });
            if rc.release_elided(index, instruction_index) || borrowed_release {
                // The counter pair cannot destroy anything, but retain the
                // original drop's failure-observation and cleanup boundary.
                propagate_native_failure(builder, module)?;
            }
            finish_native_results(
                builder,
                module,
                function,
                effects,
                results.as_slice(),
                &mut values,
                &homes,
                &snapshot_values,
                backend,
                placement,
                arena,
            )?;
        }
        if let Some(join) = join {
            window_joins.push(join.finish(builder, &mut values));
        }
        let operands = match &block.terminator {
            ir::Terminator::Jump { arguments, .. } => arguments.clone(),
            ir::Terminator::Branch {
                condition,
                then_arguments,
                else_arguments,
                ..
            } => {
                let mut operands = vec![*condition];
                operands.extend(then_arguments);
                operands.extend(else_arguments);
                operands
            }
            ir::Terminator::Unreachable => Vec::new(),
            ir::Terminator::Return(value) => vec![*value],
        };
        for operand in operands {
            if let Some(home) = function.values.hint(operand.index())
                && referenced_homes.contains(&home)
            {
                let loaded = builder.ins().stack_load(
                    pointer_type,
                    cranelift_type(function.value_type(operand), pointer_type),
                    homes[&home],
                    0,
                );
                values.insert(operand, loaded);
            }
        }
        if backend.fixed_windows
            && pointer_type == types::I64
            && homes.is_empty()
            && referenced_homes.is_empty()
            && super::row_search::emit(builder, prepared, index, &blocks, &values, backend)
        {
            continue;
        }
        if let Some(plan) = checked_loop {
            plan.finish(builder, &values);
        }
        lower_native_terminator(builder, &block.terminator, &blocks, &values);
    }
    builder.seal_all_blocks();
    super::strided_window::prune_unused_results(builder, &window_joins);
    Ok(())
}

fn set_failure_path(
    builder: &mut FunctionBuilder<'_>,
    path: &super::FailurePath,
    values: &HashMap<ir::Value, ClifValue>,
    homes: &HashMap<u16, super::StackSlot>,
    backend: &NativeBackend<'_>,
    placement: &super::result_storage::Placement,
    arena: &super::scope_arenas::Plan,
) {
    let supplied_result = builder.result_destination.map(|(value, _)| value);
    builder.set_cleanup(
        path.releases
            .iter()
            .map(|release| {
                let source = match release.source {
                    super::OwnershipSource::Value(value) => {
                        super::cleanup::CleanupSource::Value(values[&value])
                    }
                    super::OwnershipSource::Home(home) => {
                        super::cleanup::CleanupSource::Home(homes[&home])
                    }
                };
                let releases =
                    if cleanup_in_place(supplied_result, *release, backend, placement, arena) {
                        backend.in_place_release_thunks
                    } else {
                        backend.release_thunks
                    };
                (source, releases[&release.layout])
            })
            .collect(),
    );
}

#[allow(clippy::too_many_arguments)]
fn finish_native_results(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    function: &ir::Function,
    effects: &super::OwnershipEffects,
    results: &[(ir::Value, ClifValue)],
    values: &mut HashMap<ir::Value, ClifValue>,
    homes: &HashMap<u16, super::StackSlot>,
    scalar_snapshots: &HashSet<ir::Value>,
    backend: &NativeBackend<'_>,
    placement: &super::result_storage::Placement,
    arena: &super::scope_arenas::Plan,
) -> Result<(), FosterError> {
    let pointer = module.target_config().pointer_type();
    // Read replaced storage after the RHS has completed and before installing
    // its result. Calls in the RHS may already have changed the caller's home.
    let overwritten = effects
        .overwrites
        .iter()
        .map(|release| {
            let value = match release.source {
                super::OwnershipSource::Value(value) => values[&value],
                super::OwnershipSource::Home(home) => {
                    builder.ins().stack_load(pointer, pointer, homes[&home], 0)
                }
            };
            (value, *release)
        })
        .collect::<Vec<_>>();
    for &(destination, value) in results {
        values.insert(destination, value);
        if let Some(slot) = function
            .values
            .hint(destination.index())
            .and_then(|home| homes.get(&home).copied())
            && !scalar_snapshots.contains(&destination)
        {
            builder.ins().stack_store(pointer, value, slot, 0);
        }
    }
    if !overwritten.is_empty() {
        set_failure_path(
            builder,
            &effects.failure_after_result,
            values,
            homes,
            backend,
            placement,
            arena,
        );
        for (value, release) in overwritten {
            release_placed_object(builder, module, value, release, backend, placement, arena)?;
        }
        propagate_native_failure(builder, module)?;
    }
    Ok(())
}

/// Preserve the original retain/release and cleanup boundary. Only the final
/// storage deallocation differs for a statically proven caller-owned slot.
fn release_placed_object(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    value: ClifValue,
    release: super::Release,
    backend: &NativeBackend<'_>,
    placement: &super::result_storage::Placement,
    arena: &super::scope_arenas::Plan,
) -> Result<(), FosterError> {
    if cleanup_in_place(
        builder.result_destination.map(|(value, _)| value),
        release,
        backend,
        placement,
        arena,
    ) {
        ObjectRuntime {
            destructors: backend.in_place_destructors,
            ..backend.objects
        }
        .release(builder, module, value, release.layout)
    } else {
        backend
            .objects
            .release(builder, module, value, release.layout)
    }
}

fn cleanup_in_place(
    supplied_result: Option<ir::Value>,
    release: super::Release,
    backend: &NativeBackend<'_>,
    placement: &super::result_storage::Placement,
    arena: &super::scope_arenas::Plan,
) -> bool {
    arena.cleanup_in_place(release.source)
        || placement.stack_cleanup(release.source)
        || (matches!(release.source, super::OwnershipSource::Value(value) if Some(value) == supplied_result)
            && backend
                .in_place_release_thunks
                .contains_key(&release.layout))
}

fn lower_pattern_ownership(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    region: &super::OwnershipRegion,
    matched: ClifValue,
    bindings: &[ClifValue],
    objects: ObjectRuntime<'_>,
) -> Result<(), FosterError> {
    use super::{OwnershipOperation as O, OwnershipTerminator as T, ResourceKind};
    if region.resources.is_empty() {
        return Ok(());
    }
    let blocks = region
        .blocks
        .iter()
        .map(|_| builder.create_block())
        .collect::<Vec<_>>();
    let finish = builder.create_block();
    builder.ins().jump(blocks[0], &[]);
    for (index, block) in region.blocks.iter().enumerate() {
        builder.switch_to_block(blocks[index]);
        for operation in &block.operations {
            match *operation {
                O::Retain(id) | O::Release(id) => {
                    let resource = &region.resources[id.0];
                    let ResourceKind::Managed(layout) = resource.kind else {
                        unreachable!("verified pattern resource");
                    };
                    let value = bindings[resource.binding.expect("verified binding ordinal")];
                    if matches!(operation, O::Retain(_)) {
                        objects.retain(builder, value, layout);
                    } else {
                        objects.release(builder, module, value, layout)?;
                    }
                }
                O::Acquire(_) | O::Borrow(_) | O::Transfer(_) => {}
            }
        }
        match block.terminator {
            T::Jump(target) => {
                builder.ins().jump(blocks[target], &[]);
            }
            T::Branch { success, failure } => {
                builder
                    .ins()
                    .brif(matched, blocks[success], &[], blocks[failure], &[]);
            }
            T::Return => {
                builder.ins().jump(finish, &[]);
            }
            T::Fail => unreachable!("pattern commit cannot exit the frame"),
        }
    }
    builder.switch_to_block(finish);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn lower_native_pattern(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    subject: PatternSubject,
    pattern: &Pattern,
    objects: ObjectRuntime<'_>,
    runtime_literal_indices: &HashMap<String, u64>,
    backend: &NativeBackend<'_>,
    ownership: &super::PatternOwnership,
) -> Result<(ClifValue, Vec<ClifValue>), FosterError> {
    let pointee = super::dereference_native_type(subject.ty, backend.ir)?;
    let borrowed = pointee != subject.ty;
    if let NativeType::Object(layout) = pointee
        && backend.ir.contract_views.contains_key(&layout)
        && matches!(
            pattern.unspanned(),
            Pattern::Record { .. } | Pattern::Variant { .. }
        )
    {
        let (object, _) =
            super::native_reference_receiver(builder, module, subject.value, subject.ty, backend)?;
        let mut expected = Vec::new();
        super::inference::native_pattern_binding_types(
            &backend.ir.program.metadata,
            backend.ir.layouts,
            backend.ir.physical_layouts,
            pattern,
            subject.ty,
            &mut expected,
        )?;
        let results = std::iter::once(NativeType::Bool)
            .chain(expected.iter().copied())
            .collect::<Vec<_>>();
        let values = super::contract_results::with_layout(
            builder,
            module,
            object,
            layout,
            &results,
            backend,
            |builder, module, actual| {
                let actual_subject = PatternSubject {
                    value: object,
                    ty: NativeType::Object(actual),
                };
                let mut actual_types = Vec::new();
                super::inference::native_pattern_binding_types_with_borrow(
                    &backend.ir.program.metadata,
                    backend.ir.layouts,
                    backend.ir.physical_layouts,
                    pattern,
                    actual_subject.ty,
                    &mut actual_types,
                    borrowed,
                )?;
                let alternative = &ownership.alternatives[&actual];
                let (matched, bindings) = lower_native_pattern_static(
                    builder,
                    module,
                    actual_subject,
                    pattern,
                    objects,
                    runtime_literal_indices,
                    backend,
                    alternative,
                    borrowed,
                )?;
                let mut values = vec![matched];
                let mut acquisitions = alternative.adaptations.iter().peekable();
                for (binding, ((value, actual), expected)) in bindings
                    .into_iter()
                    .zip(actual_types)
                    .zip(&expected)
                    .enumerate()
                {
                    if let Some(retain) = acquisitions.next_if(|retain| retain.binding == binding) {
                        backend.objects.retain(builder, value, retain.layout);
                    }
                    values.push(super::dispatch::adapt_result(
                        builder, module, value, actual, *expected, backend,
                    )?);
                }
                Ok(values)
            },
        )?;
        return Ok((values[0], values[1..].to_vec()));
    }
    lower_native_pattern_static(
        builder,
        module,
        subject,
        pattern,
        objects,
        runtime_literal_indices,
        backend,
        ownership,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn lower_native_pattern_static(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    subject: PatternSubject,
    pattern: &Pattern,
    objects: ObjectRuntime<'_>,
    runtime_literal_indices: &HashMap<String, u64>,
    backend: &NativeBackend<'_>,
    ownership: &super::PatternOwnership,
    borrow: bool,
) -> Result<(ClifValue, Vec<ClifValue>), FosterError> {
    let layouts = objects.layouts;
    let borrowed = borrow || super::dereference_native_type(subject.ty, backend.ir)? != subject.ty;
    let subject = if borrowed && !matches!(pattern.unspanned(), Pattern::Binding(_)) {
        let (value, ty) =
            super::native_reference_receiver(builder, module, subject.value, subject.ty, backend)?;
        PatternSubject { value, ty }
    } else {
        subject
    };
    let true_value = |builder: &mut FunctionBuilder<'_>| builder.ins().iconst(types::I8, 1);
    match pattern.unspanned() {
        Pattern::IsType {
            target,
            source,
            conforming,
            binding,
        } => {
            if !conforming.is_empty() {
                let mut matched = builder.ins().iconst(types::I8, 0);
                for candidate in conforming {
                    if candidate.contains_generic() {
                        for layout in backend
                            .ir
                            .layouts
                            .layouts()
                            .iter()
                            .filter(|layout| layout.materialized)
                        {
                            let concrete = match &layout.kind {
                                LayoutKind::Record {
                                    record, arguments, ..
                                } => crate::codegen::types::ExecutableType::Record {
                                    record: *record,
                                    arguments: arguments.clone(),
                                },
                                LayoutKind::Variant {
                                    variant_type,
                                    arguments,
                                    ..
                                } => crate::codegen::types::ExecutableType::Variant {
                                    variant: *variant_type,
                                    arguments: arguments.clone(),
                                },
                                LayoutKind::Builtin { ty } => ty.clone(),
                                _ => continue,
                            };
                            if !crate::codegen::types::conformance_witness_matches(
                                candidate, &concrete,
                            ) {
                                continue;
                            }
                            let test = Pattern::IsType {
                                target: concrete,
                                source: source.clone(),
                                conforming: Vec::new(),
                                binding: None,
                            };
                            let (accepts, _) = lower_native_pattern(
                                builder,
                                module,
                                subject,
                                &test,
                                objects,
                                runtime_literal_indices,
                                backend,
                                ownership,
                            )?;
                            matched = builder.ins().bor(matched, accepts);
                        }
                        continue;
                    }
                    let test = Pattern::IsType {
                        target: candidate.clone(),
                        source: source.clone(),
                        conforming: Vec::new(),
                        binding: None,
                    };
                    let (accepts, _) = lower_native_pattern(
                        builder,
                        module,
                        subject,
                        &test,
                        objects,
                        runtime_literal_indices,
                        backend,
                        ownership,
                    )?;
                    matched = builder.ins().bor(matched, accepts);
                }
                let values = if binding.is_some() {
                    {
                        let test = Pattern::IsType {
                            target: target.clone(),
                            source: source.clone(),
                            conforming: Vec::new(),
                            binding: *binding,
                        };
                        lower_native_pattern(
                            builder,
                            module,
                            subject,
                            &test,
                            objects,
                            runtime_literal_indices,
                            backend,
                            ownership,
                        )?
                        .1
                    }
                } else {
                    Vec::new()
                };
                return Ok((matched, values));
            }
            let expected = super::inference::native_verification_type(
                &backend.ir.program.metadata,
                backend.ir.layouts,
                target,
                None,
            )?;
            let word = module.target_config().pointer_type();
            let result_ty = cranelift_type(expected, word);
            let zero = |builder: &mut FunctionBuilder<'_>| {
                if result_ty == types::F64 {
                    builder.ins().f64const(0.0)
                } else {
                    builder.ins().iconst(result_ty, 0)
                }
            };
            let opaque = match subject.ty {
                NativeType::Object(layout) => match backend.ir.physical_layouts.get(layout).kind {
                    PhysicalKind::Opaque {
                        value_offset,
                        semantic_offset,
                        ..
                    } => Some((value_offset, semantic_offset)),
                    _ => None,
                },
                _ => None,
            };
            let (matched, value) = if let Some((value_offset, semantic_offset)) = opaque {
                let semantic = builder.ins().load(
                    types::I8,
                    MemFlagsData::trusted(),
                    subject.value,
                    semantic_offset as i32,
                );
                let expected_semantic = if matches!(target, crate::codegen::types::ExecutableType::Record { record, .. } if Some(*record) == backend.ir.program.metadata.symbol_record)
                {
                    ValueSemantic::Symbol
                } else {
                    native_type_semantic(expected, backend.ir.layouts)
                };
                let matched =
                    builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, semantic, expected_semantic as i64);
                let yes = builder.create_block();
                let no = builder.create_block();
                let join = builder.create_block();
                builder.append_block_param(join, types::I8);
                builder.append_block_param(join, result_ty);
                builder.ins().brif(matched, yes, &[], no, &[]);
                builder.switch_to_block(yes);
                let value = builder.ins().load(
                    result_ty,
                    MemFlagsData::trusted(),
                    subject.value,
                    value_offset as i32,
                );
                let matched = if let NativeType::Object(layout) = expected {
                    let descriptor = builder.ins().load(
                        word,
                        MemFlagsData::trusted(),
                        value,
                        backend.ir.physical_layouts.header().descriptor_offset as i32,
                    );
                    let expected =
                        module.declare_data_in_func(objects.descriptors[&layout], builder.func);
                    let expected = builder.ins().symbol_value(word, expected);
                    builder.ins().icmp(IntCC::Equal, descriptor, expected)
                } else {
                    true_value(builder)
                };
                builder.ins().jump(join, &[matched.into(), value.into()]);
                builder.switch_to_block(no);
                let failed = builder.ins().iconst(types::I8, 0);
                let value = zero(builder);
                builder.ins().jump(join, &[failed.into(), value.into()]);
                builder.switch_to_block(join);
                (builder.block_params(join)[0], builder.block_params(join)[1])
            } else {
                let matched =
                    subject.ty == expected && (expected != NativeType::String || source == target);
                (
                    builder.ins().iconst(types::I8, i64::from(matched)),
                    if matched {
                        subject.value
                    } else {
                        zero(builder)
                    },
                )
            };
            Ok((
                matched,
                if binding.is_some() {
                    vec![value]
                } else {
                    Vec::new()
                },
            ))
        }
        Pattern::Wildcard => Ok((true_value(builder), Vec::new())),
        Pattern::Binding(_) => Ok((true_value(builder), vec![subject.value])),
        Pattern::Bool(expected) => Ok((
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, subject.value, i64::from(*expected)),
            Vec::new(),
        )),
        Pattern::Integer(expected) => Ok((
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, subject.value, *expected),
            Vec::new(),
        )),
        Pattern::Float(expected) => {
            let expected = builder.ins().f64const(*expected);
            Ok((
                builder.ins().fcmp(FloatCC::Equal, subject.value, expected),
                Vec::new(),
            ))
        }
        Pattern::CodePoint(expected) => {
            let expected = expected
                .chars()
                .next()
                .ok_or_else(|| native_error("native code-point pattern cannot be empty"))?;
            Ok((
                builder.ins().icmp_imm_s(
                    IntCC::Equal,
                    subject.value,
                    i64::from(u32::from(expected)),
                ),
                Vec::new(),
            ))
        }
        Pattern::String(expected) | Pattern::Symbol(expected) => {
            let index = runtime_literal_indices
                .get(expected)
                .ok_or_else(|| native_error("native string pattern has no runtime constant"))?;
            let index = builder.ins().iconst(types::I64, *index as i64);
            let expected = runtime_call(
                builder,
                module,
                abi::STRING_CONSTANT,
                &ir::Signature {
                    parameters: vec![NativeType::Int],
                    result: NativeType::String,
                },
                &[index],
            )?;
            let matched = runtime_call(
                builder,
                module,
                abi::STRING_EQUAL,
                &ir::Signature {
                    parameters: vec![NativeType::String, NativeType::String],
                    result: NativeType::Bool,
                },
                &[subject.value, expected],
            )?;
            objects.release(
                builder,
                module,
                expected,
                ownership.literal.expect("planned pattern literal release"),
            )?;
            Ok((matched, Vec::new()))
        }
        Pattern::Record { fields } => {
            let (value, ty) = super::native_reference_receiver(
                builder,
                module,
                subject.value,
                subject.ty,
                backend,
            )?;
            let subject = PatternSubject { value, ty };
            let NativeType::Object(layout) = subject.ty else {
                return Err(native_error("record pattern requires a native record"));
            };
            let LayoutKind::Record {
                fields: layout_fields,
                ..
            } = &layouts.logical.get(layout).kind
            else {
                return Err(native_error("record pattern has a non-record subject"));
            };
            let mut matched = true_value(builder);
            let mut bindings = Vec::new();
            for ((name, pattern), child) in fields.iter().zip(&ownership.children) {
                let slot = layout_fields
                    .iter()
                    .find(|field| &field.name == name)
                    .ok_or_else(|| native_error("record pattern has no matching field"))?;
                let field = layouts
                    .physical
                    .record_field(layout, slot.index)
                    .ok_or_else(|| native_error("record pattern has no physical field"))?;
                let (value, ty) = pattern_projection(
                    builder,
                    module,
                    subject.value,
                    field.offset,
                    field.value,
                    &slot.ty,
                    borrowed,
                    backend,
                )?;
                let (field_matched, mut field_bindings) = lower_native_pattern(
                    builder,
                    module,
                    PatternSubject { value, ty },
                    pattern,
                    objects,
                    runtime_literal_indices,
                    backend,
                    child,
                )?;
                matched = builder.ins().band(matched, field_matched);
                bindings.append(&mut field_bindings);
            }
            Ok((matched, bindings))
        }
        Pattern::Variant { variant, fields } => {
            let NativeType::Object(layout) = subject.ty else {
                return Err(native_error("variant pattern requires a native object"));
            };
            let LayoutKind::Variant { alternatives, .. } = &layouts.logical.get(layout).kind else {
                return Err(native_error("variant pattern has a non-variant subject"));
            };
            let alternative = alternatives
                .iter()
                .find(|alternative| alternative.variant == *variant)
                .ok_or_else(|| native_error("variant pattern has no matching layout tag"))?;
            let physical_layout = layouts.physical.get(layout);
            let PhysicalKind::Variant { tag_offset, .. } = &physical_layout.kind else {
                return Err(native_error(
                    "variant pattern has a non-variant physical layout",
                ));
            };
            let physical = layouts
                .physical
                .variant_alternative(layout, alternative.tag)
                .ok_or_else(|| native_error("variant pattern has no physical alternative"))?;
            if fields.len() != physical.fields.len() {
                return Err(native_error(
                    "variant pattern payload arity is inconsistent",
                ));
            }
            let tag = builder.ins().load(
                types::I32,
                MemFlagsData::trusted(),
                subject.value,
                *tag_offset as i32,
            );
            let matched_tag =
                builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tag, i64::from(alternative.tag));
            let payload_block = builder.create_block();
            let failed_block = builder.create_block();
            let join_block = builder.create_block();
            builder
                .ins()
                .brif(matched_tag, payload_block, &[], failed_block, &[]);
            builder.switch_to_block(payload_block);
            let mut matched = true_value(builder);
            let mut bindings = Vec::new();
            for (((pattern, field), logical_type), child) in fields
                .iter()
                .zip(&physical.fields)
                .zip(&alternative.payload)
                .zip(&ownership.children)
            {
                let (value, field_type) = pattern_projection(
                    builder,
                    module,
                    subject.value,
                    field.offset,
                    field.value,
                    logical_type,
                    borrowed,
                    backend,
                )?;
                let (field_matched, mut field_bindings) = lower_native_pattern(
                    builder,
                    module,
                    PatternSubject {
                        value,
                        ty: field_type,
                    },
                    pattern,
                    objects,
                    runtime_literal_indices,
                    backend,
                    child,
                )?;
                matched = builder.ins().band(matched, field_matched);
                bindings.append(&mut field_bindings);
            }
            builder.append_block_param(join_block, types::I8);
            for binding in &bindings {
                let ty = builder.func.dfg.value_type(*binding);
                builder.append_block_param(join_block, ty);
            }
            let mut success_arguments = vec![matched.into()];
            success_arguments.extend(
                bindings
                    .iter()
                    .copied()
                    .map(cranelift_codegen::ir::BlockArg::Value),
            );
            builder.ins().jump(join_block, &success_arguments);
            builder.switch_to_block(failed_block);
            let false_value = builder.ins().iconst(types::I8, 0);
            let mut failed_arguments = vec![false_value.into()];
            for binding in &bindings {
                let ty = builder.func.dfg.value_type(*binding);
                let zero = if ty == types::F64 {
                    builder.ins().f64const(0.0)
                } else {
                    builder.ins().iconst(ty, 0)
                };
                failed_arguments.push(zero.into());
            }
            builder.ins().jump(join_block, &failed_arguments);
            builder.switch_to_block(join_block);
            let parameters = builder.block_params(join_block);
            Ok((parameters[0], parameters[1..].to_vec()))
        }
        Pattern::Spanned { .. } => unreachable!(),
    }
}

#[allow(clippy::too_many_arguments)]
fn pattern_projection(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    object: ClifValue,
    offset: u32,
    storage: ValueLayout,
    ty: &crate::codegen::types::ExecutableType,
    borrowed: bool,
    backend: &NativeBackend<'_>,
) -> Result<(ClifValue, NativeType), FosterError> {
    let logical = super::native_verification_type(
        &backend.ir.program.metadata,
        backend.ir.layouts,
        ty,
        storage.pointee,
    )?;
    if storage.pointee == Some(backend.ir.layouts.opaque())
        && logical != NativeType::Object(backend.ir.layouts.opaque())
    {
        let boxed = load_physical_value(builder, module, object, offset, storage);
        let PhysicalKind::Opaque { value_offset, .. } = backend
            .ir
            .physical_layouts
            .get(backend.ir.layouts.opaque())
            .kind
        else {
            unreachable!()
        };
        if borrowed && !matches!(ty, crate::codegen::types::ExecutableType::Reference(_)) {
            let pointer = backend
                .ir
                .layouts
                .pointer(ty, crate::codegen::layout::Ownership::Borrowed)
                .ok_or_else(|| native_error("borrowed field has no pointer layout"))?;
            return Ok((
                builder.ins().iadd_imm_s(boxed, i64::from(value_offset)),
                NativeType::Object(pointer),
            ));
        }
        return Ok((
            builder.ins().load(
                cranelift_type(logical, module.target_config().pointer_type()),
                MemFlagsData::trusted(),
                boxed,
                value_offset as i32,
            ),
            logical,
        ));
    }
    if borrowed && !matches!(ty, crate::codegen::types::ExecutableType::Reference(_)) {
        let layout = backend
            .ir
            .layouts
            .pointer(ty, crate::codegen::layout::Ownership::Borrowed)
            .ok_or_else(|| native_error("borrowed pattern projection has no pointer layout"))?;
        Ok((
            builder.ins().iadd_imm_u(object, i64::from(offset)),
            NativeType::Object(layout),
        ))
    } else {
        Ok((
            load_physical_value(builder, module, object, offset, storage),
            native_type_from_value_layout(storage),
        ))
    }
}

pub(super) fn native_type_from_value_layout(value: ValueLayout) -> NativeType {
    match (value.kind, value.pointee) {
        (ScalarKind::I8, _) => NativeType::Byte,
        (ScalarKind::I32, _) => NativeType::CodePoint,
        (ScalarKind::I64, _) => NativeType::Int,
        (ScalarKind::F64, _) => NativeType::Float,
        (ScalarKind::Pointer, Some(layout)) => NativeType::Object(layout),
        (ScalarKind::Pointer, None) => NativeType::Opaque,
    }
}

pub(super) fn native_type_semantic(ty: NativeType, layouts: &LayoutRegistry) -> ValueSemantic {
    match ty {
        NativeType::Unit => ValueSemantic::Unit,
        NativeType::Bool => ValueSemantic::Bool,
        NativeType::Int => ValueSemantic::Integer,
        NativeType::Float => ValueSemantic::Float,
        NativeType::CodePoint => ValueSemantic::CodePoint,
        NativeType::Byte => ValueSemantic::Byte,
        NativeType::String => ValueSemantic::String,
        NativeType::Object(layout)
            if matches!(layouts.get(layout).kind, LayoutKind::Pointer { .. }) =>
        {
            ValueSemantic::Reference
        }
        NativeType::Object(_) => ValueSemantic::Object,
        NativeType::Opaque => ValueSemantic::Opaque,
    }
}

pub(super) fn lower_native_instruction(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    instruction: &ir::Instruction,
    context: NativeLowering<'_, '_>,
) -> Result<Option<ClifValue>, FosterError> {
    let function = context.function;
    let values = context.values;
    let backend = context.backend;
    let get = |value: &ir::Value| values[value];
    let result = match instruction {
        ir::Instruction::Constant { value, .. } => match value {
            ir::Constant::Unit => builder.ins().iconst(types::I8, 0),
            ir::Constant::Bool(value) => builder.ins().iconst(types::I8, i64::from(*value)),
            ir::Constant::Integer(value) => builder.ins().iconst(types::I64, *value),
            ir::Constant::Float(value) => builder.ins().f64const(*value),
            ir::Constant::CodePoint(value) => builder
                .ins()
                .iconst(types::I32, i64::from(u32::from(*value))),
            ir::Constant::RuntimeString(index) => {
                let index = builder.ins().iconst(types::I64, *index as i64);
                runtime_call(
                    builder,
                    module,
                    abi::STRING_CONSTANT,
                    &ir::Signature {
                        parameters: vec![NativeType::Int],
                        result: NativeType::String,
                    },
                    &[index],
                )?
            }
        },
        ir::Instruction::Unary {
            operator, operand, ..
        } => {
            let word = get(operand);
            match operator {
                UnaryOp::Negate if function.value_type(*operand) == NativeType::Float => {
                    builder.ins().fneg(word)
                }
                UnaryOp::Negate => {
                    let zero = builder.ins().iconst(
                        cranelift_type(
                            function.value_type(*operand),
                            module.target_config().pointer_type(),
                        ),
                        0,
                    );
                    let result = builder.ins().ssub_overflow(zero, word);
                    let detail = zero_i64(builder);
                    let limit = zero_i64(builder);
                    fail_if(
                        builder,
                        module,
                        result.1,
                        abi::failure::INTEGER_OVERFLOW,
                        detail,
                        limit,
                    )?;
                    result.0
                }
                UnaryOp::Not => builder.ins().icmp_imm_s(IntCC::Equal, word, 0),
                UnaryOp::BitNot => builder.ins().bnot(word),
            }
        }
        ir::Instruction::IntegerExtend { operand, .. } => {
            builder.ins().uextend(types::I64, get(operand))
        }
        ir::Instruction::BorrowedFieldIndex {
            destination,
            object,
            field,
            index,
            ..
        } => {
            let (receiver, receiver_type) = super::native_reference_receiver(
                builder,
                module,
                get(object),
                function.value_type(*object),
                backend,
            )?;
            let NativeType::Object(layout) = receiver_type else {
                return Err(native_error("borrowed field indexing requires a record"));
            };
            super::contract_results::with_layout(
                builder,
                module,
                receiver,
                layout,
                &[function.value_type(*destination)],
                backend,
                |builder, module, actual| {
                    let PhysicalKind::Record { fields, .. } =
                        &backend.objects.layouts.physical.get(actual).kind
                    else {
                        return Err(native_error("borrowed field indexing requires a record"));
                    };
                    let slot = fields
                        .iter()
                        .find(|slot| slot.name == *field)
                        .ok_or_else(|| native_error("borrowed buffer field is missing"))?;
                    let NativeType::Object(buffer_layout) = super::field_type(
                        &backend.ir.program.metadata,
                        backend.ir.layouts,
                        backend.ir.physical_layouts,
                        NativeType::Object(actual),
                        field,
                    )?
                    else {
                        return Err(native_error("borrowed field is not a buffer"));
                    };
                    // No allocation, mutation, or callback can intervene between this
                    // projection and the scalar load. The record owns the backing List.
                    let mut storage =
                        load_physical_value(builder, module, receiver, slot.offset, slot.value);
                    if slot.value.pointee == Some(backend.ir.layouts.opaque()) {
                        let PhysicalKind::Opaque { value_offset, .. } = backend
                            .ir
                            .physical_layouts
                            .get(backend.ir.layouts.opaque())
                            .kind
                        else {
                            unreachable!()
                        };
                        storage = builder.ins().load(
                            module.target_config().pointer_type(),
                            MemFlagsData::trusted(),
                            storage,
                            value_offset as i32,
                        );
                    }
                    if let PhysicalKind::Bytes {
                        data_offset,
                        length_offset,
                    } = backend.ir.physical_layouts.get(buffer_layout).kind
                    {
                        let address = super::portable::byte_element_address(
                            builder,
                            module,
                            storage,
                            get(index),
                            data_offset,
                            length_offset,
                        )?;
                        return Ok(vec![builder.ins().load(
                            types::I8,
                            MemFlagsData::trusted(),
                            address,
                            0,
                        )]);
                    }
                    let (address, element) = super::native_buffer_element_address(
                        builder,
                        module,
                        storage,
                        get(index),
                        buffer_layout,
                        backend.objects,
                    )?;
                    if element.pointee.is_some() {
                        return Err(native_error(
                            "borrowed field indexing requires scalar elements",
                        ));
                    }
                    Ok(vec![builder.ins().load(
                        super::physical_cranelift_type(
                            element.kind,
                            module.target_config().pointer_type(),
                        ),
                        MemFlagsData::trusted(),
                        address,
                        0,
                    )])
                },
            )?[0]
        }
        ir::Instruction::Binary {
            operator,
            left,
            right,
            ..
        } => lower_binary(
            builder,
            module,
            *operator,
            function.value_type(*left),
            get(left),
            get(right),
            backend.objects.layouts.logical,
        )?,
        ir::Instruction::Call {
            function: target,
            arguments,
            destination,
            ..
        } if backend.fixed_windows
            && arguments.is_empty()
            && matches!(function.value_type(*destination), NativeType::Object(_))
            && let Some(value) = super::table_borrows::factory(
                builder,
                module,
                function,
                *destination,
                *target,
                backend,
            )? =>
        {
            value
        }
        ir::Instruction::Call {
            function,
            arguments,
            ..
        } => super::call_regions::call(
            builder,
            module,
            *function,
            arguments.iter().map(get).collect(),
            backend,
        )?,
        ir::Instruction::WrapCallable {
            destination,
            source,
        } => {
            let NativeType::Object(callable_layout) = function.value_type(*destination) else {
                return Err(native_error("callable wrapper has a non-object result"));
            };
            let NativeType::Object(environment_layout) = function.value_type(*source) else {
                return Err(native_error(
                    "callable wrapper has a non-object environment",
                ));
            };
            if !matches!(
                backend.objects.layouts.logical.get(environment_layout).kind,
                LayoutKind::Closure { .. }
            ) {
                return Err(native_error(
                    "callable environment is not a concrete closure",
                ));
            }
            let PhysicalKind::Callable {
                code_offset,
                environment_offset,
                release_offset,
            } = backend.objects.layouts.physical.get(callable_layout).kind
            else {
                return Err(native_error("callable wrapper result has the wrong layout"));
            };
            let object = backend.objects.allocate(builder, module, callable_layout)?;
            let code = module.declare_func_in_func(
                *backend
                    .callable_thunks
                    .get(&(environment_layout, Some(callable_layout)))
                    .or_else(|| backend.callable_thunks.get(&(environment_layout, None)))
                    .expect("callable thunk declared"),
                builder.func,
            );
            let code = builder
                .ins()
                .func_addr(module.target_config().pointer_type(), code);
            let release = module
                .declare_func_in_func(backend.release_thunks[&environment_layout], builder.func);
            let release = builder
                .ins()
                .func_addr(module.target_config().pointer_type(), release);
            let environment = get(source);
            store_physical_value(builder, object, code_offset, code);
            store_physical_value(builder, object, environment_offset, environment);
            super::callable_cleanup::store_release(
                builder,
                object,
                release_offset,
                release,
                callable_layout,
                backend.release_thunks[&environment_layout],
            );
            object
        }
        ir::Instruction::StringToBytes {
            destination,
            source,
        } => {
            let NativeType::Object(_) = function.value_type(*destination) else {
                return Err(native_error("String bytes require an object layout"));
            };
            let string_layout = backend.objects.layouts.string_layout();
            let field = backend
                .objects
                .layouts
                .physical
                .record_field(string_layout, 0)
                .ok_or_else(|| native_error("String requires byte storage"))?;
            builder.ins().load(
                module.target_config().pointer_type(),
                MemFlagsData::trusted(),
                get(source),
                field.offset as i32,
            )
        }
        ir::Instruction::BoxValue {
            destination,
            source,
        } => {
            let NativeType::Object(layout) = function.value_type(*destination) else {
                return Err(native_error("erased box has a non-object layout"));
            };
            let PhysicalKind::Opaque {
                value_offset,
                release_offset,
                semantic_offset,
                ..
            } = backend.objects.layouts.physical.get(layout).kind
            else {
                return Err(native_error("erased value has the wrong physical layout"));
            };
            let object = backend.objects.allocate(builder, module, layout)?;
            let value = get(source);
            store_physical_value(builder, object, value_offset, value);
            let release = if let Some((_, source_layout)) = context.ownership.retain_source {
                let release = module
                    .declare_func_in_func(backend.release_thunks[&source_layout], builder.func);
                builder
                    .ins()
                    .func_addr(module.target_config().pointer_type(), release)
            } else {
                builder
                    .ins()
                    .iconst(module.target_config().pointer_type(), 0)
            };
            store_physical_value(builder, object, release_offset, release);
            let semantic = builder.ins().iconst(
                types::I8,
                i64::from(
                    native_type_semantic(function.value_type(*source), backend.ir.layouts) as u8,
                ),
            );
            store_physical_value(builder, object, semantic_offset, semantic);
            object
        }
        ir::Instruction::ContractView { source, .. } => get(source),
        ir::Instruction::UnboxValue {
            destination,
            source,
        } => {
            let NativeType::Object(layout) = function.value_type(*source) else {
                return Err(native_error("erased box source has a non-object layout"));
            };
            let PhysicalKind::Opaque { value_offset, .. } =
                backend.objects.layouts.physical.get(layout).kind
            else {
                return Err(native_error("unboxed value has the wrong physical layout"));
            };
            let ty = function.value_type(*destination);
            builder.ins().load(
                cranelift_type(ty, module.target_config().pointer_type()),
                MemFlagsData::trusted(),
                get(source),
                value_offset as i32,
            )
        }
        ir::Instruction::ConvertResultError {
            destination,
            source,
        } => lower_result_error_conversion(
            builder,
            module,
            get(source),
            function.value_type(*source),
            function.value_type(*destination),
            backend.objects,
        )?,
        ir::Instruction::RuntimeCall {
            helper,
            signature,
            arguments,
            ..
        } => {
            if let Some(store) = context.ownership.store {
                let source = get(&store.source);
                let reference = get(&store.reference);
                backend.objects.retain(builder, source, store.retain_layout);
                let previous = builder.ins().load(
                    module.target_config().pointer_type(),
                    MemFlagsData::trusted(),
                    reference,
                    0,
                );
                let arguments = arguments.iter().map(get).collect::<Vec<_>>();
                let result = runtime_call(builder, module, helper, signature, &arguments)?;
                backend
                    .objects
                    .release(builder, module, previous, store.release_layout)?;
                propagate_native_failure(builder, module)?;
                return Ok(Some(result));
            }
            let arguments = arguments.iter().map(get).collect::<Vec<_>>();
            let value = runtime_call(builder, module, helper, signature, &arguments)?;
            if *helper == abi::REF_LOAD_PTR
                && matches!(signature.result, NativeType::Object(id)
                if matches!(backend.ir.physical_layouts.get(id).kind, PhysicalKind::Buffer { .. }))
            {
                // This typed binding holds a collection pointer, not an element.
                let cranelift_codegen::ir::ValueDef::Result(inst, _) =
                    builder.func.dfg.value_def(value)
                else {
                    unreachable!()
                };
                builder.reference_facts.shape.insert(inst);
                builder.reference_facts.handles.insert(inst);
            }
            value
        }
        ir::Instruction::Assert { condition, message } => {
            let condition = get(condition);
            let message = message.as_ref().map(get).unwrap_or_else(|| {
                builder
                    .ins()
                    .iconst(module.target_config().pointer_type(), 0)
            });
            runtime_call(
                builder,
                module,
                abi::ASSERT,
                &ir::Signature {
                    parameters: vec![NativeType::Bool, NativeType::String],
                    result: NativeType::Unit,
                },
                &[condition, message],
            )?;
            return Ok(None);
        }
        ir::Instruction::Portable(instruction) => {
            return lower_portable_native(builder, module, instruction, context);
        }
    };
    Ok(Some(result))
}
