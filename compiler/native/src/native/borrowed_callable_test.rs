use super::*;

#[test]
fn borrowed_effectful_callables_preserve_storage_replacement_and_cleanup() {
    let temporary = TemporaryDirectory::create().unwrap();
    let fixture =
        include_str!("../../../../tests/fixtures/programs/native_borrowed_effectful_callables.fos");
    let scalar =
        include_str!("../../../../tests/fixtures/programs/native_nested_scalar_callable.fos");
    let scalar_failure = scalar.replace(
        "assert(total == 42)",
        "assert(false, \"nested callable failed\")",
    );
    let failing = "type Token { value: Int }\nimpl Token { func deinit() -> () { println(self.value) } }\nfunc invoke(callback: &func(&Int) -> Int [mut $captures]) -> Int { callback(42) }\nfunc main() -> Int { let calls = 0\nlet token = Token { value: 77 }\nlet callback = [move token, & calls] (value: &Int) -> { calls = calls + 1\nprintln(calls)\nassert(false, \"borrowed callback failed\")\nvalue + token.value }\ninvoke(callback) }";
    for (name, source, error, expected) in [
        ("nested-scalar", scalar, None, "77\n42"),
        (
            "nested-scalar-failure",
            scalar_failure.as_str(),
            Some("assertion failed: nested callable failed"),
            "77\n42",
        ),
        (
            "factory",
            include_str!(
                "../../../../tests/fixtures/programs/native_borrowed_callable_factory.fos"
            ),
            None,
            "42",
        ),
        (
            "original",
            include_str!(
                "../../../../research/experiments/callable-specialization/borrowed_capture_repro.fos"
            ),
            None,
            "42",
        ),
        ("storage", fixture, None, "10\n77\n11\n42"),
        (
            "failure",
            failing,
            Some("assertion failed: borrowed callback failed"),
            "1\n77\n42",
        ),
    ] {
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            let result =
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize });
            if let Some(error) = error {
                assert_eq!(result.unwrap_err().message, error);
            } else {
                assert_eq!(result.unwrap(), crate::vm::Value::Integer(42));
            }
            let options = CompileOptions { optimize };
            let prepared = prepare_with_options(&compilation, options).unwrap();
            let artifact = prepared.compile_object(options).unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let invocation = if let Some(error) = error {
                format!(
                    "let result = embedded_execution(|| false, || unsafe {{ foster_native_entry() }}); assert_eq!(result.unwrap_err(), {error:?}); let value = 42; assert!(ARENA_LIVE.lock().unwrap().is_empty());"
                )
            } else {
                "let value = unsafe { foster_native_entry() }; assert!(ARENA_LIVE.lock().unwrap().is_empty());".to_owned()
            };
            let source =
                source.replace("let value = unsafe { foster_native_entry() };", &invocation);
            let executable = temporary.path.join(format!(
                "borrowed-callable-{name}-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "{name}, optimize={optimize}, status={}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .replace('\r', "")
                    .trim(),
                expected,
                "{name}, optimize={optimize}"
            );
        }
    }
}
