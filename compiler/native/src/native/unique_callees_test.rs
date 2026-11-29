use super::*;

#[test]
fn unique_callees_preserve_aliases_callbacks_and_allocations() {
    let c = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_unique_callees.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
    let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
    let summaries = super::super::uniqueness::summaries(&p.functions, &p.layouts);
    let selected = super::super::unique_callees::select(&p.functions, &p.layouts, &summaries);
    for (name, expected) in [
        ("bump", true),
        ("aliased", false),
        ("captured", false),
        ("invoke", true),
        ("looped", true),
    ] {
        let f = p.functions.iter().find(|f| f.ir.name == name).unwrap();
        assert_eq!(
            selected.contains(&(f.instance.ir_function, 0)),
            expected,
            "{name}"
        );
    }
    super::tests::check_compilation_allocations(&c, "42", "unique-callees-aliases");
    // Also exercise production's optimized SSA with allocation instrumentation.
    let options = CompileOptions { optimize: true };
    let artifact = p.compile_object(options).unwrap();
    let source = super::tests::track_allocations(entry_source(
        artifact.result,
        artifact.accepts_arguments,
        &artifact.runtime_strings,
        artifact.releases_result,
    ))
    .replace(
        "foster_runtime_check_execution();",
        "foster_runtime_check_execution(); check_reclamation();",
    );
    let temporary = TemporaryDirectory::create().unwrap();
    let executable = temporary
        .path
        .join(format!("unique-optimized{}", std::env::consts::EXE_SUFFIX));
    link_source(artifact, &executable, options, &source, None).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

#[test]
fn unique_callees_preserve_cancellation_poll_counts_and_cleanup() {
    let source = r#"
type Item { value: Int, name: String }
impl Item { func deinit() -> () { println(self.name) } }
func forward(item: Item) -> Item { item.value = item.value + 1
 move item }
func main() -> Int {
    let outer = Item { value: 0, name: "outer" }
    let item = Item { value: 41, name: "inner" }
    let next = forward(move item)
    next.value + outer.value
}
"#;
    let c = crate::compile(source).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    super::tests::check_compilation_allocations(&c, "inner\nouter\n42", "unique-callee");
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let p = prepare_with_options(&c, options).unwrap();
        if optimize {
            let f = p.functions.iter().find(|f| f.ir.name == "forward").unwrap();
            assert!(
                super::super::unique_callees::select(
                    &p.functions,
                    &p.layouts,
                    &super::super::uniqueness::summaries(&p.functions, &p.layouts)
                )
                .contains(&(f.instance.ir_function, 0))
            );
        }
        let artifact = p.compile_object(options).unwrap();
        let rust = entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        );
        let needle = "let value = unsafe { foster_native_entry() };";
        assert_eq!(rust.matches(needle).count(), 1);
        let rust = rust.replace(needle, r#"
static FORWARD_PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
assert_eq!(embedded_execution(|| { FORWARD_PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst); false }, || unsafe { foster_native_entry() }), Ok(42));
assert_eq!(FORWARD_PROBES.load(std::sync::atomic::Ordering::SeqCst), 2, "main and forward each poll once; cleanup must not poll");
FORWARD_PROBES.store(0, std::sync::atomic::Ordering::SeqCst);
assert_eq!(embedded_execution(|| FORWARD_PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1, || unsafe { foster_native_entry() }), Err("execution cancelled".into()));
assert_eq!(FORWARD_PROBES.load(std::sync::atomic::Ordering::SeqCst), 2);
let value = unsafe { foster_native_entry() };
"#);
        let executable = temporary.path.join(format!(
            "unique-polls-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "optimize={optimize}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .replace("\r\n", "\n"),
            "inner\nouter\ninner\nouter\ninner\nouter\n42"
        );
    }
}

#[test]
fn unique_inlining_preserves_aliases_callbacks_managed_fields_and_allocations() {
    let c = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_unique_inlining.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
    super::tests::check_compilation_allocations(&c, "42", "unique-inlining-aliases");
}

fn unique_inlining_artifact(p: &NativeProgram<'_>, enabled: bool) -> ObjectArtifact {
    let options = CompileOptions { optimize: true };
    let physical = if enabled {
        p.physical_ir().unwrap()
    } else {
        super::super::physical::without_callable_specialization(p, options).unwrap()
    };
    let update = p.functions.iter().find(|f| f.ir.name == "update").unwrap();
    let id = update.instance.ir_function.into_raw().into_u32();
    let names = [
        format!("foster_unique_{id}_0"),
        format!("foster_unique_region_{id}_0"),
    ];
    let targets = physical
        .functions
        .iter()
        .filter(|f| {
            physical
                .module
                .declarations()
                .get_function_decl(f.id)
                .name
                .as_ref()
                .is_some_and(|n| names.contains(n))
        })
        .map(|f| f.id)
        .collect::<std::collections::HashSet<_>>();
    assert!(
        !targets.is_empty(),
        "the callee must have a demanded unique variant"
    );
    let called = physical.functions.iter().any(|f| {
        f.body
            .layout
            .blocks()
            .flat_map(|b| f.body.layout.block_insts(b))
            .any(|i| {
                super::super::function_summaries::target(&f.body, i)
                    .is_some_and(|id| targets.contains(&id))
            })
    });
    assert_eq!(called, !enabled, "exercise the inline and outlined paths");
    physical.emit_object().unwrap()
}

#[test]
fn unique_inlining_preserves_every_poll_and_callee_before_caller_cleanup() {
    unique_inlining_check_polls(include_str!(
        "../../../../tests/fixtures/programs/native_unique_inlining_cleanup.fos"
    ));
}

#[test]
fn unique_inlining_preserves_cleanup_when_the_caller_returns_an_owned_record() {
    let source =
        include_str!("../../../../tests/fixtures/programs/native_unique_inlining_cleanup.fos")
            .replace("func worker() -> Int", "func worker() -> Item")
            .replace("next.value + guard.value", "move next")
            .replace("result + outer.value", "result.value + outer.value");
    assert!(source.contains("func worker() -> Item"));
    unique_inlining_check_polls(&source);
}

fn unique_inlining_check_polls(source: &str) {
    let c = crate::compile(source).unwrap();
    let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    let mut expected = None;
    for enabled in [false, true] {
        let artifact = unique_inlining_artifact(&p, enabled);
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
static UNIQUE_POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
assert_eq!(embedded_execution(|| { UNIQUE_POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); false }, || unsafe { foster_native_entry() }), Ok(42));
check_reclamation();
let count = UNIQUE_POLLS.load(std::sync::atomic::Ordering::SeqCst);
println!("polls={count}");
for cancel_at in 0..count {
    UNIQUE_POLLS.store(0, std::sync::atomic::Ordering::SeqCst);
    println!("cancel={cancel_at}");
    CANCEL_AT.store(cancel_at, std::sync::atomic::Ordering::SeqCst);
    let result = embedded_execution(|| UNIQUE_POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == CANCEL_AT.load(std::sync::atomic::Ordering::SeqCst), || unsafe { foster_native_entry() });
    assert_eq!(result, Err("execution cancelled".into()));
    assert_eq!(UNIQUE_POLLS.load(std::sync::atomic::Ordering::SeqCst), cancel_at + 1);
    check_reclamation();
}
let value = unsafe { foster_native_entry() };
"#);
        let executable = temporary.path.join(format!(
            "unique-inline-polls-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(
            artifact,
            &executable,
            CompileOptions { optimize: true },
            &rust,
            None,
        )
        .unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n");
        assert!(text.contains("outer\n0\n42"));
        if let Some(previous) = expected.replace(text.clone()) {
            assert_eq!(
                text, previous,
                "inlining must preserve each poll, mutation and ordered cleanup"
            );
        }
    }
}

#[test]
fn unique_inlining_unwinds_failing_scalar_helpers_without_leaks_or_double_release() {
    let source =
        include_str!("../../../../tests/fixtures/programs/native_unique_inlining_cleanup.fos")
            .replace("value: 41", "value: 9223372036854775807");
    let c = crate::compile(&source).unwrap();
    let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for enabled in [false, true] {
        let artifact = unique_inlining_artifact(&p, enabled);
        let rust = super::tests::track_allocations(entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        ));
        let executable = temporary.path.join(format!(
            "unique-inline-overflow-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(
            artifact,
            &executable,
            CompileOptions { optimize: true },
            &rust,
            None,
        )
        .unwrap();
        let output = Command::new(executable).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .replace("\r\n", "\n"),
            "callee\n9223372036854775807\nworker\n0\nouter\n0"
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains("overflow"));
    }
}
