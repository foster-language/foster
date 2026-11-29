use super::*;

#[test]
fn index_ranges_preserve_aliases_callbacks_and_allocations() {
    let c = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_index_ranges.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
    super::tests::check_compilation_allocations(&c, "42", "index-ranges");
}

#[test]
fn index_ranges_select_guarded_calls_without_new_length_parameters() {
    let c = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_index_ranges.fos"
    ))
    .unwrap();
    let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
    let enabled = p.physical_ir().unwrap();
    let disabled = super::super::reference_cache::without_index_ranges(|| p.physical_ir().unwrap());
    for (name, profitable) in [
        ("guarded", true),
        ("constant", true),
        ("same", true),
        ("through", false),
    ] {
        let f = p.functions.iter().find(|f| f.ir.name == name).unwrap();
        let symbol = format!(
            "foster_body_{}",
            f.instance.ir_function.into_raw().into_u32()
        );
        let stats = |program: &PhysicalProgram| {
            let f = program
                .functions
                .iter()
                .find(|f| {
                    program
                        .module
                        .declarations()
                        .get_function_decl(f.id)
                        .name
                        .as_deref()
                        == Some(symbol.as_str())
                })
                .unwrap();
            let calls = f
                .body
                .layout
                .blocks()
                .flat_map(|b| f.body.layout.block_insts(b))
                .filter(|i| {
                    super::super::function_summaries::target(&f.body, *i).is_some_and(|id| {
                        program
                            .module
                            .declarations()
                            .get_function_decl(id)
                            .name
                            .as_deref()
                            .is_some_and(|n| n.starts_with("foster_shape_body_"))
                    })
                })
                .count();
            let parameters: usize = f
                .body
                .layout
                .blocks()
                .map(|b| f.body.dfg.block_params(b).len())
                .sum();
            (calls, parameters)
        };
        let a = stats(&enabled);
        let b = stats(&disabled);
        assert_eq!(a.0 > b.0, profitable, "{name}: {a:?} versus {b:?}");
        assert!(
            a.1 <= b.1,
            "range-only edge must not add a length phi: {name}"
        );
    }
}

fn bounds_failure(source: &str, label: &str) {
    let c = crate::compile(source).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    let mut outputs = Vec::new();
    for optimize in [false, true] {
        assert!(crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).is_err());
        let executable = temporary.path.join(format!(
            "{label}-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        build_executable(&c, &executable, CompileOptions { optimize }).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(!output.status.success(), "{label}, optimize={optimize}");
        outputs.push(output);
    }
    assert_eq!(outputs[0].stdout, outputs[1].stdout);
    assert_eq!(outputs[0].stderr, outputs[1].stderr);
}

#[test]
fn index_ranges_reshape_through_an_alias_keeps_the_check() {
    bounds_failure(
        r#"
import core.list.List
func clear(alias: &List<Int>) -> () [reshape alias$items] { alias.clear() }
func probe(items: &List<Int>, alias: &List<Int>) -> Int {
    let before = items[1]
    clear(alias)
    before + items[0]
}
func main() -> Int { let items = [20,21]
    probe(items,items) }
"#,
        "range-reshape-alias",
    );
}

#[test]
fn index_ranges_callback_reshape_keeps_the_check() {
    bounds_failure(
        r#"
import core.list.List
func invoke(action: &func() -> () [reshape $captures]) -> () { action() }
func main() -> Int {
    let items = [20,21]
    let action = [& items] () -> { items.clear() }
    let before = items[1]
    invoke(action)
    before + items[0]
}
"#,
        "range-callback-reshape",
    );
}

#[test]
fn index_ranges_reloaded_mutable_index_keeps_the_check() {
    bounds_failure(
        r#"
import core.list.List
func change(index: &Int) -> () [mut index] { index = -1 }
func probe(items: &List<Int>, index: &Int) -> Int {
    return 0 if index < 0
    return 0 if index > 1
    let before = items[1]
    change(index)
    before + items[index]
}

func main() -> Int { let items = [20,21]
    let index = 0
    probe(items,index) }
"#,
        "range-index-alias",
    );
}

#[test]
fn index_ranges_signed_upper_bound_alone_keeps_the_check() {
    bounds_failure(
        r#"
import core.list.List
func bump(items: &List<Int>) -> () [mut items$items] { items[0] = items[0] + 1 }
func probe(items: &List<Int>, lower: Int, upper: Int) -> Int {
    return 0 if lower > upper
    let before = items[upper]
    bump(items)
    before + items[lower]
}
func main() -> Int { let items = [20,21]
    probe(items,-1,1) }
"#,
        "range-negative-lower",
    );
}

#[test]
fn index_ranges_resumed_poll_rechecks_shrunk_bounds_and_preserves_cancellation() {
    let source = r#"
import core.list.List
func bump(items: &List<Int>) -> () [mut items$items] { items[0] = items[0] + 1 }
func probe(items: &List<Int>) -> Int {
    let before = items[3]
    let status = bump(items)
    let after = items[2]
    assert(status == ())
    before + after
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
assert_eq!(value, 7);
SHAPE_ROOT.store(0, std::sync::atomic::Ordering::SeqCst);
SHAPE_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
assert_eq!(embedded_execution(shape_probe, || unsafe { foster_native_entry() }), Err("index 2 is outside 0..2".into()));
assert!(SHAPE_CALLS.load(std::sync::atomic::Ordering::SeqCst) >= 3);
SHAPE_ROOT.store(0, std::sync::atomic::Ordering::SeqCst);
SHAPE_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
assert_eq!(embedded_execution(|| SHAPE_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2, || unsafe { foster_native_entry() }), Err("execution cancelled".into()));
"#);
        let executable = temporary.path.join(format!(
            "range-resumed-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &rust, None).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "optimize={optimize}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "7");
    }
}
