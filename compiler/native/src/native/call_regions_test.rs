use super::*;

#[test]
fn canonical_string_constructors_preserve_call_region_eligibility() {
    let compilation = crate::compile(
        r#"
import core.string.String
enum Wrapped = Text(String)
func wrapped(text: &String) -> Wrapped {
    Wrapped.Text(text.copy().byte_slice(0, text.byte_length()))
}
func length(result: &Wrapped) -> Int {
    branch result { Wrapped.Text(text) -> text.byte_length() }
}
func main() -> Int {
    let text = "abc"
    let index = 0
    while index < 4 {
        assert(length(wrapped(text)) == 3)
        index = index + 1
    }
    42
}
"#,
    )
    .unwrap();
    let prepared = prepare(&compilation).unwrap();
    let analysis = super::super::call_regions::Analysis::analyze(&prepared);
    let slice = prepared
        .functions
        .iter()
        .find(|f| f.ir.name == "String.byte_slice")
        .unwrap();
    assert!(slice.ir.blocks.iter().flat_map(|b| &b.instructions).any(|entry| {
        matches!(entry.instruction, ir::Instruction::Portable(Instruction::MakeRecord { destination, .. })
            if slice.ir.value_type(destination) == NativeType::String)
    }));
    assert!(analysis.safe.contains(&slice.instance.ir_function));
    assert!(analysis.used.contains(&slice.instance.ir_function));
    let copy = prepared
        .functions
        .iter()
        .find(|f| f.ir.name == "String.copy")
        .unwrap();
    assert!(analysis.safe.contains(&copy.instance.ir_function));
    assert!(analysis.used.contains(&copy.instance.ir_function));
}

#[test]
fn call_regions_preserve_nested_cleanup_and_reduce_allocations() {
    let fixture = include_str!("../../../../tests/fixtures/programs/native_call_regions.fos");
    let failing = fixture.replace(
        "parse(move token, text)\n}",
        "let result = parse(move token, text)\nassert(false, \"nested result failed\")\nresult\n}",
    );
    assert_ne!(fixture, failing);
    let exhausted = "enum Node = End | More(Node)\nfunc build(depth: Int) -> Node { return Node.End if depth == 0\nNode.More(build(depth - 1)) }\nfunc count(node: &Node) -> Int { branch node { Node.End -> 0\nNode.More(next) -> 1 + count(next) } }\nfunc main() -> Int { let node = build(700)\nassert(count(node) == 700)\n42 }";
    let temporary = TemporaryDirectory::create().unwrap();
    for (name, text, error, expected) in [
        ("nested", fixture, None, "7\n7\n7\n42"),
        (
            "failure",
            failing.as_str(),
            Some("assertion failed: nested result failed"),
            "7\n42",
        ),
        ("exhausted", exhausted, None, "42"),
    ] {
        let compilation = crate::compile(text).unwrap();
        for optimize in [false, true] {
            let result =
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize });
            if let Some(error) = error {
                assert_eq!(result.unwrap_err().message, error);
            } else {
                assert_eq!(result.unwrap(), crate::vm::Value::Integer(42));
            }
        }
        let mut counts = Vec::new();
        for (optimize, enabled) in [(false, false), (true, false), (true, true)] {
            let options = CompileOptions { optimize };
            let prepared = prepare_with_options(&compilation, options).unwrap();
            let analysis = super::super::call_regions::Analysis::analyze(&prepared);
            assert!(
                !optimize || !analysis.used.is_empty(),
                "{name}: no region sites\n{}",
                prepared.emit_ir()
            );
            let artifact = if enabled {
                prepared.physical_ir().unwrap()
            } else {
                super::super::physical::without_call_regions(&prepared, options).unwrap()
            }
            .emit_object()
            .unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("let pointer = unsafe { alloc_zeroed(layout) };", "REGION_ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed); let pointer = unsafe { alloc_zeroed(layout) };")
                .replace("fn main() {", "static REGION_ALLOCS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {");
            let invocation = if let Some(error) = error {
                format!(
                    "let result = embedded_execution(|| false, || unsafe {{ foster_native_entry() }}); assert_eq!(result.unwrap_err(), {error:?}); let value = 42;"
                )
            } else {
                "let value = unsafe { foster_native_entry() };".to_owned()
            };
            let source = source.replace("let value = unsafe { foster_native_entry() };", &(invocation + " assert!(ARENA_LIVE.lock().unwrap().is_empty()); eprintln!(\"ALLOCS={}\", REGION_ALLOCS.load(std::sync::atomic::Ordering::Relaxed));"));
            let executable = temporary.path.join(format!(
                "regions-{name}-{optimize}-{enabled}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "{name} enabled={enabled}: {stderr}"
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .replace('\r', "")
                    .trim(),
                expected
            );
            let allocations = stderr
                .lines()
                .find_map(|s| s.strip_prefix("ALLOCS="))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            counts.push(allocations);
        }
        assert!(counts[2] < counts[1], "{name}: {counts:?}");
        if name == "exhausted" {
            assert!(counts[2] > 0, "exhaustion must exercise the heap fallback");
        }
    }
}

#[test]
fn call_regions_preserve_cancellation_in_ordinary_and_actor_execution() {
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_call_regions.fos"
    ))
    .unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    let mut probes = Vec::new();
    for enabled in [false, true] {
        let options = CompileOptions { optimize: true };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        let artifact = if enabled {
            prepared.physical_ir().unwrap()
        } else {
            super::super::physical::without_call_regions(&prepared, options).unwrap()
        }
        .emit_object()
        .unwrap();
        let source = super::scope_arenas_test::track_arena_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
            .replace("fn main() {", r#"
static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn cancel() -> bool { PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= LIMIT.load(std::sync::atomic::Ordering::SeqCst) }
fn exercise() {
    let mut cancelled = 0;
    for limit in (0..192).chain(std::iter::once(usize::MAX)) {
        LIMIT.store(limit, std::sync::atomic::Ordering::SeqCst);
        PROBES.store(0, std::sync::atomic::Ordering::SeqCst);
        match embedded_execution(cancel, || unsafe { foster_native_entry() }) {
            Err(message) => { assert_eq!(message, "execution cancelled"); cancelled += 1; }
            Ok(value) => assert_eq!(value, 42),
        }
        assert!(ARENA_LIVE.lock().unwrap().is_empty());
        eprintln!("PROBES={}", PROBES.load(std::sync::atomic::Ordering::SeqCst));
    }
    assert!(cancelled > 10);
}
fn main() {
"#)
            .replace("let value = unsafe { foster_native_entry() };", "exercise(); may::config().set_workers(1); may::go!(exercise).join().unwrap(); let value = 42;");
        let executable = temporary.path.join(format!(
            "regions-cancel-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &source, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "enabled={enabled}: {stderr}");
        probes.push(
            stderr
                .lines()
                .filter_map(|s| s.strip_prefix("PROBES="))
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(
        probes[0], probes[1],
        "region placement must not change polls"
    );
}

#[test]
fn call_regions_reject_publication_and_returned_or_cross_block_graphs() {
    let source = "enum Node = End | More(Node)\ntype Holder { value: Node }\nfunc publish(holder: &Holder) -> Node { holder.value = Node.More(Node.End)\nNode.End }\nfunc build(n: Int) -> Node { return Node.End if n == 0\nNode.More(build(n - 1)) }\nfunc escaped() -> Node { build(2) }\nfunc cross(n: &Int) -> Int { let node = build(2)\nif n > 0 { println(n) }\nbranch node { Node.End -> 0\nNode.More(_) -> 42 } }\nfunc main() -> Int { let holder = Holder { value: Node.End }\nlet changed = publish(holder)\nlet returned = escaped()\nassert(cross(1) == 42)\n42 }";
    let compilation = crate::compile(source).unwrap();
    let prepared = prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
    let analysis = super::super::call_regions::Analysis::analyze(&prepared);
    for name in ["escaped", "cross"] {
        let f = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == name)
            .unwrap();
        assert!(
            analysis.sites[&f.instance.ir_function].is_empty(),
            "{name} must keep escaping storage on the heap"
        );
    }
    let publish = prepared
        .functions
        .iter()
        .find(|f| f.ir.name == "publish")
        .unwrap();
    assert!(!analysis.safe.contains(&publish.instance.ir_function));
}
