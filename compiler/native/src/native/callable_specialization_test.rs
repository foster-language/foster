use super::*;

#[test]
fn known_callables_preserve_targets_captures_polls_and_failure_cleanup() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static POLLS: AtomicUsize = AtomicUsize::new(0);
    fn cancel() -> bool {
        POLLS.fetch_add(1, Ordering::Relaxed) > 30
    }
    let prefix = "type Token { value: Int }\nimpl Token { func deinit() -> () { println(77) } }\nfunc apply(parser: &func(&Int) -> Int, value: &Int) -> Int { parser(value) }\n";
    let cases = [
        (
            "success",
            include_str!("../../../../tests/fixtures/programs/native_known_callables.fos")
                .to_owned(),
            None,
            false,
            "10\n77\n11\n42",
        ),
        (
            "overflow",
            format!(
                "{prefix}func factory(offset: &Int) -> func(&Int) -> Int {{ (value: &Int) -> value + offset }}\nfunc main() -> Int {{ let held = Token {{ value: 40 }}\nlet parser = factory(9223372036854775807)\nlet result = apply(parser, 1)\nprintln(held.value)\nresult }}"
            ),
            Some("integer overflow"),
            false,
            "77\n42",
        ),
        (
            "cancel",
            format!(
                "{prefix}func factory(offset: &Int) -> func(&Int) -> Int {{ (value: &Int) -> value + offset }}\nfunc main() -> Int {{ let held = Token {{ value: 40 }}\nlet parser = factory(1)\nlet index = 0\nwhile index < 10000 {{ index = apply(parser, index) }}\nprintln(held.value)\n42 }}"
            ),
            Some("execution cancelled"),
            true,
            "77\n42",
        ),
        (
            "managed-failure",
            format!(
                "{prefix}func factory() -> func(&Int) -> Int {{ let held = Token {{ value: 40 }}\n(value: &Int) -> {{ assert(false, \"callback failed\")\nvalue + held.value }} }}\nfunc main() -> Int {{ let parser = factory()\napply(parser, 2) }}"
            ),
            Some("assertion failed: callback failed"),
            false,
            "77\n42",
        ),
    ];
    let temporary = TemporaryDirectory::create().unwrap();
    for (name, source, error, cancelled, stdout) in cases {
        let compilation = crate::compile(&source).unwrap();
        for optimize in [false, true] {
            POLLS.store(0, Ordering::Relaxed);
            let program = crate::vm::compile_with_options(
                &compilation,
                crate::vm::CompileOptions { optimize },
            )
            .unwrap()
            .into_verified()
            .unwrap();
            let mut machine = crate::vm::Machine::new(&program);
            if cancelled {
                machine = machine.with_cancellation_probe(cancel);
            }
            let result = machine.run_main();
            if error.is_some() {
                assert!(result.is_err(), "VM {name}");
            } else {
                assert_eq!(result.unwrap(), crate::vm::Value::Integer(42));
            }
        }
        let options = CompileOptions { optimize: true };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        if name == "success" || name == "overflow" || name == "cancel" {
            assert!(
                prepared
                    .functions
                    .iter()
                    .any(super::super::callable_specialization::inlineable),
                "no scalar callable qualifies in {name}"
            );
        }
        let mut counts = Vec::new();
        for enabled in [false, true] {
            let physical = if enabled {
                prepared.physical_ir().unwrap()
            } else {
                super::super::physical::without_callable_specialization(&prepared, options).unwrap()
            };
            if name == "success" {
                let apply = prepared
                    .functions
                    .iter()
                    .find(|f| f.ir.name == "apply")
                    .unwrap();
                let symbol = format!(
                    "foster_body_{}",
                    apply.instance.ir_function.into_raw().into_u32()
                );
                let body = physical
                    .functions()
                    .iter()
                    .find(|f| {
                        physical
                            .module
                            .declarations()
                            .get_function_decl(f.id())
                            .name
                            .as_deref()
                            == Some(symbol.as_str())
                    })
                    .unwrap();
                let text = body.ir().display().to_string();
                assert!(
                    text.contains("call_indirect"),
                    "generic fallback was removed"
                );
                assert_eq!(
                    text.contains("ssub_overflow"),
                    enabled,
                    "scalar callback was not inlined into apply"
                );
            }
            let artifact = physical.emit_object().unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("fn scheduling_point(&self) {", "fn scheduling_point(&self) { SERVICES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("fn main() {", "static SERVICES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nstatic PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {");
            let expectation = if let Some(error) = error {
                format!("assert_eq!(result.unwrap_err(), {error:?}); let value = 42;")
            } else {
                "let value = result.unwrap();".to_owned()
            };
            let source = source.replace("let value = unsafe { foster_native_entry() };", &format!("let result = embedded_execution(|| {cancelled} && PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 30, || unsafe {{ foster_native_entry() }}); {expectation} assert!(ARENA_LIVE.lock().unwrap().is_empty()); eprintln!(\"SERVICES={{}}\", SERVICES.load(std::sync::atomic::Ordering::Relaxed));"));
            let executable = temporary.path.join(format!(
                "known-callables-{name}-{enabled}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "{name}, enabled={enabled}, status={}: {stderr}",
                output.status
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .replace('\r', "")
                    .trim(),
                stdout,
                "{name}, enabled={enabled}"
            );
            counts.push(
                stderr
                    .lines()
                    .find_map(|line| line.strip_prefix("SERVICES="))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap(),
            );
        }
        assert_eq!(counts[0], counts[1], "poll frequency changed for {name}");
    }
}
