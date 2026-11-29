use super::*;

#[test]
fn borrowed_callees_preserve_aliases_callbacks_and_allocations() {
    let c = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_borrowed_callees.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
    super::tests::check_compilation_allocations(&c, "42", "borrowed-callees");
}

#[test]
fn borrowed_callees_preserve_every_poll_and_cancellation_cleanup_order() {
    let c = crate::compile(
        r#"
type Item { value: Int, name: String }
impl Item { func deinit() -> () { println(self.name) } }
func increment(value: Int) -> Int { value + 1 }
func observe(item: &Item, flag: Bool) -> Int {
    branch { flag -> increment(item.value) else -> item.value }
}

func worker(item: Item) -> Int {
    let value = observe(item, true)
    value + item.value - 41
}
func main() -> Int {
    let outer = Item { value: 0, name: "outer" }
    let result = worker(Item { value: 41, name: "inner" })
    result + outer.value
}
"#,
    )
    .unwrap();
    super::tests::check_compilation_allocations(&c, "inner\nouter\n42", "borrowed-cleanup");
    let temporary = TemporaryDirectory::create().unwrap();
    let mut expected = std::collections::HashMap::new();
    for (optimize, enabled) in [(false, false), (true, false), (true, true)] {
        let options = CompileOptions { optimize };
        let p = prepare_with_options(&c, options).unwrap();
        if enabled {
            let physical = p.physical_ir().unwrap();
            assert!(physical.functions.iter().any(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id)
                    .name
                    .as_deref()
                    .is_some_and(|n| n.starts_with("foster_borrow_"))
            }));
        }
        let artifact = if enabled {
            p.compile_object(options).unwrap()
        } else {
            super::super::physical::without_uniqueness(&p, options)
                .unwrap()
                .emit_object()
                .unwrap()
        };
        let rust = super::tests::track_allocations(entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        ))
        .replace(
            "foster_runtime_check_execution();",
            "foster_runtime_check_execution(); check_reclamation();",
        );
        let needle = "let value = unsafe { foster_native_entry() };";
        assert_eq!(rust.matches(needle).count(), 1);
        let rust = rust.replace(needle, r#"
static CANCEL_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static BORROW_POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
assert_eq!(embedded_execution(|| { BORROW_POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); false }, || unsafe { foster_native_entry() }), Ok(42));
check_reclamation();
let count = BORROW_POLLS.load(std::sync::atomic::Ordering::SeqCst);
println!("polls={count}");
for cancel_at in 0..count {
    BORROW_POLLS.store(0, std::sync::atomic::Ordering::SeqCst);
    println!("cancel={cancel_at}");
    CANCEL_AT.store(cancel_at, std::sync::atomic::Ordering::SeqCst);
    let result = embedded_execution(|| BORROW_POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == CANCEL_AT.load(std::sync::atomic::Ordering::SeqCst), || unsafe { foster_native_entry() });
    assert_eq!(result, Err("execution cancelled".into()));
    assert_eq!(BORROW_POLLS.load(std::sync::atomic::Ordering::SeqCst), cancel_at + 1);
    check_reclamation();
}
let value = unsafe { foster_native_entry() };
"#);
        let executable = temporary.path.join(format!(
            "borrowed-polls-{optimize}-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "optimize={optimize}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n");
        assert!(text.contains("inner\nouter\n42"));
        if let Some(previous) = expected.insert(optimize, text.clone()) {
            assert_eq!(
                text, previous,
                "the ownership pass must preserve every poll and cleanup"
            );
        }
    }
}

#[test]
fn borrowed_callees_unwind_failing_scalar_calls_without_double_release() {
    let c = crate::compile(
        r#"
type Item { value: Int, name: String }
impl Item { func deinit() -> () { println(self.name) } }
func increment(value: Int) -> Int { value + 1 }
func observe(item: &Item) -> Int { increment(item.value) }
func worker(item: Item) -> Int {
    let value = observe(item)
    value + item.value
}
func main() -> Int {
    let outer = Item { value: 0, name: "outer" }
    let result = worker(Item { value: 9223372036854775807, name: "inner" })
    result + outer.value
}
"#,
    )
    .unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let p = prepare_with_options(&c, options).unwrap();
        let artifact = p.compile_object(options).unwrap();
        let rust = super::tests::track_allocations(entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        ));
        let executable = temporary.path.join(format!(
            "borrowed-overflow-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .replace("\r\n", "\n"),
            "inner\nouter"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("overflow"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
