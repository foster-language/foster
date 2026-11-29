use super::*;

#[test]
fn quotient_products_require_exact_signed_operands() {
    for mode in 0..7 {
        let mut f = Function::new();
        f.signature.params = vec![AbiParam::new(types::I64); 3];
        f.signature.returns = vec![AbiParam::new(types::I64)];
        let mut context = FunctionBuilderContext::new();
        let (multiply, subtract);
        {
            let mut b = cranelift_frontend::FunctionBuilder::new(&mut f, &mut context);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            let p = b.block_params(entry).to_vec();
            let q = if mode == 4 {
                b.ins().udiv(p[0], p[1])
            } else {
                b.ins().sdiv(p[0], p[1])
            };
            let d = if mode == 2 { p[2] } else { p[1] };
            let (product, overflow) = if mode == 1 {
                b.ins().smul_overflow(d, q)
            } else {
                b.ins().smul_overflow(q, d)
            };
            let x = if mode == 3 { p[2] } else { p[0] };
            let (result, underflow) = if mode == 5 {
                b.ins().ssub_overflow(product, x)
            } else if mode == 6 {
                b.ins().ssub_overflow(x, q)
            } else {
                b.ins().ssub_overflow(x, product)
            };
            multiply = overflow;
            subtract = underflow;
            b.ins().return_(&[result]);
            b.seal_all_blocks();
        }
        run(&mut f);
        let removed = |value| {
            let value = f.dfg.resolve_aliases(value);
            matches!(f.dfg.value_def(value), ValueDef::Result(i, 0)
                if matches!(f.dfg.insts[i], InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } if imm.bits()==0))
        };
        assert_eq!(removed(multiply), ![2, 4].contains(&mode), "mode={mode}");
        assert_eq!(removed(subtract), mode <= 1, "mode={mode}");
        assert!(
            f.layout
                .blocks()
                .flat_map(|b| f.layout.block_insts(b))
                .any(|i| matches!(f.dfg.insts[i].opcode(), Opcode::Sdiv | Opcode::Udiv))
        );
        cranelift_codegen::verify_function(&f, &settings::Flags::new(settings::builder())).unwrap();
    }
}
