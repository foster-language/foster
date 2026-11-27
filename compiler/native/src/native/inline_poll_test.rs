use super::*;

#[test]
fn actor_budget_dispatch_observes_worker_probes_and_restored_scopes() {
    let compilation = crate::compile("func step(value: &Int) -> Int { value + 1 }\nfunc main() -> Int { let index = 0\nwhile index < 1000 { index = step(index) }\nindex }").unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let artifact = prepare_with_options(&compilation, options)
            .unwrap()
            .compile_object(options)
            .unwrap();
        let source = entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result)
            .replace("fn actor_budget_point(&self) {", "fn actor_budget_point(&self) { BUDGET.fetch_add(1, std::sync::atomic::Ordering::SeqCst); assert_eq!(std::ptr::from_ref(self) as usize, FOSTER_CONTEXT.with(|c| std::ptr::from_ref(c) as usize));")
            .replace("fn scheduling_point(&self) {", "fn scheduling_point(&self) { GENERAL.fetch_add(1, std::sync::atomic::Ordering::SeqCst);")
            .replace("fn main() {", r#"
static BUDGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static GENERAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn main() {
may::config().set_workers(1);
may::go!(|| {
    assert_eq!(unsafe { foster_native_entry() }, 1000);
    assert!(BUDGET.load(std::sync::atomic::Ordering::SeqCst) >= 1000);
    assert_eq!(GENERAL.load(std::sync::atomic::Ordering::SeqCst), 0);
    BUDGET.store(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(embedded_execution(|| false, || unsafe { foster_native_entry() }), Ok(1000));
    assert_eq!(BUDGET.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(GENERAL.load(std::sync::atomic::Ordering::SeqCst) >= 1000);
    assert_eq!(embedded_execution(|| true, || unsafe { foster_native_entry() }), Err("execution cancelled".into()));
    GENERAL.store(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(unsafe { foster_native_entry() }, 1000);
    assert!(BUDGET.load(std::sync::atomic::Ordering::SeqCst) >= 1000);
    assert_eq!(GENERAL.load(std::sync::atomic::Ordering::SeqCst), 0);
    // Model resuming on a worker whose probe differs from the prefix snapshot.
    BUDGET.store(0, std::sync::atomic::Ordering::SeqCst);
    EMBEDDING_CANCELLATION.with(|s| s.set(Some(|| true)));
    assert_eq!(unsafe { foster_native_entry() }, 0);
    EMBEDDING_CANCELLATION.with(|s| s.set(None));
    assert_eq!(BUDGET.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(GENERAL.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(with_failure(|s| s.borrow_mut().take()).as_deref(), Some("execution cancelled"));
}).join().unwrap();
"#);
        let executable = temporary.path.join(format!(
            "actor-budget-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &source, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "optimize={optimize}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "1000");
    }
}

#[test]
fn failures_before_and_during_scheduling_stop_the_entry_body_immediately() {
    let compilation = crate::compile("func main() -> Int { 42 }").unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let artifact = prepare_with_options(&compilation, options)
            .unwrap()
            .compile_object(options)
            .unwrap();
        let source = entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result)
            .replace("extern \"C\" fn foster_rt_v5_schedule_v1(state: usize) -> u8 {", "extern \"C\" fn foster_rt_v5_schedule_v1(state: usize) -> u8 { SERVICES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
            .replace("fn main() {", "static SERVICES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
            .replace("let value = unsafe { foster_native_entry() };", r#"
assert_eq!(embedded_execution(|| false, || unsafe { foster_native_entry() }), Ok(42));
SERVICES.store(0, std::sync::atomic::Ordering::Relaxed);
assert_eq!(embedded_execution(|| true, || {
    let result = unsafe { foster_native_entry() };
    assert_eq!(result, 0, "entry body ran after cancellation");
    result
}), Err("execution cancelled".into()));
assert_eq!(SERVICES.load(std::sync::atomic::Ordering::Relaxed), 1);
SERVICES.store(0, std::sync::atomic::Ordering::Relaxed);
// Only the failure byte is set: the combined entry check must still notice it.
foster_execution_failure("failure only".into());
assert_eq!(unsafe { foster_native_entry() }, 0);
assert_eq!(SERVICES.load(std::sync::atomic::Ordering::Relaxed), 0);
assert_eq!(with_failure(|s| s.borrow_mut().take()).as_deref(), Some("failure only"));
EMBEDDING_CANCELLATION.with(|s| s.set(Some(|| panic!("probe ran despite pending failure"))));
FOSTER_CONTEXT.with(FosterContext::refresh_probe);
foster_execution_failure("existing failure".into());
assert_eq!(unsafe { foster_native_entry() }, 0);
assert_eq!(SERVICES.load(std::sync::atomic::Ordering::Relaxed), 0);
assert_eq!(with_failure(|s| s.borrow_mut().take()).as_deref(), Some("existing failure"));
EMBEDDING_CANCELLATION.with(|s| s.set(None));
FOSTER_CONTEXT.with(FosterContext::refresh_probe);
let value = unsafe { foster_native_entry() };
assert_eq!(value, 42);
"#);
        let executable = temporary.path.join(format!(
            "failure-before-scheduling-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &source, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "optimized={optimize}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    }
}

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
            .replace("extern \"C\" fn foster_rt_v5_schedule_v1(state: usize) -> u8 {", "extern \"C\" fn foster_rt_v5_schedule_v1(state: usize) -> u8 { SLOW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
            .replace("extern \"C\" fn foster_rt_v5_failure_pending_in(state: usize) -> u8 {", "extern \"C\" fn foster_rt_v5_failure_pending_in(state: usize) -> u8 { READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
            .replace("fn main() {", "static SLOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
            .replace("fn main() {", "static READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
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
assert_eq!(READS.load(std::sync::atomic::Ordering::Relaxed), 0);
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

#[test]
fn descending_search_observes_cancellation_mid_scan() {
    let list = (0..256)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let c = crate::compile(&format!(
        r#"
import core.list.List
func search(v: &List<Int>, row: Int, i: Int, limit: Int) -> Int {{
    let cursor = i
    while v[row+cursor] > limit {{ cursor = cursor-1 }}
    cursor
}}
func main() -> Int {{ let v = [{list}]
    search(v,0,255,2)
}}"#
    ))
    .unwrap();
    let options = CompileOptions { optimize: true };
    let obj = prepare_with_options(&c, options)
        .unwrap()
        .compile_object(options)
        .unwrap();
    let source = entry_source(
        obj.result,
        obj.accepts_arguments,
        &obj.runtime_strings,
        obj.releases_result,
    )
    .replace(
        "fn main() {",
        r#"
static CHECKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn main() {
    let result=embedded_execution(
        || CHECKS.fetch_add(1,std::sync::atomic::Ordering::SeqCst) >= 32,
        || unsafe { foster_native_entry() });
    assert_eq!(result, Err("execution cancelled".into()));
    assert_eq!(unsafe { foster_native_entry() }, 2);
"#,
    );
    let tmp = TemporaryDirectory::create().unwrap();
    let exe = tmp
        .path
        .join(format!("row-cancel{}", std::env::consts::EXE_SUFFIX));
    link_source(obj, &exe, options, &source, None).unwrap();
    let output = Command::new(exe).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
