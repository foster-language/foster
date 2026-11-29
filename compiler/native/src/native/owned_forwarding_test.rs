use super::*;

#[test]
fn adjacent_scalar_stores_preserve_alias_callback_and_reshape_reads() {
    let source = r#"
type Item { value: Int, flag: Bool, ratio: Float, text: String }
func observe(a: &Item, b: &Item) -> Int {
    a.value = 3
    let before = a.value
    b.value = 4
    before + a.value
}
func through(action: &func() -> () [mut $captures], item: &Item) -> Int {
    item.value = 3
    let before = item.value
    action()
    before + item.value
}
func replace(item: &Item) -> () [reshape item] {
    item = Item { value: 42, flag: false, ratio: 3.5, text: "replacement" }
}
func scalars(item: Item) -> Int {
    item.flag = !item.flag
    assert(item.flag)
    item.ratio = item.ratio + 2.0
    assert(item.ratio == 3.5)
    item.value = item.value + 1
    item.value
}
func main() -> Int {
    assert(scalars(Item { value: 41, flag: false, ratio: 1.5, text: "owned" }) == 42)
    let a = Item { value: 0, flag: false, ratio: 1.5, text: "a" }
    let b = Item { value: 0, flag: false, ratio: 1.5, text: "b" }
    assert(observe(a, a) == 7)
    assert(observe(a, b) == 6)
    let action = [& a] () -> { a.value = 9 }
    assert(through(action, a) == 12)
    replace(a)
    a.value
}
"#;
    let c = crate::compile(source).unwrap();
    super::tests::check_compilation_allocations(&c, "42", "adjacent-scalars");
}

#[test]
fn owned_forwarding_preserves_poll_counts_and_callee_before_caller_cleanup() {
    let source = r#"
type Item { value: Int, name: String }
impl Item { func deinit() -> () { println(self.name) } }
func forward(item: Item) -> Item { move item }
func main() -> Int {
    let outer = Item { value: 0, name: "outer" }
    let item = Item { value: 42, name: "inner" }
    let next = forward(move item)
    next.value + outer.value
}
"#;
    let c = crate::compile(source).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    super::tests::check_compilation_allocations(&c, "inner\nouter\n42", "owned-forwarding");
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let p = prepare_with_options(&c, options).unwrap();
        if optimize {
            let f = p.functions.iter().find(|f| f.ir.name == "forward").unwrap();
            assert!(
                super::super::owned_forwarding::analyze(&p.functions, &p.layouts)
                    .contains_key(&f.instance.ir_function)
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
            "forward-polls-{optimize}{}",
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
