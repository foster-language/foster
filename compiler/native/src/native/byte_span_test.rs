use super::*;

#[test]
fn byte_span_copy_preserves_binary_text_and_bounds() {
    let temporary = TemporaryDirectory::create().unwrap();
    let fixture = include_str!("../../../../tests/fixtures/programs/byte_span_copy.fos");
    let mut cases = vec![(fixture.to_owned(), false)];
    for (start, end) in [(-1_i64, 0_i64), (0, 5), (3, 2), (i64::MIN, i64::MAX)] {
        cases.push((format!("import core.string.*\nfunc main() -> Int {{ let bytes = \"abcd\".bytes()\nbytes.slice({start}, {end})\n42 }}"), true));
    }
    for (index, (source, fails)) in cases.iter().enumerate() {
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            let program = crate::vm::compile_with_options(
                &compilation,
                crate::vm::CompileOptions { optimize },
            )
            .unwrap()
            .into_verified()
            .unwrap();
            let result = crate::vm::Machine::new(&program).run_main();
            if *fails {
                assert_eq!(
                    result.unwrap_err().message,
                    "assertion failed: byte slice is out of bounds"
                );
            } else {
                assert_eq!(result.unwrap().to_string(), "42");
            }
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let source = if *fails {
                source.replace("let value = unsafe { foster_native_entry() };", "let result = embedded_execution(|| false, || unsafe { foster_native_entry() }); assert_eq!(result.unwrap_err(), \"assertion failed: byte slice is out of bounds\"); assert!(ARENA_LIVE.lock().unwrap().is_empty()); let value = 42;")
            } else {
                source.replace("let value = unsafe { foster_native_entry() };", "let value = unsafe { foster_native_entry() }; assert!(ARENA_LIVE.lock().unwrap().is_empty());")
            };
            let executable = temporary.path.join(format!(
                "byte-span-{index}-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "case {index}, optimized={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        }
    }
}
