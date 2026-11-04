use foster::vm::{self, Value};

#[test]
fn reordered_intersection_requirements_share_dispatch_identity() {
    let template = r#"
interface A { func first() -> Int [read self] }
interface B { func second() -> Int [read self] }
type Item implements A, B { pub first: Int, pub second: Int }
impl Item { func first() -> Int { self.first }
func second() -> Int { self.second } }
interface First { pub func apply(value: &A & B) -> Int }
interface Second { pub func apply(value: &B & A) -> Int }
type Implementation implements Second, First {}
impl Implementation {
    func apply(value: &ORDER) -> Int { value.first() }
}
func first(receiver: &First, value: &Item) -> Int { receiver.apply(value) }
func second(receiver: &Second, value: &Item) -> Int { receiver.apply(value) }
func main() -> Int {
    let receiver = Implementation {}
    let value = Item { first: 21, second: 7 }
    first(receiver, value) + second(receiver, value)
}
"#;
    for order in ["A & B", "B & A"] {
        check(&template.replace("ORDER", order));
    }
}

#[test]
fn reordered_generic_intersections_preserve_later_parameter_relationships() {
    let template = r#"
interface A<T> { func first() -> T [read self] }
interface B<T> { func second() -> T [read self] }
type Item implements A<Int>, B<Bool> { pub first: Int, pub second: Bool }
impl Item { func first() -> Int { self.first }
func second() -> Bool { self.second } }
interface First { pub func apply<T, U>(value: &A<T> & B<U>, marker: &T) -> Int }
interface Second { pub func apply<X, Y>(value: &B<Y> & A<X>, marker: &X) -> Int }
type Implementation implements Second, First {}
impl Implementation {
    func apply<T, U>(value: &ORDER, marker: &T) -> Int { 21 }
}
func first(receiver: &First, value: &Item) -> Int { receiver.apply(value, 5) }
func second(receiver: &Second, value: &Item) -> Int { receiver.apply(value, 5) }
func main() -> Int {
    let receiver = Implementation {}
    let value = Item { first: 42, second: true }
    first(receiver, value) + second(receiver, value)
}
"#;
    for order in ["A<T> & B<U>", "B<U> & A<T>"] {
        check(&template.replace("ORDER", order));
    }
}

fn check(source: &str) {
    let compilation = foster::compile(source).unwrap();
    let slots = compilation
        .types
        .dispatch_keys
        .iter()
        .filter(|key| key.name == "apply")
        .collect::<Vec<_>>();
    assert_eq!(slots.len(), 1, "equivalent requirements must share a slot");
    let implementation = compilation
        .hir
        .functions
        .iter()
        .find(|(_, function)| function.name == "Implementation.apply")
        .unwrap()
        .0;
    assert_eq!(
        &compilation
            .types
            .method_dispatch_key(implementation, "apply")
            .unwrap(),
        slots[0]
    );
    for optimize in [false, true] {
        let program =
            vm::compile_with_options(&compilation, vm::CompileOptions { optimize }).unwrap();
        let program = vm::decode_program(&vm::encode_program(&program).unwrap()).unwrap();
        assert_eq!(
            vm::Machine::new(&program.clone().into_verified().unwrap())
                .run_main()
                .unwrap(),
            Value::Integer(42)
        );
    }
}
