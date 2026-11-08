use super::*;

#[test]
fn inline_polls_skip_inactive_helpers_and_observe_reentrant_probe_scopes() {
    let compilation = crate::compile("func step(value: &Int) -> Int { value + 1 }\nfunc main() -> Int { let index = 0\nwhile index < 1000 { index = step(index) }\nindex }").unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let artifact = prepare_with_options(&compilation, options)
            .unwrap()
            .compile_object(options)
            .unwrap();
        let source = entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result)
            .replace("extern \"C\" fn foster_rt_v5_poll_slow_v1(state: usize) -> u8 {", "extern \"C\" fn foster_rt_v5_poll_slow_v1(state: usize) -> u8 { SLOW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
            .replace("fn main() {", "static SLOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
            .replace("let value = unsafe { foster_native_entry() };", r#"
let value = unsafe { foster_native_entry() };
assert_eq!(value, 1000);
assert_eq!(SLOW.load(std::sync::atomic::Ordering::Relaxed), 0);
assert_eq!(embedded_execution(|| false, || unsafe { foster_native_entry() }), Ok(1000));
assert!(SLOW.load(std::sync::atomic::Ordering::Relaxed) > 0);
assert_eq!(embedded_execution(|| true, || unsafe { foster_native_entry() }), Err("execution cancelled".into()));
SLOW.store(0, std::sync::atomic::Ordering::Relaxed);
assert_eq!(unsafe { foster_native_entry() }, 1000);
assert_eq!(SLOW.load(std::sync::atomic::Ordering::Relaxed), 0);
"#);
        let executable = temporary.path.join(format!(
            "inline-poll-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &source, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "optimized={optimize}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "1000");
    }
}
