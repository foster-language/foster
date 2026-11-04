use foster::vm::Value;

#[test]
fn declared_interface_preserves_storage_and_dispatch() {
    let source = r#"
interface Counter {
    func increment() -> () [mut self]
    func value() -> Int [read self]
}
type Stored implements Counter { count: Int, label: String }
impl Stored {
    func increment() -> () { self.count = self.count + 1 }
    func value() -> Int { self.count }
}
func advance(counter: &Counter) -> Int { counter.increment()
counter.value() }
func main() -> Int {
    let counter = Stored { count: 41, label: "original" }
    let result = advance(counter)
    assert(counter.label == "original")
    assert(counter.count == 42)
    result
}
"#;
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
    let undeclared = source.replace(" implements Counter", "");
    assert_eq!(foster::run(&undeclared).unwrap(), Value::Integer(42));
}

#[test]
fn concrete_arguments_and_results_require_identity() {
    for source in [
        "type A { pub value: Int }\ntype B { pub value: Int }\nfunc inspect(value: &A) -> Int { value.value }\nfunc main() -> Int { inspect(B { value: 42 }) }",
        "type A { pub value: Int }\ntype B { pub value: Int }\nfunc make() -> A { B { value: 42 } }",
    ] {
        assert!(
            foster::compile(source)
                .unwrap_err()
                .message
                .contains("requires its own identity")
        );
    }
}

#[test]
fn interfaces_have_no_storage_or_constructor() {
    let error = foster::parse("interface Bad { pub value: Int }").unwrap_err();
    assert!(error.message.contains("not stored fields"));
    let error =
        foster::compile("interface Empty {}\nfunc main() -> Empty { Empty {} }").unwrap_err();
    assert!(error.message.contains("cannot be constructed"));
}

#[test]
fn concrete_types_cannot_be_interface_bounds_or_compositions() {
    for source in [
        "type Storage { pub value: Int }\ntype Other implements Storage {}",
        "type Storage { pub value: Int }\nfunc inspect<T & Storage>(value: &T) -> () { () }",
        "type Storage {}\ninterface Invalid implements Storage {}",
    ] {
        assert!(
            foster::compile(source)
                .unwrap_err()
                .message
                .contains("require interfaces")
        );
    }
}

#[test]
fn unused_types_must_implement_their_interfaces() {
    let error = foster::compile("interface Counted { func count() -> Int }\ntype Missing implements Counted {}\nfunc main() -> Int { 42 }").unwrap_err();
    assert!(error.message.contains("missing required method `count`"));
}

#[test]
fn impl_clause_declares_an_interface() {
    let source = r#"
interface Counted { func count() -> Int [read self] }
type Item { value: Int }
impl Item implements Counted { func count() -> Int { self.value } }
func count(item: &Counted) -> Int { item.count() }
func main() -> Int { count(Item { value: 42 }) }
"#;
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
}

#[test]
fn an_interface_requires_functions_even_when_fields_have_matching_names() {
    let source = "interface Counted { func count() -> Int }\ntype Item { pub count: Int }\nimpl Item implements Counted {}\nfunc main() -> Int { 42 }";
    assert!(foster::compile(source).is_err());
}

#[test]
fn conditional_interface_implementation_keeps_its_bounds() {
    let source = r#"
import core.copy.Copy
interface Snapshot<T> { func snapshot() -> T [read self] }
type Box<T> { value: T }
impl Box<T & Copy> implements Snapshot<T> {
    func snapshot() -> T { self.value.copy() }
}
func snapshot<T>(value: &Snapshot<T>) -> T { value.snapshot() }
func main() -> Int { snapshot(Box { value: 42 }) }
"#;
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
    let rejected = source.replace(
        "func main() -> Int { snapshot(Box { value: 42 }) }",
        "type Unique {}\nfunc main() -> Unique { snapshot(Box { value: Unique {} }) }",
    );
    assert!(foster::compile(&rejected).is_err());
}

#[test]
fn matching_copy_method_satisfies_copy_without_declaration() {
    let source = r#"
import core.copy.Copy
type Item { value: Int }
impl Item { func copy() -> Self [read self] { Item { value: self.value } } }
func duplicate<T & Copy>(value: &T) -> T { value.copy() }
func main() -> Int { duplicate(Item { value: 42 }).value }
"#;
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
}

#[test]
fn bytecode_retains_interface_kind_and_empty_concrete_identity() {
    let compilation =
        foster::compile("interface Surface {}\ntype Empty {}\nfunc main() -> Empty { Empty {} }")
            .unwrap();
    let program = foster::vm::compile(&compilation).unwrap();
    let bytes = foster::vm::encode_program(&program).unwrap();
    let decoded = foster::vm::decode_program(&bytes).unwrap();
    let surface = *decoded
        .metadata
        .records
        .iter()
        .find(|(_, record)| record.name == "Surface")
        .unwrap()
        .0;
    let empty = *decoded
        .metadata
        .records
        .iter()
        .find(|(_, record)| record.name == "Empty")
        .unwrap()
        .0;
    assert!(decoded.metadata.records[&surface].interface);
    assert!(!decoded.metadata.records[&empty].interface);
    let verified = decoded.into_verified().unwrap();
    assert!(
        matches!(foster::vm::Machine::new(&verified).run_main().unwrap(),
        Value::Record { record: Some(actual), .. } if actual == empty)
    );
}

#[test]
fn impl_conformance_checks_every_overload_and_public_visibility() {
    let source = r#"
pub interface Render {
    func render(value: &Int) -> Int
    func render(value: &Bool) -> Int
}
pub type Printer {}
impl Printer implements Render {
    pub func render(value: &Int) -> Int { value }
    pub func render(value: &Bool) -> Int { 42 }
}
func inspect(printer: &Render) -> Int { printer.render(0) + printer.render(true) }
func main() -> Int { inspect(Printer {}) }
"#;
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
    let private = source.replace("pub func render(value: &Bool)", "func render(value: &Bool)");
    assert!(foster::compile(&private).is_err());
}

#[test]
fn sequence_implementations_can_return_their_own_concrete_type() {
    let source = r#"
type Repeated { value: Int }
impl Repeated {
    func empty?() -> Bool { false }
    func length() -> Int { 1 }
    func head() -> Int { self.value }
    func rest() -> Self { Repeated { value: self.value } }
}
func first(values: &Sequence<Int>) -> Int { values.head() }
func main() -> Int { first(Repeated { value: 42 }) }
"#;
    assert_eq!(foster::run(source).unwrap(), Value::Integer(42));
}

#[test]
fn borrowed_methods_take_precedence_over_same_named_storage() {
    let source = include_str!("../fixtures/programs/native_indexed_contract_storage.fos");
    let compilation = foster::compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap(),
            Value::Integer(42)
        );
    }
}
