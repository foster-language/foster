#[test]
fn integer_literal_boundaries_survive_bytecode_round_trip() {
    for value in [i64::MIN, i64::MIN + 1, -1, 0, i64::MAX - 1, i64::MAX] {
        for source in [
            format!("func main() -> Int {{ {value} }}"),
            format!("const boundary = {value}\nfunc main() -> Int {{ boundary }}"),
        ] {
            let compilation = foster_compiler::compile(&source).unwrap();
            foster_compiler::native::prepare(&compilation).unwrap();
            for optimize in [false, true] {
                let program = foster_compiler::vm::compile_with_options(
                    &compilation,
                    foster_compiler::vm::CompileOptions { optimize },
                )
                .unwrap();
                let program = foster_vm::decode_program(
                    &foster_compiler::vm::encode_program(&program).unwrap(),
                )
                .unwrap()
                .into_verified()
                .unwrap();
                assert_eq!(
                    foster_vm::Machine::new(&program)
                        .run_main()
                        .unwrap()
                        .to_string(),
                    value.to_string(),
                    "{source}, optimize={optimize}"
                );
            }
        }
    }
}

#[test]
fn integer_literals_reject_out_of_range_magnitudes() {
    for literal in [
        "9223372036854775808",
        "9223372036854775809",
        "-9223372036854775809",
        "18446744073709551615",
        "18446744073709551616",
        "-18446744073709551616",
        "9999999999999999999999999999999999999999",
    ] {
        for source in [
            format!("func main() -> Int {{ {literal} }}"),
            format!("const boundary = {literal}\nfunc main() -> Int {{ boundary }}"),
            format!("func main() -> Int {{ branch 0 {{ {literal} -> 1\n_ -> 0 }} }}"),
        ] {
            let error = foster_compiler::compile(&source).unwrap_err();
            assert!(
                error.to_string().contains("integer is out of range"),
                "{source}: {error}"
            );
        }
    }
}

#[test]
fn negating_minimum_integer_still_overflows() {
    for expression in ["--9223372036854775808", "-(-9223372036854775808)"] {
        let compilation =
            foster_compiler::compile(&format!("func main() -> Int {{ {expression} }}")).unwrap();
        for optimize in [false, true] {
            let program = foster_compiler::vm::compile_with_options(
                &compilation,
                foster_compiler::vm::CompileOptions { optimize },
            )
            .unwrap()
            .into_verified()
            .unwrap();
            assert!(foster_vm::Machine::new(&program).run_main().is_err());
        }
    }
}

#[test]
fn numeric_conversions_survives_bytecode_round_trip() {
    let compilation = foster_compiler::compile(include_str!(
        "../../tests/fixtures/programs/numeric_conversions.fos"
    ))
    .unwrap();
    foster_compiler::native::prepare(&compilation).unwrap();
    for optimize in [false, true] {
        let program = foster_compiler::vm::compile_with_options(
            &compilation,
            foster_compiler::vm::CompileOptions { optimize },
        )
        .unwrap();
        let program =
            foster_vm::decode_program(&foster_compiler::vm::encode_program(&program).unwrap())
                .unwrap();
        assert_eq!(
            foster_vm::Machine::new(&program.into_verified().unwrap())
                .run_main()
                .unwrap()
                .to_string(),
            "42"
        );
    }
}

#[test]
fn numeric_conversions_checks_argument_types_and_counts() {
    for expression in [
        "Float.from(1.0)",
        "Int.from(1)",
        "1.0.round(2.0)",
        "1.0.truncate(true)",
    ] {
        let source =
            format!("import core.float.*\nimport core.int.*\nfunc main() -> () {{ {expression} }}");
        assert!(foster_compiler::compile(&source).is_err(), "{expression}");
    }
}
