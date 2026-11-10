use super::*;

#[test]
fn infinite_loops_preserve_cleanup_until_cancellation() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static POLLS: AtomicUsize = AtomicUsize::new(0);
    fn cancel() -> bool {
        POLLS.fetch_add(1, Ordering::Relaxed) > 30
    }
    let prefix = "type Watched { value: Int }\nimpl Watched { func deinit() -> () { println(99)\npanic(\"destructor ran\") } }\ntype Holder { child: Watched }\n";
    let temporary = TemporaryDirectory::create().unwrap();
    for (name, body) in [
        (
            "direct",
            "func main() -> Int { let item = Watched { value: 42 }\nloop {} }",
        ),
        (
            "nested",
            "func main() -> Int { let item = Holder { child: Watched { value: 42 } }\nloop {} }",
        ),
        (
            "parameter",
            "func hold(item: Holder) -> Int { loop {} }\nfunc main() -> Int { hold(Holder { child: Watched { value: 42 } }) }",
        ),
    ] {
        let compilation = crate::compile(&format!("{prefix}{body}")).unwrap();
        for optimize in [false, true] {
            POLLS.store(0, Ordering::Relaxed);
            let program = crate::vm::compile_with_options(
                &compilation,
                crate::vm::CompileOptions { optimize },
            )
            .unwrap();
            let encoded = foster_bytecode::encode_program(&program).unwrap();
            let program = foster_bytecode::decode_program(&encoded)
                .unwrap()
                .into_verified()
                .unwrap();
            let error = crate::vm::Machine::new(&program)
                .with_cancellation_probe(cancel)
                .run_main()
                .unwrap_err();
            assert_eq!(
                error.message, "execution cancelled",
                "VM {name}, optimized={optimize}"
            );
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("fn main() {", "static POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
                .replace("let value = unsafe { foster_native_entry() };", "let result = embedded_execution(|| POLLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 30, || unsafe { foster_native_entry() }); assert_eq!(result.unwrap_err(), \"execution cancelled\"); assert!(ARENA_LIVE.lock().unwrap().is_empty()); let value = 42;");
            let executable = temporary.path.join(format!(
                "loop-cleanup-{name}-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "native {name}, optimized={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .replace('\r', "")
                    .trim(),
                "99\n42"
            );
        }
    }
}
