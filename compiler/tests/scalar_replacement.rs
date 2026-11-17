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
fn cfg_benchmark_records_are_eliminated_and_checksums_match() {
    for (source, expected) in [
        (
            include_str!("../../benchmarks/native_runtime/record_cfg_branch.fos"),
            "70",
        ),
        (
            include_str!("../../benchmarks/native_runtime/record_cfg_loop.fos"),
            "85",
        ),
        (
            include_str!("../../benchmarks/native_runtime/record_cfg_merge.fos"),
            "70",
        ),
    ] {
        let compilation =
            foster_compiler::compile(&source.replace("index < 100000", "index < 10")).unwrap();
        assert_eq!(records(&compilation, true, "main"), 0);
        run(&compilation, expected);
    }
}

#[test]
fn scalar_replacement_carries_fields_through_diamonds_and_loop_backedges() {
    for source in [
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 42 }\nlet i = 0\nwhile i < 2 { i = i + 1 }\npair.value }",
        "type Pair { left: Int, right: Int }\nfunc main() -> Int { let pair = Pair { left: 0, right: 1 }\nlet i = 0\nwhile i < 3 { if i == 1 { pair.left = pair.left + 10 }\npair.left = pair.left + 1\ni = i + 1 }\npair.left + pair.right + 28 }",
        "type Pair { value: Int }\nfunc main() -> Int { let i = 0\nlet total = 0\nwhile i < 4 { let pair = branch { i < 2 -> Pair { value: i + 8 }\n_ -> Pair { value: i + 9 } }\nif i == 0 { pair.value = pair.value + 2 }\ntotal = total + pair.value\ni = i + 1 }\ntotal }",
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 0 }\nlet i = 0\nwhile i < 3 { let j = 0\nwhile j < 2 { pair.value = pair.value + 7\nj = j + 1 }\ni = i + 1 }\npair.value }",
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 0 }\nlet i = 0\nloop { i = i + 1\ncontinue if i == 2\npair.value = pair.value + 14\nbreak if i == 4 }\npair.value }",
        "type Pair { left: Int, right: Int }\nfunc main() -> Int { let a = Pair { left: 0, right: 1 }\nlet b = Pair { left: 40, right: 2 }\nlet i = 0\nwhile i < 3 { let temp = move a\na = move b\nb = move temp\ni = i + 1 }\na.left + a.right }",
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 9 }\nlet i = 0\nwhile i < 3 { pair = Pair { value: i + 40 }\ni = i + 1 }\npair.value }",
        "type Pair { value: Int }\nfunc main() -> Int { let seed = 20\nlet pair = Pair { value: seed }\nlet i = 0\nwhile i < 2 { seed = 99\nassert(pair.value == 20)\ni = i + 1 }\nseed = 42\npair.value = seed\nif i == 2 { seed = 88 }\npair.value }",
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 40 }\nlet i = 0\nwhile i < 3 { return pair.value if i == 2\npair.value = pair.value + 1\ni = i + 1 }\n0 }",
    ] {
        let compilation =
            foster_compiler::compile(source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(records(&compilation, true, "main"), 0, "{source}");
        run(&compilation, "42");
    }
}

#[test]
fn cfg_fields_preserve_all_scalar_representations() {
    let compilation = foster_compiler::compile("import core.byte\ntype Data { zero: Float, nan: Float, flag: Bool, point: CodePoint, octet: Byte, unit: () }\nfunc main() -> Int { let data = Data { zero: -0.0, nan: 0.0 / 0.0, flag: true, point: 'λ', octet: Byte.unchecked(255), unit: () }\nlet i = 0\nwhile i < 2 { assert(1.0 / data.zero < 0.0)\ndata.flag = not data.flag\ni = i + 1 }\nassert(data.nan != data.nan)\nassert(data.flag)\nassert(data.point == 'λ')\nassert(data.octet.int() == 255)\nassert(data.unit == ())\n42 }").unwrap();
    assert_eq!(records(&compilation, true, "main"), 0);
    run(&compilation, "42");
}

#[test]
fn escaping_or_unknown_inputs_keep_the_entire_cfg_component() {
    for source in [
        "type Pair { value: Int }\nfunc observe(pair: &Pair) -> Int { pair.value }\nfunc main() -> Int { let pair = Pair { value: 40 }\nlet i = 0\nwhile i < 2 { if i == 1 { assert(observe(pair) == 41) }\npair.value = pair.value + 1\ni = i + 1 }\npair.value }",
        "type Pair { value: Int }\nfunc make() -> Pair { Pair { value: 42 } }\nfunc main() -> Int { let i = 0\nlet total = 0\nwhile i < 2 { let pair = branch { i == 0 -> Pair { value: 42 }\n_ -> make() }\ntotal = total + pair.value\ni = i + 1 }\ntotal / 2 }",
        "type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 40 }\nlet i = 0\nwhile i < 2 { let view = & pair\nview.value = view.value + 1\ni = i + 1 }\npair.value }",
        "type Pair { value: Int }\nimpl Pair { func deinit() -> () {} }\nfunc main() -> Int { let pair = Pair { value: 40 }\nlet i = 0\nwhile i < 2 { pair.value = pair.value + 1\ni = i + 1 }\npair.value }",
    ] {
        let compilation =
            foster_compiler::compile(source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert!(records(&compilation, true, "main") > 0, "{source}");
        run(&compilation, "42");
    }
}

#[test]
fn cfg_scalar_replacement_preserves_taken_and_untaken_failures() {
    for fail in [false, true] {
        let source = format!(
            "type Pair {{ value: Int }}\nfunc main() -> Int {{ let pair = Pair {{ value: 40 }}\nlet i = 0\nwhile i < 2 {{ pair.value = pair.value + 1\ni = i + 1 }}\nif i == {} {{ return pair.value / (i - 2) }}\npair.value }}",
            if fail { 2 } else { 3 }
        );
        let compilation = foster_compiler::compile(&source).unwrap();
        assert_eq!(records(&compilation, true, "main"), 0);
        for optimize in [false, true] {
            let program = foster_compiler::vm::compile_with_options(
                &compilation,
                CompileOptions { optimize },
            )
            .unwrap()
            .into_verified()
            .unwrap();
            let result = foster_vm::Machine::new(&program).run_main();
            if fail {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap().to_string(), "42");
            }
        }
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

#[test]
fn scalar_replacement_counts_cfg_parameters_against_the_state_budget() {
    let fields = (0..32)
        .map(|i| format!("f{i}: Int"))
        .collect::<Vec<_>>()
        .join(", ");
    let initializers = (0..32)
        .map(|i| format!("f{i}: 42"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!(
        "type Wide {{ {fields} }}\nfunc main() -> Int {{ let item = Wide {{ {initializers} }}\n{}item.f0 }}",
        "if item.f0 == 42 { item.f0 = 42 }\n".repeat(50)
    );
    let compilation = foster_compiler::compile(&source).unwrap();
    assert!(records(&compilation, true, "main") > 0);
    run(&compilation, "42");
}
