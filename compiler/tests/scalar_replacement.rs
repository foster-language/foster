use foster_compiler::{
    codegen::ir::{Instruction as I, PortableInstruction as P},
    vm::CompileOptions,
};

fn records(
    compilation: &foster_compiler::compiler::Compilation,
    optimize: bool,
    name: &str,
) -> usize {
    let shared = compilation.shared_program(optimize).unwrap();
    let body = shared
        .functions()
        .values()
        .find(|b| b.name == name)
        .unwrap();
    body.blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter(|e| matches!(e.instruction, I::Portable(P::MakeRecord { .. })))
        .count()
}

fn run(compilation: &foster_compiler::compiler::Compilation, expected: &str) {
    for optimize in [false, true] {
        let program =
            foster_compiler::vm::compile_with_options(compilation, CompileOptions { optimize })
                .unwrap();
        let program =
            foster_vm::decode_program(&foster_compiler::vm::encode_program(&program).unwrap())
                .unwrap()
                .into_verified()
                .unwrap();
        assert_eq!(
            foster_vm::Machine::new(&program)
                .run_main()
                .unwrap()
                .to_string(),
            expected
        );
        foster_compiler::native::prepare_with_options(
            compilation,
            foster_compiler::native::CompileOptions { optimize },
        )
        .unwrap();
    }
}

#[test]
fn temporary_records_disappear_after_method_inlining_and_field_updates() {
    let compilation = foster_compiler::compile(include_str!(
        "../../tests/fixtures/programs/scalar_replacement.fos"
    ))
    .unwrap();
    assert_eq!(records(&compilation, false, "main"), 1);
    assert_eq!(records(&compilation, true, "main"), 0);
    run(&compilation, "42");
    // Optimization never mutates the canonical graph.
    assert_eq!(records(&compilation, false, "main"), 1);
}

#[test]
fn scalar_replacement_snapshots_constructor_and_assignment_values() {
    let compilation = foster_compiler::compile("type Pair { left: Int, right: Int }\nfunc main() -> Int { let number = 20\nlet pair = Pair { left: number, right: 2 }\nnumber = 99\nlet before = pair.left\nnumber = 21\npair.left = number\nnumber = 88\nbefore + pair.left + pair.right - 1 }").unwrap();
    assert_eq!(records(&compilation, true, "main"), 0);
    run(&compilation, "42");
}

#[test]
fn scalar_replacement_preserves_float_bool_code_point_and_unit_fields() {
    let compilation = foster_compiler::compile("type Data { zero: Float, nan: Float, flag: Bool, point: CodePoint, unit: () }\nfunc main() -> Int { let data = Data { zero: -0.0, nan: 0.0 / 0.0, flag: true, point: 'λ', unit: () }\nassert(1.0 / data.zero < 0.0)\nassert(data.nan != data.nan)\nassert(data.flag)\nassert(data.point == 'λ')\nassert(data.unit == ())\n42 }").unwrap();
    assert_eq!(records(&compilation, true, "main"), 0);
    run(&compilation, "42");
}

#[test]
fn identity_observing_uses_and_nontrivial_cleanup_keep_records() {
    for source in [
        "type Pair { value: Int }\nfunc observe(pair: &Pair) -> Int { pair.value }\nfunc main() -> Int { let pair = Pair { value: 42 }\nobserve(pair) }",
        "type Pair { value: Int }\nfunc make() -> Pair { Pair { value: 42 } }\nfunc main() -> Int { make().value }",
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 42 }\nlet view = & pair\nview.value }",
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 42 }\nlet action = [& pair] () -> pair.value\naction() }",
        "type Pair { value: Int }\nfunc main() -> Int { let items = [Pair { value: 42 }]\nitems[0].value }",
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 42 }\nlet i = 0\nwhile i < 2 { i = i + 1 }\npair.value }",
        "type Pair { value: Int, text: String }\nfunc main() -> Int { let pair = Pair { value: 42, text: \"owned\" }\npair.value }",
        "type Pair { value: Int }\nimpl Pair { func deinit() -> () {} }\nfunc main() -> Int { let pair = Pair { value: 42 }\npair.value }",
        "type Pair { value: Int, other: Int }\nfunc main() -> Int { let pair = Pair { value: ??, other: 2 }\npair.value = 40\npair.value + pair.other }",
    ] {
        let compilation =
            foster_compiler::compile(source).unwrap_or_else(|error| panic!("{source}: {error}"));
        let name = if source.contains("func make()") {
            "make"
        } else {
            "main"
        };
        assert!(records(&compilation, true, name) > 0, "{source}");
        run(&compilation, "42");
    }
}

#[test]
fn replacing_a_borrowed_binding_keeps_the_original_storage() {
    let compilation = foster_compiler::compile("type Pair { value: Int }\nfunc replace(pair: &Pair) -> () { pair = Pair { value: 42 } }\nfunc main() -> Int { let pair = Pair { value: 1 }\nreplace(pair)\npair.value }").unwrap();
    assert!(records(&compilation, true, "replace") > 0);
    run(&compilation, "42");
}

#[test]
fn scalar_replacement_preserves_checked_failures() {
    for expression in ["pair.value + 1", "pair.value / 0", "pair.value / -1"] {
        let value = if expression.ends_with("+ 1") {
            "9223372036854775807"
        } else {
            "-9223372036854775808"
        };
        let compilation = foster_compiler::compile(&format!("type Pair {{ value: Int }}\nfunc main() -> Int {{ let pair = Pair {{ value: {value} }}\n{expression} }}")).unwrap();
        assert_eq!(records(&compilation, true, "main"), 0);
        for optimize in [false, true] {
            let program = foster_compiler::vm::compile_with_options(
                &compilation,
                CompileOptions { optimize },
            )
            .unwrap()
            .into_verified()
            .unwrap();
            assert!(foster_vm::Machine::new(&program).run_main().is_err());
        }
    }
}

#[test]
fn scalar_replacement_bounds_field_and_alias_state() {
    for (fields, updates) in [(33, 0), (32, 130)] {
        let declarations = (0..fields)
            .map(|i| format!("f{i}: Int"))
            .collect::<Vec<_>>()
            .join(", ");
        let initializers = (0..fields)
            .map(|i| format!("f{i}: 42"))
            .collect::<Vec<_>>()
            .join(", ");
        let source = format!(
            "type Wide {{ {declarations} }}\nfunc main() -> Int {{ let item = Wide {{ {initializers} }}\n{}item.f0 }}",
            "item.f0 = 42\n".repeat(updates)
        );
        let compilation = foster_compiler::compile(&source).unwrap();
        assert!(records(&compilation, true, "main") > 0);
        run(&compilation, "42");
    }
}
