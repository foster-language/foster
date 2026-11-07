#[test]
fn method_inlining_bounds_growth_in_large_callers() {
    use foster_compiler::codegen::ir::{Instruction, PortableInstruction};
    let source = format!(
        "type Pair {{ left: Int, right: Int }}\nimpl Pair {{ func sum() -> Int {{ self.left + self.right }} }}\nfunc main() -> Int {{ let pair = Pair {{ left: 7, right: 3 }}\nlet total = 0\n{}total }}",
        "total = total + pair.sum()\n".repeat(100)
    );
    let compilation = foster_compiler::compile(&source).unwrap();
    let shared = compilation.shared_program(true).unwrap();
    let main = &shared.functions()[&shared.metadata().main.unwrap()];
    let remaining = main
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter(|entry| {
            matches!(
                entry.instruction,
                Instruction::Portable(PortableInstruction::CallMethod { .. })
            )
        })
        .count();
    assert!(
        remaining > 0 && remaining < 100,
        "remaining calls: {remaining}"
    );
    for optimize in [false, true] {
        let program = foster_compiler::vm::compile_with_options(
            &compilation,
            foster_compiler::vm::CompileOptions { optimize },
        )
        .unwrap()
        .into_verified()
        .unwrap();
        assert_eq!(
            foster_vm::Machine::new(&program)
                .run_main()
                .unwrap()
                .to_string(),
            "1000"
        );
    }
    foster_compiler::native::prepare(&compilation).unwrap();
}
