use super::super::program::prepare_with_options;
use super::super::record_promotion::without;
use super::*;

fn artifact(p: &NativeProgram<'_>, enabled: bool) -> ObjectArtifact {
    let physical = if enabled {
        p.physical_ir().unwrap()
    } else {
        without(|| p.physical_ir().unwrap())
    };
    physical.emit_object().unwrap()
}

#[test]
fn record_promotion_preserves_scalar_kinds_aliases_callbacks_and_allocations() {
    let c = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_record_promotion.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
    let options = CompileOptions { optimize: true };
    let p = prepare_with_options(&c, options).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for enabled in [false, true] {
        let a = artifact(&p, enabled);
        let rust = super::tests::track_allocations(entry_source(
            a.result,
            a.accepts_arguments,
            &a.runtime_strings,
            a.releases_result,
        ))
        .replace(
            "foster_runtime_check_execution();",
            "foster_runtime_check_execution(); check_reclamation();",
        );
        let executable = temporary.path.join(format!(
            "record-promotion-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(a, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    }
}

#[test]
fn record_promotion_preserves_each_loop_poll_and_published_destructor_values() {
    let source=include_str!("../../../../tests/fixtures/programs/native_unique_inlining_cleanup.fos")
        .replace("value: 41","value: 40")
        .replace("let next = update(move item)","let index = 0\n    while index < 2 { item = update(move item)\n        index = index + 1 }\n    let next = move item");
    let c = crate::compile(&source).unwrap();
    let options = CompileOptions { optimize: true };
    let p = prepare_with_options(&c, options).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    let mut expected = None;
    for enabled in [false, true] {
        let a = artifact(&p, enabled);
        let rust = super::tests::track_allocations(entry_source(
            a.result,
            a.accepts_arguments,
            &a.runtime_strings,
            a.releases_result,
        ))
        .replace(
            "foster_runtime_check_execution();",
            "foster_runtime_check_execution(); check_reclamation();",
        );
        let rust=rust.replace("let value = unsafe { foster_native_entry() };",r#"
static POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static CANCEL_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
assert_eq!(embedded_execution(|| { POLLS.fetch_add(1,std::sync::atomic::Ordering::SeqCst); false },|| unsafe { foster_native_entry() }),Ok(42));
check_reclamation();
let count=POLLS.load(std::sync::atomic::Ordering::SeqCst);
assert!(count>=6);
println!("polls={count}");
for cancel in 0..count {
    POLLS.store(0,std::sync::atomic::Ordering::SeqCst);
    CANCEL_AT.store(cancel,std::sync::atomic::Ordering::SeqCst);
    println!("cancel={cancel}");
    assert_eq!(embedded_execution(|| POLLS.fetch_add(1,std::sync::atomic::Ordering::SeqCst)==CANCEL_AT.load(std::sync::atomic::Ordering::SeqCst),|| unsafe { foster_native_entry() }),Err("execution cancelled".into()));
    assert_eq!(POLLS.load(std::sync::atomic::Ordering::SeqCst),cancel+1);
    check_reclamation();
}
let value = unsafe { foster_native_entry() };
"#);
        let executable = temporary.path.join(format!(
            "record-promotion-polls-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(a, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n");
        assert!(
            text.contains("callee\n40\n")
                && text.contains("callee\n41\n")
                && text.contains("callee\n42\n")
        );
        if let Some(previous) = expected.replace(text.clone()) {
            assert_eq!(previous, text);
        }
    }
}

#[test]
fn record_promotion_keeps_first_overflow_and_live_owner_cleanup() {
    let source =
        include_str!("../../../../tests/fixtures/programs/native_unique_inlining_cleanup.fos")
            .replace("value: 41", "value: 9223372036854775807");
    let c = crate::compile(&source).unwrap();
    let options = CompileOptions { optimize: true };
    let p = prepare_with_options(&c, options).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    let mut expected = None;
    for enabled in [false, true] {
        let a = artifact(&p, enabled);
        let rust = super::tests::track_allocations(entry_source(
            a.result,
            a.accepts_arguments,
            &a.runtime_strings,
            a.releases_result,
        ));
        let executable = temporary.path.join(format!(
            "record-promotion-overflow-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(a, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("overflow"));
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .replace("\r\n", "\n"),
            "callee\n9223372036854775807\nworker\n0\nouter\n0"
        );
        if let Some(previous) = expected.replace(output.stderr.clone()) {
            assert_eq!(previous, output.stderr);
        }
    }
}

#[test]
fn record_promotion_reloads_after_outlined_unique_updates() {
    let mut source = String::from(
        "type Item { value: Int, text: String }\nfunc update(item: Item) -> Item { item.value = item.value + 1\nmove item }\nfunc main() -> Int { let item = Item { value: 22, text: \"owned\" }\n",
    );
    for value in 23..=42 {
        source.push_str(&format!(
            "item = update(move item)\nassert(item.value == {value})\n"
        ));
    }
    source.push_str("item.value }");
    let c = crate::compile(&source).unwrap();
    let options = CompileOptions { optimize: true };
    let p = prepare_with_options(&c, options).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for enabled in [false, true] {
        let a = artifact(&p, enabled);
        let rust = super::tests::track_allocations(entry_source(
            a.result,
            a.accepts_arguments,
            &a.runtime_strings,
            a.releases_result,
        ))
        .replace(
            "foster_runtime_check_execution();",
            "foster_runtime_check_execution(); check_reclamation();",
        );
        let executable = temporary.path.join(format!(
            "record-promotion-outlined-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(a, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    }
}
