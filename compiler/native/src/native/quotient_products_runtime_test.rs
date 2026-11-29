use super::super::program::prepare_with_options;
use super::super::quotient_products::without;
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
fn quotient_products_preserve_extrema_aliases_and_callbacks() {
    let c = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_quotient_products.fos"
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
    let enabled = p.physical_ir().unwrap().emit_ir();
    let disabled = without(|| p.physical_ir().unwrap()).emit_ir();
    assert!(enabled.matches("smul_overflow").count() < disabled.matches("smul_overflow").count());
    assert!(enabled.matches("ssub_overflow").count() < disabled.matches("ssub_overflow").count());
    let temporary = TemporaryDirectory::create().unwrap();
    for enabled in [false, true] {
        let a = artifact(&p, enabled);
        let source = super::tests::track_allocations(entry_source(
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
            "quotient-extrema-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(a, &executable, options, &source, None).unwrap();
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
fn quotient_products_preserve_cancellation_and_cleanup_at_every_poll() {
    let source =
        include_str!("../../../../tests/fixtures/programs/native_unique_inlining_cleanup.fos")
            .replace("value + 1", "value - value / 43 * 43 + 1");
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
        let rust = rust.replace("let value = unsafe { foster_native_entry() };", r#"
static POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static CANCEL_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
assert_eq!(embedded_execution(|| { POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); false }, || unsafe { foster_native_entry() }), Ok(42));
check_reclamation();
let count = POLLS.load(std::sync::atomic::Ordering::SeqCst);
println!("polls={count}");
for cancel in 0..count {
    POLLS.store(0, std::sync::atomic::Ordering::SeqCst);
    CANCEL_AT.store(cancel, std::sync::atomic::Ordering::SeqCst);
    println!("cancel={cancel}");
    assert_eq!(embedded_execution(|| POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == CANCEL_AT.load(std::sync::atomic::Ordering::SeqCst), || unsafe { foster_native_entry() }), Err("execution cancelled".into()));
    assert_eq!(POLLS.load(std::sync::atomic::Ordering::SeqCst), cancel + 1);
    check_reclamation();
}
let value = unsafe { foster_native_entry() };
"#);
        let executable = temporary.path.join(format!(
            "quotient-cancel-{enabled}{}",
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
        assert!(text.ends_with("callee\n42\nworker\n0\nouter\n0\n42\n"));
        if let Some(previous) = expected.replace(text.clone()) {
            assert_eq!(previous, text);
        }
    }
}

#[test]
fn quotient_products_keep_division_and_unrelated_overflow_failures() {
    let temporary = TemporaryDirectory::create().unwrap();
    for (name, expression, message) in [
        ("zero", "value - value / 0 * 0", "division"),
        ("min", "value - value / -1 * -1", "division"),
        ("product", "value - value / 1 * 2", "overflow"),
        ("subtract", "value - (value / 1 * 1 - 1)", "overflow"),
    ] {
        let initial = if name == "product" {
            "9223372036854775807"
        } else {
            "-9223372036854775808"
        };
        let source = format!(
            "type Item {{ value: Int, name: String }}\nimpl Item {{ func deinit() -> () {{ println(self.name) }} }}\nfunc update(item: Item) -> Item {{ let value = item.value\nitem.value = {expression}\nmove item }}\nfunc main() -> Int {{ let outer = Item {{ value: 0, name: \"outer\" }}\nlet item = Item {{ value: {initial}, name: \"callee\" }}\nlet next = update(move item)\nnext.value + outer.value }}"
        );
        let c = crate::compile(&source).unwrap();
        assert!(crate::vm::run(&c).is_err());
        let options = CompileOptions { optimize: true };
        let p = prepare_with_options(&c, options).unwrap();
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
                "quotient-{name}-{enabled}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(a, &executable, options, &rust, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert_eq!(output.status.code(), Some(2), "{name}");
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .trim()
                    .replace("\r\n", "\n"),
                "callee\nouter"
            );
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(message),
                "{name}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            if let Some(previous) = expected.replace(output.stderr.clone()) {
                assert_eq!(previous, output.stderr);
            }
        }
    }
}
