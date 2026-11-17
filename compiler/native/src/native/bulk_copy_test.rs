use super::*;

fn native_run(
    compilation: &Compilation,
    enabled: bool,
    source: impl FnOnce(String) -> String,
) -> std::process::Output {
    let options = CompileOptions { optimize: true };
    let prepared = prepare_with_options(compilation, options).unwrap();
    let physical = if enabled {
        prepared.physical_ir().unwrap()
    } else {
        super::super::physical::without_bulk_copies(&prepared, options).unwrap()
    };
    let artifact = physical.emit_object().unwrap();
    let text = super::scope_arenas_test::track_arena_allocations(entry_source(
        artifact.result,
        artifact.accepts_arguments,
        &artifact.runtime_strings,
        artifact.releases_result,
    ));
    let temp = TemporaryDirectory::create().unwrap();
    let exe = temp
        .path
        .join(format!("bulk-copy{}", std::env::consts::EXE_SUFFIX));
    link_source(artifact, &exe, options, &source(text), None).unwrap();
    Command::new(exe).output().unwrap()
}

#[test]
fn bulk_list_copy_preserves_scalars_custom_copy_and_independence() {
    let fixture = include_str!("../../../../tests/fixtures/programs/native_bulk_list_copy.fos");
    let c = crate::compile(fixture).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
    let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
    let selected = p
        .functions
        .iter()
        .filter(|f| super::super::bulk_copy::eligible(f, p.environment()).is_some())
        .count();
    assert!(
        selected >= 5,
        "scalar copies were not selected: {selected}\n{}",
        p.emit_ir()
    );
    for enabled in [false, true] {
        let out = native_run(&c, enabled, |s| {
            s.replace("let value = unsafe { foster_native_entry() };","let value = unsafe { foster_native_entry() }; assert!(ARENA_LIVE.lock().unwrap().is_empty());")
        });
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout)
                .replace('\r', "")
                .trim(),
            "2\n3\n12\n13\n1\n2\n3\n42"
        );
    }
}

#[test]
fn bulk_list_copy_preserves_bounds_and_partial_custom_failure_cleanup() {
    let fixture = include_str!("../../../../tests/fixtures/programs/native_bulk_list_copy.fos");
    let custom = fixture.replace(
        "println(self.id)\n        Item",
        "println(self.id)\n        assert(self.id != 3, \"copy stopped\")\n        Item",
    );
    assert_ne!(custom, fixture);
    let mut cases = vec![(
        custom,
        "assertion failed: copy stopped",
        "2\n3\n12\n1\n2\n3\n42",
    )];
    for (start, end) in [
        (-1, 0),
        (3, 2),
        (0, 4),
        (i64::MIN, i64::MAX),
        (i64::MAX, i64::MAX),
    ] {
        cases.push((format!("import core.list.List\nfunc main() -> Int {{ let values = [1, 2, 3]\nvalues.copy_slice({start}, {end})\n42 }}"),"assertion failed: List.copy_slice requires 0 <= start <= end <= length","42"));
    }
    for (source, error, expected) in cases {
        let c = crate::compile(&source).unwrap();
        let bytecode =
            crate::vm::compile_with_options(&c, crate::vm::CompileOptions { optimize: true })
                .unwrap()
                .into_verified()
                .unwrap();
        assert_eq!(
            crate::vm::Machine::new(&bytecode)
                .run_main()
                .unwrap_err()
                .message,
            error
        );
        for enabled in [false, true] {
            let out = native_run(&c, enabled, |s| {
                s.replace("let value = unsafe { foster_native_entry() };",&format!("let result=embedded_execution(||false,||unsafe{{foster_native_entry()}}); assert_eq!(result.unwrap_err(),{error:?}); assert!(ARENA_LIVE.lock().unwrap().is_empty()); let value=42;"))
            });
            assert!(
                out.status.success(),
                "{enabled}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&out.stdout)
                    .replace('\r', "")
                    .trim(),
                expected
            );
        }
    }
}

#[test]
fn bulk_list_copy_allocates_once_and_cancels_between_chunks() {
    let source = "import core.list.List\nfunc main() -> Int { let values = []\nlet index = 0\nwhile index < 20000 { values.push(index)\nindex = index + 1 }\nlet copied = values.copy_slice(1, 19999)\nassert(copied.length() == 19998 && copied[0] == 1 && copied[19997] == 19998)\n42 }";
    let c = crate::compile(source).unwrap();
    for cancel in [false, true] {
        let out = native_run(&c, true, |s| {
            let s=s.replace("let pointer = unsafe { alloc_zeroed(layout) };","let pointer = unsafe { alloc_zeroed(layout) }; if size == 159984 { TARGET.store(pointer as usize,std::sync::atomic::Ordering::SeqCst); ALLOCS.fetch_add(1,std::sync::atomic::Ordering::SeqCst); }")
                .replace("unsafe { std::ptr::copy_nonoverlapping(source as *const u8, destination as *mut u8, length) };","let base=TARGET.load(std::sync::atomic::Ordering::SeqCst); if base!=0 && destination>=base && destination<base+159984 { COPIES.fetch_add(1,std::sync::atomic::Ordering::SeqCst); } unsafe { std::ptr::copy_nonoverlapping(source as *const u8, destination as *mut u8, length) };")
                .replace("fn main() {","static TARGET:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);\nstatic ALLOCS:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);\nstatic COPIES:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);\nfn main() { may::config().set_workers(1);");
            // Embedding probes are thread-local. Actor execution instead uses
            // its coroutine-owned control, which survives scheduler migration.
            let s = if cancel {
                s.replace("COPIES.fetch_add(1,std::sync::atomic::Ordering::SeqCst);", "COPIES.fetch_add(1,std::sync::atomic::Ordering::SeqCst); if may::coroutine::is_coroutine() { with_cancellation(|control| control.as_ref().unwrap().terminate(remote_lifecycle::RemoteError::Shutdown)); }")
            } else {
                s
            };
            let invoke = if cancel {
                "let actor=may::coroutine::is_coroutine(); let result=if actor { embedded_execution(||false,||unsafe{foster_native_entry()}) } else { embedded_execution(||COPIES.load(std::sync::atomic::Ordering::SeqCst)>0,||unsafe{foster_native_entry()}) }; assert_eq!(result.unwrap_err(),if actor { \"remote owner shut down before the request completed\" } else { \"execution cancelled\" }); assert_eq!(COPIES.load(std::sync::atomic::Ordering::SeqCst),1); let value=42;"
            } else {
                "let value=embedded_execution(||false,||unsafe{foster_native_entry()}).unwrap(); assert_eq!(COPIES.load(std::sync::atomic::Ordering::SeqCst),3);"
            };
            let run="let run=|| { if may::coroutine::is_coroutine() { set_cancellation(Some(Arc::new(remote_lifecycle::Control::default()))); } TARGET.store(0,std::sync::atomic::Ordering::SeqCst); ALLOCS.store(0,std::sync::atomic::Ordering::SeqCst); COPIES.store(0,std::sync::atomic::Ordering::SeqCst); ".to_owned()+invoke+" assert_eq!(value,42); assert_eq!(ALLOCS.load(std::sync::atomic::Ordering::SeqCst),1); assert!(ARENA_LIVE.lock().unwrap().is_empty()); set_cancellation(None); }; run(); may::go!(run).join().unwrap(); let value=42;";
            s.replace("let value = unsafe { foster_native_entry() };", &run)
        });
        assert!(
            out.status.success(),
            "cancel={cancel}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
    }
}
