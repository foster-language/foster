use foster::vm::Value;

#[test]
fn for_headers_allow_records_in_delimited_expressions() {
    let source = "type Item { value: Int }\n        func values(item: &Item) -> List<Int> { [item.value] }\n        func main() -> Int {\n            let total = 0\n            for item in [Item { value: 10 }] { total = total + item.value }\n            for item in values(Item { value: 12 }) { total = total + item }\n            for item in [(Item { value: 20 }).value] { total = total + item }\n            total\n        }";
    let compilation = foster::compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap(),
            Value::Integer(42)
        );
    }
    assert!(
        foster::parse_recovering(source)
            .unwrap()
            .diagnostics
            .is_empty()
    );
}

#[test]
fn for_matches_an_explicit_iterator_and_option_loop() {
    let body =
        "visits = visits + 1\ncontinue if item == 2\nbreak if item == 4\ntotal = total + item\n()";
    for iteration in [
        format!("for item in values(& calls) {{ {body} }}"),
        format!(
            "let source = values(& calls)\n            let cursor = source.iterator()\n            loop {{\n                branch cursor.next() {{\n                    Option.None -> {{ break }}\n                    Option.Some(item) -> {{ {body} }}\n                }}\n            }}"
        ),
    ] {
        let source = format!(
            "import core.option.*\n\n            type Calls {{ count: Int }}\n            func values(calls: &Calls) -> List<Int> {{\n                calls.count = calls.count + 1\n                [1, 2, 3, 4, 5]\n            }}\n            func main() -> Int {{\n                let calls = Calls {{ count: 0 }}\n                let visits = 0\n                let total = 0\n                {iteration}\n                assert(calls.count == 1)\n                assert(visits == 4)\n                assert(total == 4)\n                42\n            }}"
        );
        let compilation = foster::compile(&source).unwrap();
        for optimize in [false, true] {
            assert_eq!(
                foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                    .unwrap(),
                Value::Integer(42)
            );
        }
    }
}

#[test]
fn for_loops_run_with_both_optimization_modes() {
    let compilation = foster::compile(include_str!("../fixtures/programs/for_loops.fos")).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap(),
            Value::Integer(42)
        );
    }
}

#[test]
fn for_loops_need_no_imports_and_do_not_capture_option_names() {
    let source = "enum Option = Some(Int) | None\nfunc main() -> Int { let total = 0\nfor item in [20, 22] { total = total + item }\ntotal }";
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
    let compilation = foster::compile(source).unwrap();
    let module = compilation.hir.module_named("main").unwrap();
    assert!(compilation.hir.modules[module].imports.is_empty());
    assert!(
        compilation.hir.modules[module]
            .imports_with_spans
            .is_empty()
    );
}

#[test]
fn for_loop_bindings_do_not_leak() {
    let error =
        foster::compile("func main() { for item in [1] { let inside = item }\nprintln(item) }")
            .unwrap_err();
    assert!(error.message.contains("item"), "{error:?}");
    assert!(
        foster::compile("func main() { for item in [1] { let inside = item }\nprintln(inside) }")
            .is_err()
    );
    assert_eq!(
        foster::run("func main() -> Int { for item in [1] { item }\nlet item = 42\nitem }")
            .unwrap(),
        Value::Integer(42)
    );
}

#[test]
fn for_loops_reject_invalid_headers_and_non_iterable_values() {
    for source in [
        "func main() { for in [1] {} }",
        "func main() { for item [1] {} }",
        "func main() { for item in {} }",
        "func main() { for item in [1] }",
    ] {
        assert!(foster::parse(source).is_err(), "{source}");
    }
    let error = foster::compile("func main() { for item in 42 {} }").unwrap_err();
    assert!(error.message.contains("iterator"), "{error:?}");
}

#[test]
fn for_loops_work_in_recovering_parser_and_nested_functions() {
    let source = "func main() -> Int { func sum() -> Int { let n = 0\nfor item in [20, 22] { n = n + item }\nn }\nsum() }";
    let parsed = foster::parse_recovering(source).unwrap();
    assert!(parsed.diagnostics.is_empty());
    let package = foster::package::Package::from_program_with_core("main", parsed.program).unwrap();
    assert_eq!(
        foster::vm::run(&foster::compiler::check(package).unwrap()).unwrap(),
        Value::Integer(42)
    );
}

#[test]
fn for_loops_allow_unconditional_control_transfers() {
    let source = "func first() -> Int { for item in [42] { return item }\n0 }\nfunc main() -> Int { let count = 0\nfor item in [1, 2, 3] { count = count + 1\ncontinue }\nassert(count == 3)\nfirst() }";
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
}

#[test]
fn immediate_int_range_snapshots_bounds_and_exits_large_ranges_early() {
    let source = r#"import core.int
        func main() -> Int {
            let end = 9
            let sum = 0
            for i in 2.range(end) {
                end = 0
                continue if i == 3
                sum = sum+i
            }
            for _ in 0.range(10000) { break }
            for _ in 4.range(2) { sum = 0 }
            sum
        }"#;
    let compilation = foster::compile(source).unwrap();
    let module = compilation.hir.module_named("main").unwrap();
    let main = compilation.hir.function_named(module, "main").unwrap();
    let program = foster::vm::compile_with_options(
        &compilation,
        foster::vm::CompileOptions { optimize: false },
    )
    .unwrap();
    assert!(
        !program.functions[&main]
            .body
            .instructions
            .iter()
            .any(|op| matches!(op, foster::vm::Instruction::MatchPattern { .. }))
    );
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap(),
            Value::Integer(32)
        );
    }
}

#[test]
fn counted_range_preserves_materialized_ranges_and_custom_methods() {
    let source = r#"import core.int
        type Numbers { value: Int }
        impl Numbers {
            func range(end: Int) -> List<Int> { [self.value,end] }
        }
        func main() -> Int {
            let values = 10.range(12)
            let numbers = Numbers {value: 20}
            let sum = values[1]
            for value in numbers.range(11) { sum = sum+value }
            sum
        }"#;
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
}

#[test]
fn range_receiver_observes_argument_effects_at_method_entry() {
    let source = r#"import core.int
        func change(value: &Int) -> Int { value = 3
            6 }
        func main() -> Int {
            let start = 1
            let total = 0
            for value in start.range(change(start)) { total = total+value }
            total
        }"#;
    let compilation = foster::compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap(),
            Value::Integer(12)
        );
    }
}

#[test]
fn counted_list_keeps_borrowed_items_and_loop_transfers() {
    let source = r#"func bump(x: &Int) { x = x+1 }
        func main() -> Int {
            let xs = [1,2,3,4]
            let total = 0
            for x in xs {
                continue if x == 2
                break if x == 4
                bump(x)
                total = total+x
            }
            total+xs[0]+xs[2]
        }"#;
    let compilation = foster::compile(source).unwrap();
    let module = compilation.hir.module_named("main").unwrap();
    let main = compilation.hir.function_named(module, "main").unwrap();
    for optimize in [false, true] {
        let options = foster::vm::CompileOptions { optimize };
        let program = foster::vm::compile_with_options(&compilation, options).unwrap();
        assert!(
            !program.functions[&main]
                .body
                .instructions
                .iter()
                .any(|i| matches!(i, foster::vm::Instruction::MatchPattern { .. }))
        );
        assert_eq!(
            foster::vm::Machine::new(&program.into_verified().unwrap())
                .run_main()
                .unwrap(),
            Value::Integer(12)
        );
    }
}
