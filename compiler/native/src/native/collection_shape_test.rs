use super::*;

#[test]
fn collection_shape_preserves_aliases_callbacks_and_reshape() {
    let source = include_str!("../../../../tests/fixtures/programs/native_collection_shape.fos");
    let compilation = crate::compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
    super::tests::check_compilation_allocations(&compilation, "42", "collection-shape");
}

#[test]
fn collection_shape_clear_through_alias_keeps_bounds_failure() {
    let source = r#"
import core.list.List
func clear(other: &List<Int>) -> () [reshape other$items] { other.clear() }
func probe(items: &List<Int>, alias: &List<Int>) -> Int {
    let before = items[0]
    clear(alias)
    before + items[0]
}
func main() -> Int { let items = [42]
    probe(items, items) }
"#;
    assert_bounds_failure(source, "shape-cleared");
}

#[test]
fn collection_shape_reuses_header_loads_across_real_calls() {
    let source = r#"
import core.list.List
func bump(items: &List<Int>) -> () [mut items$items] { items[0] = items[0] + 1 }
func probe(items: &List<Int>) -> Int {
    let before = items[0]
    let length = items.length()
    bump(items)
    before + items[0] + length + items.length()
}
func main() -> Int { let items = [19, 2]
    assert(probe(items) == 43)
    42 }
"#;
    for (source, function_name, profitable) in [
        (source, "probe", true),
        (
            include_str!("../../../../benchmarks/native_runtime/shape_update.fos"),
            "scan",
            true,
        ),
        (
            include_str!("../../../../benchmarks/native_runtime/shape_alias.fos"),
            "observe",
            true,
        ),
        (
            include_str!("../../../../benchmarks/native_runtime/shape_dead_length.fos"),
            "scan",
            false,
        ),
    ] {
        let compilation = crate::compile(source).unwrap();
        let prepared = prepare(&compilation).unwrap();
        let target = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == function_name)
            .unwrap();
        let name = format!(
            "foster_body_{}",
            target.instance.ir_function.into_raw().into_u32()
        );
        let count = |physical: &PhysicalProgram| {
            let function = physical
                .functions
                .iter()
                .find(|f| {
                    physical
                        .module
                        .declarations()
                        .get_function_decl(f.id)
                        .name
                        .as_deref()
                        == Some(name.as_str())
                })
                .unwrap();
            function
                .body
                .layout
                .blocks()
                .flat_map(|b| function.body.layout.block_insts(b))
                .filter(|inst| {
                    super::super::function_summaries::target(&function.body, *inst).is_some_and(
                        |id| {
                            physical
                                .module
                                .declarations()
                                .get_function_decl(id)
                                .name
                                .as_deref()
                                .is_some_and(|n| n.starts_with("foster_shape_body_"))
                        },
                    )
                })
                .count()
        };
        let enabled = prepared.physical_ir().unwrap();
        let disabled = super::super::function_summaries::with_rewrites(
            true,
            true,
            super::super::function_summaries::RewriteOrder::NoShapeReuse,
            || prepared.physical_ir().unwrap(),
        );
        assert!(
            (count(&enabled) > count(&disabled)) == profitable,
            "{function_name}: enabled={} disabled={}",
            count(&enabled),
            count(&disabled)
        );
    }
}

#[test]
fn collection_shape_embedding_callbacks_reload_and_cancellation_stops_reads() {
    let source = r#"
import core.list.List
func bump(items: &List<Int>) -> () [mut items$items] { items[0] = items[0] + 1 }
func probe(items: &List<Int>) -> Int {
    let before = items[0]
    let size = items.length()
    let status = bump(items)
    let after = items[0]
    assert(status == ())
    before + after + size + items.length()
}
func main() -> Int { let items = [10, 2, 3, 4]
    probe(items) }
"#;
    let compilation = crate::compile(source).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        let list = prepared.layouts.layouts().iter().find(|layout| matches!(&layout.kind,
            LayoutKind::Builtin { ty: ExecutableType::List(item) } if item.as_ref() == &ExecutableType::Integer)).unwrap();
        let physical = prepared.physical_layouts.get(list.id);
        let PhysicalKind::Buffer {
            data_offset,
            length_offset,
            ..
        } = physical.kind
        else {
            unreachable!()
        };
        let artifact = prepared.compile_object(options).unwrap();
        let mut rust = entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        );
        let allocation = "extern \"C\" fn foster_rt_v5_alloc(size: i64, align: i64) -> usize {";
        assert_eq!(rust.matches(allocation).count(), 1);
        rust = rust.replace(
            allocation,
            "extern \"C\" fn shape_original_alloc(size: i64, align: i64) -> usize {",
        );
        rust.push_str(&format!(r#"
static SHAPE_ROOT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static SHAPE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static SHAPE_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_alloc(size: i64, align: i64) -> usize {{
    let pointer = shape_original_alloc(size, align);
    if SHAPE_ARMED.load(std::sync::atomic::Ordering::SeqCst) && size == {size} {{
        let _ = SHAPE_ROOT.compare_exchange(0, pointer, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst);
    }}
    pointer
}}
fn shape_probe() -> bool {{
    if SHAPE_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2 {{
        let root = SHAPE_ROOT.load(std::sync::atomic::Ordering::SeqCst);
        assert_ne!(root, 0);
        unsafe {{
            let data = *((root + {data}) as *const usize);
            *(data as *mut i64) = 30;
            *((root + {length}) as *mut i64) = 2;
        }}
    }}
    false
}}
"#, size = physical.size, data = data_offset, length = length_offset));
        rust = rust.replace("let value = unsafe { foster_native_entry() };", r#"
SHAPE_ARMED.store(true, std::sync::atomic::Ordering::SeqCst);
let value = unsafe { foster_native_entry() };
assert_eq!(value, 29);
SHAPE_ROOT.store(0, std::sync::atomic::Ordering::SeqCst);
SHAPE_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
assert_eq!(embedded_execution(shape_probe, || unsafe { foster_native_entry() }), Ok(47));
assert!(SHAPE_CALLS.load(std::sync::atomic::Ordering::SeqCst) >= 3);
SHAPE_ROOT.store(0, std::sync::atomic::Ordering::SeqCst);
SHAPE_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
assert_eq!(embedded_execution(|| SHAPE_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2, || unsafe { foster_native_entry() }), Err("execution cancelled".into()));
"#);
        let executable = temporary.path.join(format!(
            "shape-callback-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "optimize={optimize}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "29");
    }
}

fn assert_bounds_failure(source: &str, label: &str) {
    let compilation = crate::compile(source).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    let mut outputs = Vec::new();
    for optimize in [false, true] {
        assert!(
            crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .is_err()
        );
        let executable = temporary.path.join(format!(
            "{label}-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        build_executable(&compilation, &executable, CompileOptions { optimize }).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(!output.status.success());
        outputs.push(output);
    }
    assert_eq!(outputs[0].stdout, outputs[1].stdout);
    assert_eq!(outputs[0].stderr, outputs[1].stderr);
}

#[test]
fn collection_shape_different_index_is_not_covered_by_an_old_check() {
    let source = r#"
import core.list.List
func bump(items: &List<Int>) -> () [mut items$items] { items[0] = items[0] + 1 }
func probe(items: &List<Int>) -> Int {
    let before = items[0]
    bump(items)
    before + items[1]
}
func main() -> Int { let items = [42]
    probe(items) }
"#;
    assert_bounds_failure(source, "shape-other-index");
}

#[test]
fn uniqueness_flow_aliases_callbacks_and_replacement_keep_cleanup() {
    let c = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_uniqueness_flow.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
    super::tests::check_compilation_allocations(&c, "42", "uniqueness-flow");
}

#[test]
fn uniqueness_flow_polling_keeps_cancellation_and_nested_probe_scopes() {
    let c = crate::compile(
        r#"
type Item { value: Int, text: String }
func forward(item: Item) -> Item { move item }
func main() -> Int {
    let item = Item { value: 0, text: "owned" }
    while item.value < 42 {
        item.value = item.value + 1
        item = forward(move item)
    }
    item.value
}
"#,
    )
    .unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let artifact = prepare_with_options(&c, options)
            .unwrap()
            .compile_object(options)
            .unwrap();
        let rust = entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        );
        let needle = "let value = unsafe { foster_native_entry() };";
        assert_eq!(rust.matches(needle).count(), 1);
        let rust = rust.replace(
            needle,
            r#"
static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn nested_probe() -> bool {
    if PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
        assert_eq!(embedded_execution(|| false, || 7_i64), Ok(7));
    }
    false
}
let value = unsafe { foster_native_entry() };
assert_eq!(value, 42);
assert_eq!(embedded_execution(nested_probe, || unsafe { foster_native_entry() }), Ok(42));
assert!(PROBES.load(std::sync::atomic::Ordering::SeqCst) > 0);
PROBES.store(0, std::sync::atomic::Ordering::SeqCst);
assert_eq!(embedded_execution(|| PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2,
    || unsafe { foster_native_entry() }), Err("execution cancelled".into()));
"#,
        );
        let executable = temporary.path.join(format!(
            "unique-polls-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    }
}
