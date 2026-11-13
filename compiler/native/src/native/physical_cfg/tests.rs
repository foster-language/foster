use super::*;

#[test]
fn physical_cfg_prunes_constant_edges_before_summaries_but_keeps_observable_paths() {
    // Literal false, literal true, memory-dependent, unhandled expression and
    // range-proven false. Dead cycles must not contaminate the call graph.
    for case in 0..5 {
        let isa = cranelift_native::builder()
            .unwrap()
            .finish(settings::Flags::new(settings::builder()))
            .unwrap();
        let mut module = PhysicalModule::new(
            ObjectBuilder::new(isa, "cfg-effects", default_libcall_names()).unwrap(),
        );
        let mut signature = module.make_signature();
        signature
            .params
            .extend([AbiParam::new(types::I64), AbiParam::new(types::I8)]);
        signature.returns.push(AbiParam::new(types::I64));
        let id = module
            .declare_function("tested", Linkage::Local, &signature)
            .unwrap();
        let mut callback_signature = module.make_signature();
        callback_signature.params.push(AbiParam::new(types::I64));
        let callback = module
            .declare_function("opaque_callback", Linkage::Import, &callback_signature)
            .unwrap();
        let mut context = module.make_context();
        context.func.signature = signature;
        let mut frontend = FunctionBuilderContext::new();
        let (bad, good, exit, effect_inst);
        {
            let mut b = FunctionBuilder::new(&mut context.func, &mut frontend);
            let entry = b.create_block();
            bad = b.create_block();
            good = b.create_block();
            exit = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.append_block_param(exit, types::I64);
            b.switch_to_block(entry);
            let pointer = b.block_params(entry)[0];
            let unknown = b.block_params(entry)[1];
            let first = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), pointer, 0);
            let condition = match case {
                0 => b.ins().iconst(types::I8, 0),
                1 => b.ins().iconst(types::I8, 1),
                2 => b.ins().load(types::I8, MemFlagsData::trusted(), pointer, 0),
                3 => b.ins().band(unknown, unknown),
                _ => {
                    let extended = b.ins().uextend(types::I64, unknown);
                    let bound = b.ins().iconst(types::I64, 255);
                    b.ins().icmp(IntCC::UnsignedGreaterThan, extended, bound)
                }
            };
            // Exercise boolean zero tests as well as direct constant branches.
            let zero = b.ins().iconst(types::I8, 0);
            let condition = b.ins().icmp(IntCC::NotEqual, condition, zero);
            b.ins().brif(condition, bad, &[], good, &[]);
            b.switch_to_block(good);
            b.ins().jump(exit, &[first.into()]);
            b.switch_to_block(bad);
            let replacement = b.ins().iconst(types::I64, 9);
            effect_inst = b
                .ins()
                .store(MemFlagsData::trusted(), replacement, pointer, 0);
            b.reference_facts.stores.insert(effect_inst);
            b.memory_effects.record(
                effect_inst,
                super::super::memory_effects::Effect::ValueWrite,
            );
            let target = module.declare_func_in_func(callback, b.func);
            b.ins().call(target, &[pointer]);
            b.ins().brif(unknown, bad, &[], exit, &[first.into()]);
            b.switch_to_block(exit);
            let result = b.block_params(exit)[0];
            b.ins().return_(&[result]);
            b.seal_all_blocks();
            b.finish(&mut module, id);
        }
        module.plan_function(id, &mut context).unwrap();
        let removed = matches!(case, 0 | 4);
        let body = &module.functions[0].body;
        assert_eq!(!body.layout.is_block_inserted(bad), removed);
        assert_eq!(body.layout.is_block_inserted(good), case != 1);
        assert!(body.layout.is_block_inserted(exit));
        let facts = &module.analysis_facts[&id];
        assert_eq!(facts.references.stores.contains(&effect_inst), !removed);
        assert_eq!(facts.memory.effect(effect_inst).is_some(), !removed);
        let once = body.display().to_string();
        // Idempotence: a second pruning pass cannot remove an unknown branch.
        let mut again = module.make_context();
        again.func = body.clone();
        run(&mut again, module.inner.isa()).unwrap();
        assert_eq!(again.func.display().to_string(), once);

        // A caller may reuse a load across this function only when its complete
        // surviving body proves no writes/reentry. Same-pointer aliases are real.
        let signature = module.functions[0].body.signature.clone();
        let caller = module
            .declare_function("caller", Linkage::Local, &signature)
            .unwrap();
        let mut context = module.make_context();
        context.func.signature = signature;
        let mut frontend = FunctionBuilderContext::new();
        let (first, second);
        {
            let mut b = FunctionBuilder::new(&mut context.func, &mut frontend);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            let args = b.block_params(entry).to_vec();
            first = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), args[0], 0);
            let ValueDef::Result(inst, _) = b.func.dfg.value_def(first) else {
                unreachable!()
            };
            b.reference_facts.loads.insert(inst);
            let target = module.declare_func_in_func(id, b.func);
            b.ins().call(target, &args);
            second = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), args[0], 0);
            let ValueDef::Result(inst, _) = b.func.dfg.value_def(second) else {
                unreachable!()
            };
            b.reference_facts.loads.insert(inst);
            let sum = b.ins().iadd(first, second);
            b.ins().return_(&[sum]);
            b.seal_all_blocks();
            b.finish(&mut module, caller);
        }
        module.plan_function(caller, &mut context).unwrap();
        super::super::function_summaries::run(&mut module).unwrap();
        assert_eq!(
            module.functions[0].summary(),
            if removed {
                FunctionSummary::default()
            } else {
                FunctionSummary::UNKNOWN
            }
        );
        let caller = &module.functions[1].body;
        assert_eq!(
            caller.dfg.resolve_aliases(first) == caller.dfg.resolve_aliases(second),
            removed
        );
    }
}

#[test]
fn physical_cfg_preserves_selected_phi_arguments_and_integer_width() {
    let isa = cranelift_native::builder()
        .unwrap()
        .finish(settings::Flags::new(settings::builder()))
        .unwrap();
    let module =
        PhysicalModule::new(ObjectBuilder::new(isa, "cfg-args", default_libcall_names()).unwrap());
    for (literal, immediate, expected) in [(0, 0, true), (-1, 255, true), (1, 0, false)] {
        let mut context = module.make_context();
        context
            .func
            .signature
            .returns
            .push(AbiParam::new(types::I64));
        let mut frontend = FunctionBuilderContext::new();
        let (term, selected, argument);
        {
            let mut b = cranelift_frontend::FunctionBuilder::new(&mut context.func, &mut frontend);
            let entry = b.create_block();
            selected = b.create_block();
            b.append_block_param(selected, types::I64);
            b.switch_to_block(entry);
            argument = b.ins().iconst(types::I64, 42);
            let other = b.ins().iconst(types::I64, 9);
            let narrow = b.ins().iconst(types::I8, literal);
            let immediate = b.ins().iconst(types::I8, immediate);
            let condition = b.ins().icmp(IntCC::Equal, narrow, immediate);
            term = b.ins().brif(
                condition,
                selected,
                &[argument.into()],
                selected,
                &[other.into()],
            );
            b.switch_to_block(selected);
            let result = b.block_params(selected)[0];
            b.ins().return_(&[result]);
            b.seal_all_blocks();
            b.finalize(module.target_config());
        }
        run(&mut context, module.inner.isa()).unwrap();
        cranelift_codegen::verify_function(&context.func, module.inner.isa()).unwrap();
        let InstructionData::Jump { destination, .. } = context.func.dfg.insts[term] else {
            panic!("constant edge not folded")
        };
        assert_eq!(destination.block(&context.func.dfg.value_lists), selected);
        let value = destination
            .args(&context.func.dfg.value_lists)
            .next()
            .unwrap()
            .as_value()
            .unwrap();
        assert_eq!(value == argument, expected);
    }
}
