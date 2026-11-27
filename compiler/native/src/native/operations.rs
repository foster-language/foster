//! Control flow, arithmetic, runtime calls, and failure propagation.
use super::{
    BinaryOp, ClifBlock, ClifValue, FloatCC, FosterError, FunctionBuilder, HashMap, InstBuilder,
    IntCC, LayoutKind, LayoutRegistry, Linkage, Module, NativeType, PhysicalModule, abi,
    cranelift_representation, ir, native_error, types,
};

pub(super) fn lower_native_terminator(
    builder: &mut FunctionBuilder<'_>,
    terminator: &ir::Terminator,
    blocks: &[ClifBlock],
    values: &HashMap<ir::Value, ClifValue>,
) {
    let arguments = |items: &[ir::Value]| {
        items
            .iter()
            .map(|value| values[value].into())
            .collect::<Vec<_>>()
    };
    match terminator {
        ir::Terminator::Jump {
            target,
            arguments: args,
        } => {
            builder
                .ins()
                .jump(blocks[target.0 as usize], &arguments(args));
        }
        ir::Terminator::Branch {
            condition,
            then_target,
            then_arguments,
            else_target,
            else_arguments,
        } => {
            let condition = builder
                .ins()
                .icmp_imm_s(IntCC::NotEqual, values[condition], 0);
            builder.ins().brif(
                condition,
                blocks[then_target.0 as usize],
                &arguments(then_arguments),
                blocks[else_target.0 as usize],
                &arguments(else_arguments),
            );
        }
        ir::Terminator::Unreachable => {
            builder
                .ins()
                .trap(cranelift_codegen::ir::TrapCode::unwrap_user(1));
        }
        ir::Terminator::Return(value) => {
            builder.ins().return_(&[values[value]]);
        }
    }
}

pub(super) fn lower_binary(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    operator: BinaryOp,
    operand_type: NativeType,
    left: ClifValue,
    right: ClifValue,
    layouts: &LayoutRegistry,
) -> Result<ClifValue, FosterError> {
    if let NativeType::Object(layout) = operand_type
        && !matches!(layouts.get(layout).kind, LayoutKind::Pointer { .. })
        && matches!(operator, BinaryOp::Equal | BinaryOp::NotEqual)
    {
        let equal = runtime_call(
            builder,
            module,
            abi::OBJECT_EQUAL,
            &ir::Signature {
                parameters: vec![operand_type, operand_type],
                result: NativeType::Bool,
            },
            &[left, right],
        )?;
        return Ok(if operator == BinaryOp::NotEqual {
            builder.ins().bxor_imm_u(equal, 1)
        } else {
            equal
        });
    }
    if operand_type == NativeType::String {
        if operator == BinaryOp::Add {
            return runtime_call(
                builder,
                module,
                abi::STRING_CONCAT,
                &ir::Signature {
                    parameters: vec![NativeType::String, NativeType::String],
                    result: NativeType::String,
                },
                &[left, right],
            );
        }
        let equal = runtime_call(
            builder,
            module,
            abi::STRING_EQUAL,
            &ir::Signature {
                parameters: vec![NativeType::String, NativeType::String],
                result: NativeType::Bool,
            },
            &[left, right],
        )?;
        return match operator {
            BinaryOp::Equal => Ok(equal),
            BinaryOp::NotEqual => {
                let one = builder.ins().iconst(types::I8, 1);
                Ok(builder.ins().bxor(equal, one))
            }
            _ => Err(native_error(format!(
                "native String values do not support operator `{operator:?}`"
            ))),
        };
    }
    if operand_type == NativeType::Float {
        let result = match operator {
            BinaryOp::Add => builder.ins().fadd(left, right),
            BinaryOp::Subtract => builder.ins().fsub(left, right),
            BinaryOp::Multiply => builder.ins().fmul(left, right),
            BinaryOp::Divide => builder.ins().fdiv(left, right),
            BinaryOp::Equal => return Ok(float_comparison(builder, FloatCC::Equal, left, right)),
            BinaryOp::NotEqual => {
                return Ok(float_comparison(builder, FloatCC::NotEqual, left, right));
            }
            BinaryOp::Less => return Ok(float_comparison(builder, FloatCC::LessThan, left, right)),
            BinaryOp::LessEqual => {
                return Ok(float_comparison(
                    builder,
                    FloatCC::LessThanOrEqual,
                    left,
                    right,
                ));
            }
            BinaryOp::Greater => {
                return Ok(float_comparison(builder, FloatCC::GreaterThan, left, right));
            }
            BinaryOp::GreaterEqual => {
                return Ok(float_comparison(
                    builder,
                    FloatCC::GreaterThanOrEqual,
                    left,
                    right,
                ));
            }
            _ => {
                return Err(native_error(format!(
                    "operator `{operator:?}` is invalid for Float"
                )));
            }
        };
        return Ok(result);
    }
    let result = match operator {
        BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply => {
            let loc = builder.srcloc();
            builder.set_srcloc(super::overflow_branch::check_location());
            let pair = match operator {
                BinaryOp::Add => builder.ins().sadd_overflow(left, right),
                BinaryOp::Subtract => builder.ins().ssub_overflow(left, right),
                BinaryOp::Multiply => builder.ins().smul_overflow(left, right),
                _ => unreachable!(),
            };
            let detail = zero_i64(builder);
            let limit = zero_i64(builder);
            fail_if(
                builder,
                module,
                pair.1,
                abi::failure::INTEGER_OVERFLOW,
                detail,
                limit,
            )?;
            builder.set_srcloc(loc);
            pair.0
        }
        BinaryOp::Divide => {
            let zero_divisor = builder.ins().icmp_imm_s(IntCC::Equal, right, 0);
            let minimum = builder.ins().icmp_imm_s(IntCC::Equal, left, i64::MIN);
            let negative_one = builder.ins().icmp_imm_s(IntCC::Equal, right, -1);
            let overflow = builder.ins().band(minimum, negative_one);
            let invalid = builder.ins().bor(zero_divisor, overflow);
            let limit = zero_i64(builder);
            fail_if(
                builder,
                module,
                invalid,
                abi::failure::DIVISION,
                right,
                limit,
            )?;
            builder.ins().sdiv(left, right)
        }
        BinaryOp::BitAnd => builder.ins().band(left, right),
        BinaryOp::BitOr => builder.ins().bor(left, right),
        BinaryOp::BitXor => builder.ins().bxor(left, right),
        BinaryOp::ShiftLeft | BinaryOp::ShiftRight => {
            let invalid = builder
                .ins()
                .icmp_imm_u(IntCC::UnsignedGreaterThan, right, 7);
            let detail = right;
            let limit = builder.ins().iconst(types::I64, 7);
            fail_if(
                builder,
                module,
                invalid,
                abi::failure::INVALID_SHIFT,
                detail,
                limit,
            )?;
            if operator == BinaryOp::ShiftLeft {
                builder.ins().ishl(left, right)
            } else {
                builder.ins().ushr(left, right)
            }
        }
        BinaryOp::Equal => integer_comparison(builder, IntCC::Equal, left, right),
        BinaryOp::NotEqual => integer_comparison(builder, IntCC::NotEqual, left, right),
        BinaryOp::Less => integer_comparison(builder, IntCC::SignedLessThan, left, right),
        BinaryOp::LessEqual => {
            integer_comparison(builder, IntCC::SignedLessThanOrEqual, left, right)
        }
        BinaryOp::Greater => integer_comparison(builder, IntCC::SignedGreaterThan, left, right),
        BinaryOp::GreaterEqual => {
            integer_comparison(builder, IntCC::SignedGreaterThanOrEqual, left, right)
        }
    };
    Ok(result)
}

pub(super) fn runtime_call(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    name: &str,
    source_signature: &ir::Signature,
    arguments: &[ClifValue],
) -> Result<ClifValue, FosterError> {
    runtime_call_with_cleanup(builder, module, name, source_signature, arguments, &[])
}

pub(super) fn runtime_call_with_cleanup(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    name: &str,
    source_signature: &ir::Signature,
    arguments: &[ClifValue],
    cleanup: &[(super::cleanup::CleanupSource, super::FuncId)],
) -> Result<ClifValue, FosterError> {
    if arguments.len() != source_signature.parameters.len() {
        return Err(native_error(format!(
            "runtime helper `{name}` has inconsistent argument count"
        )));
    }
    if let Some(value) =
        super::references::lower(builder, module, name, source_signature, arguments)?
    {
        return Ok(value);
    }
    if name == abi::CANCELLATION_POINT {
        abi::verify_call(name, source_signature).map_err(native_error)?;
        let state = acquire_failure_state(builder, module)?;
        if builder.context_is_shared {
            // Body contexts are borrowed incoming parameters. Load only the
            // explicit ABI prefix; never depend on Rust's private RefCell layout.
            // This mutable load must remain observable across runtime calls.
            let flags = builder.ins().load(
                types::I16,
                super::MemFlagsData::trusted(),
                state,
                abi::poll_state::POLL_FLAGS_OFFSET,
            );
            let slow = builder.create_block();
            let fast = builder.create_block();
            let schedule = builder.create_block();
            let done = builder.create_block();
            let clear = builder.ins().iconst(types::I8, 0);
            builder.ins().brif(flags, slow, &[], fast, &[]);
            builder.switch_to_block(fast);
            builder.ins().jump(done, &[]);
            builder.switch_to_block(slow);
            builder.set_cold_block(slow);
            // An existing failure goes directly to cleanup, without spending a
            // scheduling tick or invoking a cancellation callback.
            let failed = inline_failure_pending(builder, state);
            propagate_native_failure_status(builder, module, failed, cleanup);
            let checked = builder.current_block().expect("clear poll failure state");
            builder.set_cold_block(checked);
            builder.ins().jump(schedule, &[]);
            builder.switch_to_block(schedule);
            builder.set_cold_block(schedule);
            let reference = runtime_reference(
                builder,
                module,
                abi::SCHEDULE_V1,
                &ir::Signature {
                    parameters: vec![NativeType::Opaque],
                    result: NativeType::Bool,
                },
            )?;
            let call = builder.ins().call(reference, &[state]);
            builder.failure_polls.push(call);
            builder.reference_facts.poll_calls.insert(call);
            // Cancellation, callbacks and suspension may have changed the slot.
            let pending = inline_failure_pending(builder, state);
            propagate_native_failure_status(builder, module, pending, cleanup);
            let resumed = builder
                .current_block()
                .expect("successful poll continuation");
            builder.set_cold_block(resumed);
            builder.ins().jump(done, &[]);
            builder
                .reference_facts
                .polls
                .push(super::reference_cache::PollJoin {
                    join: done,
                    fast,
                    resumed,
                });
            builder.check_facts.clear.insert(done, state);
            builder.switch_to_block(done);
            return Ok(clear);
        }
        let reference = runtime_reference(
            builder,
            module,
            abi::CANCELLATION_POINT_IN,
            &ir::Signature {
                parameters: vec![NativeType::Opaque],
                result: NativeType::Bool,
            },
        )?;
        let call = builder.ins().call(reference, &[state]);
        builder.failure_polls.push(call);
        if builder.uncached_poll.is_none() {
            builder.uncached_poll =
                Some(runtime_reference(builder, module, name, source_signature)?);
        }
        let result = builder.inst_results(call)[0];
        propagate_native_failure_status(builder, module, result, cleanup);
        return Ok(result);
    }
    let reference = runtime_reference(builder, module, name, source_signature)?;
    let call = builder.ins().call(reference, arguments);
    if super::memory_effects::runtime_effects(name).observes_execution {
        builder
            .memory_effects
            .record(call, super::memory_effects::Effect::Observation);
    }
    let result = builder.inst_results(call)[0];
    if name == abi::CANCELLATION_POINT_IN {
        // The poll already queried failure after handling cooperative scheduling.
        propagate_native_failure_status(builder, module, result, cleanup);
    } else if name == abi::FAIL {
        // FAIL always records a failure. Re-querying it would also force a
        // frame-state acquisition onto successful arithmetic paths merely
        // because their cold overflow branch can fail.
        let pending = builder.ins().iconst(types::I8, 1);
        propagate_native_failure_status(builder, module, pending, cleanup);
    } else if matches!(name, abi::ASSERT | abi::STRING_GET | abi::PARSE_FLOAT) {
        propagate_native_failure_with_cleanup(builder, module, cleanup)?;
    }
    Ok(result)
}

fn runtime_reference(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    name: &str,
    source_signature: &ir::Signature,
) -> Result<cranelift_codegen::ir::FuncRef, FosterError> {
    let contract = abi::verify_call(name, source_signature).map_err(native_error)?;
    // ALLOC supplies zeroed storage; DEALLOC only consumes its address. Neither
    // introduces or replaces initialized callable slots. Only the compiler's
    // subsequent immutable-slot stores establish that provenance.
    if !matches!(name, abi::ALLOC | abi::DEALLOC) {
        module
            .callable_cleanup
            .unknown_result(source_signature.result);
        for &parameter in &source_signature.parameters {
            module.callable_cleanup.unknown_result(parameter);
        }
    }
    let pointer_type = module.target_config().pointer_type();
    let mut signature = module.make_signature();
    signature
        .params
        .extend(contract.parameters.iter().map(|(wire, _)| {
            super::abi_parameter(cranelift_representation(
                wire.representation(),
                pointer_type,
            ))
        }));
    signature
        .returns
        .push(super::abi_parameter(cranelift_representation(
            contract.result.representation(),
            pointer_type,
        )));
    let function = module
        .declare_function(name, Linkage::Import, &signature)
        .map_err(|error| {
            native_error(format!("cannot declare native runtime `{name}`: {error}"))
        })?;
    Ok(module.declare_func_in_func(function, builder.func))
}

/// Generated frames return normally on failure: no unwinding through Cranelift frames.
/// The thread retains the error; callers check it before treating a return as a result.
pub(super) fn propagate_native_failure(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
) -> Result<(), FosterError> {
    propagate_native_failure_with_cleanup(builder, module, &[])
}

fn acquire_failure_state(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
) -> Result<ClifValue, FosterError> {
    let state = if let Some(state) = builder.failure_state {
        state
    } else {
        let state = runtime_call(
            builder,
            module,
            abi::EXECUTION_STATE_V2,
            &ir::Signature {
                parameters: vec![],
                result: NativeType::Opaque,
            },
            &[],
        )?;
        let cranelift_codegen::ir::ValueDef::Result(acquire, _) = builder.func.dfg.value_def(state)
        else {
            unreachable!("runtime call produces an instruction result")
        };
        // The first emitted check can be inside either arm of a branch or a
        // loop. Provisionally define its handle before entry instructions so
        // it dominates every use during lowering. Finalization removes it or
        // chooses a dominating block outside cycles. The getter takes no
        // arguments and cannot raise a language failure.
        builder.func.layout.remove_inst(acquire);
        let entry = builder
            .func
            .layout
            .entry_block()
            .expect("native entry block");
        if let Some(first) = builder.func.layout.first_inst(entry) {
            builder.func.layout.insert_inst(acquire, first);
        } else {
            builder.func.layout.append_inst(acquire, entry);
        }
        builder.failure_state = Some(state);
        builder.uncached_failure = Some(runtime_reference(
            builder,
            module,
            abi::FAILURE_PENDING,
            &ir::Signature {
                parameters: vec![],
                result: NativeType::Bool,
            },
        )?);
        state
    };
    Ok(state)
}

/// Internal generated-call ABI. Boundary adapters acquire once; generated bodies
/// forward their borrowed parameter without resolving May's execution context.
pub(super) fn context_argument(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
) -> Result<ClifValue, FosterError> {
    let state = acquire_failure_state(builder, module)?;
    builder.context_is_shared = true;
    Ok(state)
}

pub(super) fn propagate_native_failure_with_cleanup(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    cleanup: &[(super::cleanup::CleanupSource, super::FuncId)],
) -> Result<(), FosterError> {
    let state = acquire_failure_state(builder, module)?;
    if builder.context_is_shared {
        let pending = inline_failure_pending(builder, state);
        propagate_native_failure_status(builder, module, pending, cleanup);
        return Ok(());
    }
    let pending = runtime_call(
        builder,
        module,
        abi::FAILURE_PENDING_IN,
        &ir::Signature {
            parameters: vec![NativeType::Opaque],
            result: NativeType::Bool,
        },
        &[state],
    )?;
    let cranelift_codegen::ir::ValueDef::Result(read, _) = builder.func.dfg.value_def(pending)
    else {
        unreachable!("failure status is returned by a call")
    };
    builder.failure_reads.push(read);
    propagate_native_failure_status(builder, module, pending, cleanup);
    Ok(())
}

fn inline_failure_pending(builder: &mut FunctionBuilder<'_>, state: ClifValue) -> ClifValue {
    // Observation only: no scheduler, cancellation callback, or budget update.
    // The versioned execution-state getter guarantees this prefix's layout.
    let value = builder.ins().load(
        types::I8,
        super::MemFlagsData::trusted(),
        state,
        abi::poll_state::FAILURE_PENDING_OFFSET,
    );
    if let cranelift_codegen::ir::ValueDef::Result(inst, _) = builder.func.dfg.value_def(value) {
        builder.check_facts.observations.insert(inst, state);
    }
    value
}

fn propagate_native_failure_status(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    pending: ClifValue,
    cleanup: &[(super::cleanup::CleanupSource, super::FuncId)],
) {
    let actions = cleanup
        .iter()
        .chain(builder.cleanup())
        .copied()
        .collect::<Vec<_>>();
    let existing = builder.failure_return(&actions);
    let failed = existing.unwrap_or_else(|| builder.create_block());
    let continuation = builder.create_block();
    if let Some(state) = builder.failure_state {
        builder.check_facts.clear.insert(continuation, state);
    }
    builder.ins().brif(pending, failed, &[], continuation, &[]);
    if existing.is_some() {
        builder.switch_to_block(continuation);
        return;
    }
    builder.remember_failure_return(actions.clone(), failed);
    builder.switch_to_block(failed);
    builder.set_cold_block(failed);
    for (value, release) in actions {
        let value = match value {
            super::cleanup::CleanupSource::Value(value) => value,
            super::cleanup::CleanupSource::Home(home) => {
                let pointer_type = module.target_config().pointer_type();
                builder
                    .ins()
                    .stack_load(pointer_type, pointer_type, home, 0)
            }
        };
        let release = module.declare_func_in_func(release, builder.func);
        builder.ins().call(release, &[value]);
    }
    let ty = builder.func.signature.returns[0].value_type;
    let placeholder = if ty == types::F64 {
        builder.ins().f64const(0.0)
    } else {
        builder.ins().iconst(ty, 0)
    };
    builder.ins().return_(&[placeholder]);
    builder.switch_to_block(continuation);
}

pub(super) fn fail_if(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    condition: ClifValue,
    kind: i64,
    detail: ClifValue,
    limit: ClifValue,
) -> Result<(), FosterError> {
    fail_if_with_cleanup(builder, module, condition, kind, detail, limit, &[])
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fail_if_with_cleanup(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    condition: ClifValue,
    kind: i64,
    detail: ClifValue,
    limit: ClifValue,
    cleanup: &[(super::cleanup::CleanupSource, super::FuncId)],
) -> Result<(), FosterError> {
    let failed = builder.create_block();
    let continuation = builder.create_block();
    builder
        .ins()
        .brif(condition, failed, &[], continuation, &[]);
    builder.switch_to_block(failed);
    builder.set_cold_block(failed);
    let kind = builder.ins().iconst(types::I64, kind);
    runtime_call_with_cleanup(
        builder,
        module,
        abi::FAIL,
        &ir::Signature {
            parameters: vec![NativeType::Int, NativeType::Int, NativeType::Int],
            result: NativeType::Unit,
        },
        &[kind, detail, limit],
        cleanup,
    )?;
    builder.ins().jump(continuation, &[]);
    builder.switch_to_block(continuation);
    Ok(())
}

pub(super) fn zero_i64(builder: &mut FunctionBuilder<'_>) -> ClifValue {
    builder.ins().iconst(types::I64, 0)
}

pub(super) fn write_native_value(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    value: ClifValue,
    ty: NativeType,
) -> Result<(), FosterError> {
    let (helper, parameters) = match ty {
        NativeType::Unit => (abi::WRITE_UNIT, Vec::new()),
        NativeType::Bool => (abi::WRITE_BOOL, vec![NativeType::Bool]),
        NativeType::Int => (abi::WRITE_INT, vec![NativeType::Int]),
        NativeType::Float => (abi::WRITE_FLOAT, vec![NativeType::Float]),
        NativeType::CodePoint => (abi::WRITE_CODE_POINT, vec![NativeType::CodePoint]),
        NativeType::Byte => (abi::WRITE_BYTE, vec![NativeType::Byte]),
        NativeType::String => (abi::WRITE_STRING, vec![NativeType::String]),
        NativeType::Object(_) | NativeType::Opaque => (abi::WRITE_OBJECT, vec![NativeType::Opaque]),
    };
    let arguments = if parameters.is_empty() {
        Vec::new()
    } else {
        vec![value]
    };
    runtime_call(
        builder,
        module,
        helper,
        &ir::Signature {
            parameters,
            result: NativeType::Unit,
        },
        &arguments,
    )?;
    Ok(())
}

pub(super) fn write_native_separator(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
) -> Result<(), FosterError> {
    runtime_call(
        builder,
        module,
        abi::WRITE_SEPARATOR,
        &ir::Signature {
            parameters: Vec::new(),
            result: NativeType::Unit,
        },
        &[],
    )?;
    Ok(())
}

pub(super) fn write_native_newline(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
) -> Result<(), FosterError> {
    runtime_call(
        builder,
        module,
        abi::WRITE_NEWLINE,
        &ir::Signature {
            parameters: Vec::new(),
            result: NativeType::Unit,
        },
        &[],
    )?;
    Ok(())
}

fn integer_comparison(
    builder: &mut FunctionBuilder<'_>,
    condition: IntCC,
    left: ClifValue,
    right: ClifValue,
) -> ClifValue {
    builder.ins().icmp(condition, left, right)
}

fn float_comparison(
    builder: &mut FunctionBuilder<'_>,
    condition: FloatCC,
    left: ClifValue,
    right: ClifValue,
) -> ClifValue {
    builder.ins().fcmp(condition, left, right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::FunctionBuilderContext;

    fn test_module() -> PhysicalModule {
        let isa = cranelift_native::builder()
            .unwrap()
            .finish(cranelift_codegen::settings::Flags::new(
                cranelift_codegen::settings::builder(),
            ))
            .unwrap();
        PhysicalModule::new(
            cranelift_object::ObjectBuilder::new(
                isa,
                "failure-state-test",
                cranelift_module::default_libcall_names(),
            )
            .unwrap(),
        )
    }

    #[test]
    fn failure_state_acquisition_dominates_checks_in_sibling_branches() {
        let mut module = test_module();
        let mut context = module.make_context();
        context.func.signature = module.make_signature();
        context
            .func
            .signature
            .params
            .push(cranelift_codegen::ir::AbiParam::new(types::I8));
        context
            .func
            .signature
            .returns
            .push(cranelift_codegen::ir::AbiParam::new(types::I64));
        let id = module
            .declare_function("branches", Linkage::Local, &context.func.signature)
            .unwrap();
        let mut builder_context = FunctionBuilderContext::new();
        {
            let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
            let entry = builder.create_block();
            let left = builder.create_block();
            let right = builder.create_block();
            let join = builder.create_block();
            builder.append_block_params_for_function_params(entry);
            builder.switch_to_block(entry);
            let condition = builder.block_params(entry)[0];
            builder.ins().brif(condition, left, &[], right, &[]);
            for branch in [left, right] {
                builder.switch_to_block(branch);
                propagate_native_failure(&mut builder, &mut module).unwrap();
                builder.ins().jump(join, &[]);
            }
            builder.switch_to_block(join);
            propagate_native_failure(&mut builder, &mut module).unwrap();
            let result = builder.ins().iconst(types::I64, 42);
            builder.ins().return_(&[result]);
            let state = builder.failure_state.unwrap();
            let cranelift_codegen::ir::ValueDef::Result(acquire, _) =
                builder.func.dfg.value_def(state)
            else {
                panic!("expected acquired state")
            };
            assert_eq!(builder.func.layout.first_inst(entry), Some(acquire));
            let calls = builder
                .func
                .layout
                .blocks()
                .flat_map(|block| builder.func.layout.block_insts(block))
                .filter(|inst| {
                    builder.func.dfg.insts[*inst].opcode() == cranelift_codegen::ir::Opcode::Call
                })
                .count();
            assert_eq!(calls, 4, "one acquisition and three status reads");
            builder.seal_all_blocks();
            builder.finalize(module.target_config());
        }
        // This rejects a cached value defined only in the first sibling branch.
        module.plan_function(id, &mut context).unwrap();
    }

    #[test]
    fn failure_only_branches_do_not_add_state_lookups_to_successful_arithmetic() {
        let mut module = test_module();
        let mut context = module.make_context();
        context.func.signature = module.make_signature();
        context
            .func
            .signature
            .params
            .push(cranelift_codegen::ir::AbiParam::new(types::I8));
        context
            .func
            .signature
            .returns
            .push(cranelift_codegen::ir::AbiParam::new(types::I64));
        let id = module
            .declare_function("arithmetic", Linkage::Local, &context.func.signature)
            .unwrap();
        let mut builder_context = FunctionBuilderContext::new();
        {
            let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
            let entry = builder.create_block();
            builder.append_block_params_for_function_params(entry);
            builder.switch_to_block(entry);
            let overflow = builder.block_params(entry)[0];
            let detail = builder.ins().iconst(types::I64, 0);
            fail_if(&mut builder, &mut module, overflow, 1, detail, detail).unwrap();
            let value = builder.ins().iconst(types::I64, 42);
            builder.ins().return_(&[value]);
            assert!(builder.failure_state.is_none());
            builder.seal_all_blocks();
            builder.finalize(module.target_config());
        }
        module.plan_function(id, &mut context).unwrap();
    }
}
