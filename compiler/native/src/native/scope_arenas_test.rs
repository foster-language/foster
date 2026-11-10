use super::super::scope_arenas::Plan;
use super::*;

pub(super) fn track_arena_allocations(source: String) -> String {
    source
        .replace("let pointer = unsafe { alloc_zeroed(layout) };", "let pointer = unsafe { alloc_zeroed(layout) }; assert!(ARENA_LIVE.lock().unwrap().insert(pointer as usize, (size, align)).is_none());")
        .replace("unsafe { dealloc(pointer as *mut u8, layout) };", "assert_eq!(ARENA_LIVE.lock().unwrap().remove(&pointer), Some((size, align))); unsafe { dealloc(pointer as *mut u8, layout) };")
        .replace("fn main() {", "static ARENA_LIVE: std::sync::Mutex<std::collections::BTreeMap<usize, (i64, i64)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());\nfn main() {")
}

#[test]
fn scope_arenas_preserve_native_cleanup_and_reduce_allocations() {
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_scope_arenas.fos"
    ))
    .unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    let mut counts = Vec::new();
    for arenas in [false, true] {
        let options = CompileOptions { optimize: true };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        if arenas {
            let layouts = NativeLayouts {
                metadata: &prepared.program.metadata,
                logical: &prepared.layouts,
                physical: &prepared.physical_layouts,
            };
            assert!(
                prepared.functions.iter().any(|f| !Plan::analyze(
                    f,
                    layouts,
                    &super::super::inline_aggregates::Plan::analyze(f, layouts)
                )
                .slots
                .is_empty()),
                "{}",
                prepared.emit_ir()
            );
        }
        let artifact = if arenas {
            prepared.physical_ir().unwrap()
        } else {
            super::super::physical::without_scope_arenas(&prepared, options).unwrap()
        }
        .emit_object()
        .unwrap();
        let source = track_arena_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("let pointer = unsafe { alloc_zeroed(layout) };", "let pointer = unsafe { alloc_zeroed(layout) }; ARENA_ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("unsafe { dealloc(pointer as *mut u8, layout) };", "ARENA_FREES.fetch_add(1, std::sync::atomic::Ordering::Relaxed); unsafe { dealloc(pointer as *mut u8, layout) };")
                .replace("fn main() {", "static ARENA_ALLOCS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nstatic ARENA_FREES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
                .replace("let value = unsafe { foster_native_entry() };", "let value = unsafe { foster_native_entry() }; let allocations = ARENA_ALLOCS.load(std::sync::atomic::Ordering::Relaxed); assert_eq!(allocations, ARENA_FREES.load(std::sync::atomic::Ordering::Relaxed)); assert!(ARENA_LIVE.lock().unwrap().is_empty()); eprintln!(\"ARENA_ALLOCS={allocations}\");");
        let executable = temporary.path.join(format!(
            "scope-arenas-{arenas}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &source, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "arenas={arenas}: {stderr}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .replace('\r', "")
                .trim(),
            "20\n20\n22\n22\n42"
        );
        counts.push(
            stderr
                .lines()
                .find_map(|line| line.strip_prefix("ARENA_ALLOCS="))
                .unwrap()
                .parse::<usize>()
                .unwrap(),
        );
    }
    assert!(
        counts[1] < counts[0],
        "arena placement must reduce actual heap allocations: {counts:?}"
    );
    eprintln!(
        "scope arena heap allocations: disabled={}, enabled={}",
        counts[0], counts[1]
    );
}

#[test]
fn scope_arenas_preserve_failure_and_cancellation_cleanup() {
    let prefix = "type Child { value: Int }\nimpl Child { func deinit() -> () { println(self.value) } }\ntype Holder { child: Child, tag: Int }\n";
    let temporary = TemporaryDirectory::create().unwrap();
    for (name, work, failure, cancelled) in [
        (
            "failure",
            "func work() -> Int { assert(false, \"scope arena failure\")\n0 }",
            "assertion failed: scope arena failure",
            false,
        ),
        (
            "cancel",
            "func work() -> Int { let index = 0\nwhile index < 100000 { index = index + 1 }\n0 }",
            "execution cancelled",
            true,
        ),
        (
            "destructor",
            "func work() -> Int { 0 }",
            "assertion failed: child cleanup failure",
            false,
        ),
    ] {
        let prefix = if name == "destructor" {
            prefix.replace(
                "println(self.value)",
                "println(self.value)\nassert(false, \"child cleanup failure\")",
            )
        } else {
            prefix.to_owned()
        };
        let source = format!(
            "{prefix}{work}\nfunc main() -> Int {{ let holder = Holder {{ child: Child {{ value: 20 }}, tag: 42 }}\nlet result = work()\nholder.tag + result }}"
        );
        let compilation = crate::compile(&source).unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let prepared = prepare_with_options(&compilation, options).unwrap();
            if optimize {
                let main = prepared
                    .functions
                    .iter()
                    .find(|f| f.ir.name == "main")
                    .unwrap();
                let layouts = NativeLayouts {
                    metadata: &prepared.program.metadata,
                    logical: &prepared.layouts,
                    physical: &prepared.physical_layouts,
                };
                assert_eq!(
                    Plan::analyze(
                        main,
                        layouts,
                        &super::super::inline_aggregates::Plan::analyze(main, layouts)
                    )
                    .slots
                    .len(),
                    1,
                    "{name}: {}",
                    prepared.emit_ir()
                );
            }
            let artifact = prepared.compile_object(options).unwrap();
            let probe = if cancelled {
                "|| PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 30"
            } else {
                "|| false"
            };
            let source = track_arena_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                    .replace("fn main() {", "static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
                    .replace("let value = unsafe { foster_native_entry() };", &format!("let result = embedded_execution({probe}, || unsafe {{ foster_native_entry() }}); assert_eq!(result.unwrap_err(), {failure:?}); assert!(ARENA_LIVE.lock().unwrap().is_empty()); let value = 42;"));
            let executable = temporary.path.join(format!(
                "scope-arena-{name}-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "{name}, optimized={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .replace('\r', "")
                    .trim(),
                "20\n42",
                "{name}, optimized={optimize}"
            );
        }
    }
}
