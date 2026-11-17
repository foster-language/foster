fn run(source: &str) -> String {
    let compilation = foster::compile(source).unwrap();
    foster::vm::run(&compilation).unwrap().to_string()
}

#[test]
fn explicit_defaults_and_local_implementations_win() {
    assert_eq!(
        run(include_str!(
            "../fixtures/programs/selected_composition.fos"
        )),
        "42"
    );
}

#[test]
fn concrete_composition_and_conflicting_interface_results_are_rejected() {
    for source in [
        "type A { pub value: Int } type B { pub value: String } interface C implements A, B {} func main() {}",
        "pub interface A {\n    pub func value() -> Int\n} pub interface B {\n    pub func value() -> String\n} impl A { pub func value() -> Int { 1 } } impl B { pub func value() -> String { \"bad\" } } type C implements A, B {} impl C { use B.value } func main() { C {}.value() }",
    ] {
        let error = foster::compile(source).unwrap_err().to_string();
        assert!(
            error.contains("incompatible") || error.contains("require interfaces"),
            "{error}"
        );
    }
}

#[test]
fn defaults_specialize_generics_and_preserve_overloads() {
    assert_eq!(
        run(include_str!(
            "../fixtures/programs/selected_generic_defaults.fos"
        )),
        "42"
    );
}

#[test]
fn incompatible_effects_and_ownership_are_rejected() {
    for implementation in [
        "pub func action(value: &Int) -> Int [mut self] { self.write(value)\nself.value() }",
        "pub func action(value: Int) -> Int [consume value] { value }",
    ] {
        let action_contract = implementation.split(" {").next().unwrap();
        let source = format!(
            r#"
pub interface A {{ func value() -> Int [read self]
func action(value: &Int) -> Int [read self, read value] }}
pub interface B {{ func value() -> Int [read self]
func write(value: &Int) -> () [mut self]
{action_contract} }}
impl A {{ pub func action(value: &Int) -> Int [read self, read value] {{ self.value() + value }} }}
impl B {{ {implementation} }}
type C implements A, B {{ value: Int }}
impl C {{ use B.action
func value() -> Int {{ self.value }}
func write(value: &Int) -> () {{ self.value = value }} }}
func main() {{ C {{ value: 1 }}.action(2) }}
"#
        );
        let error = foster::compile(&source).unwrap_err().to_string();
        assert!(
            error.contains("incompatible") && error.contains("action"),
            "{error}"
        );
        assert!(!error.contains("missing required method"), "{error}");
    }
}

#[test]
fn defaults_keep_lexical_scope_across_modules() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/composition_defaults");
    assert_eq!(foster::run_package(path).unwrap().to_string(), "42");
}

#[test]
fn a_purer_default_does_not_narrow_a_declared_contract() {
    assert_eq!(
        run(r#"
pub interface A { func value() -> Int [read self]
func get() -> Int [read self] }
pub interface B { func value() -> Int [read self]
func get() -> Int [read self] }
impl A { pub func get() -> Int { 0 } }
impl B { pub func get() -> Int { self.value() } }
type C implements A, B { value: Int }
impl C { use B.get
func value() -> Int { self.value } }
func main() -> Int { C { value: 42 }.get() }
"#),
        "42"
    );
}

const DEFAULTS: &str = r#"
pub interface First { func value() -> Int }
pub interface Second { func value() -> Int }
impl First { pub func value() -> Int { 1 } }
impl Second { pub func value() -> Int { 2 } }
"#;

fn assert_result(source: &str, expected: i64) {
    let compilation = foster::compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap(),
            foster::vm::Value::Integer(expected)
        );
    }
}

#[test]
fn interface_order_never_resolves_a_default_conflict() {
    for interfaces in ["First, Second", "Second, First"] {
        let source = format!(
            "{DEFAULTS}\ntype Item implements {interfaces} {{}}\nfunc main() -> Int {{ 42 }}"
        );
        let error = foster::compile(&source).unwrap_err();
        assert!(error.message.contains("ambiguous defaults"), "{error}");
        assert!(error.message.contains("use Interface.value"), "{error}");
        assert_result(&format!("{source}\nimpl Item {{ use Second.value }}\nfunc selected() -> Int {{ Item {{}}.value() }}" ).replace("func main() -> Int { 42 }", "func main() -> Int { selected() }"), 2);
    }
}

#[test]
fn one_selection_is_used_through_every_interface() {
    for interfaces in ["First, Second", "Second, First"] {
        assert_result(
            &format!(
                r#"{DEFAULTS}
type Item implements {interfaces} {{}}
impl Item {{ use Second.value }}
func first(item: &First) -> Int {{ item.value() }}
func second(item: &Second) -> Int {{ item.value() }}
func main() -> Int {{ let item = Item {{}}
assert(first(item) == 2)
assert(second(item) == 2)
item.value() }}"#
            ),
            2,
        );
        assert_result(
            &format!(
                r#"{DEFAULTS}
type Item implements {interfaces} {{}}
impl Item {{ func value() -> Int {{ 42 }} }}
func first(item: &First) -> Int {{ item.value() }}
func second(item: &Second) -> Int {{ item.value() }}
func main() -> Int {{ let item = Item {{}}
assert(first(item) == 42)
assert(second(item) == 42)
item.value() }}"#
            ),
            42,
        );
    }
}

#[test]
fn shared_diamond_defaults_are_not_ambiguous() {
    for parents in ["Left, Right", "Right, Left"] {
        assert_result(
            &format!(
                r#"
pub interface Base {{ func value() -> Int }}
impl Base {{ pub func value() -> Int {{ 42 }} }}
pub interface Left implements Base {{}}
pub interface Right implements Base {{}}
type Item implements {parents} {{}}
func main() -> Int {{ Item {{}}.value() }}"#
            ),
            42,
        );
    }
}

#[test]
fn selected_parent_defaults_propagate_and_keep_unrelated_overloads() {
    assert_result(
        r#"
pub interface First {
    pub func value(n: Int) -> Int
}
pub interface Second {
    pub func value(n: Int) -> Int
    pub func value(text: &String) -> Int
}
impl First { pub func value(n: Int) -> Int { n } }
impl Second {
 pub func value(n: Int) -> Int { 0 }
 pub func value(text: &String) -> Int { text.length() }
}
pub interface Chosen implements First, Second {}
impl Chosen { use First.value }
type Item implements Chosen {}
func main() -> Int { let item = Item {}
assert(item.value("hello") == 5)
item.value(42) }
"#,
        42,
    );
}

#[test]
fn inherited_provider_names_select_their_exported_default() {
    assert_result(
        r#"
pub interface Base {
    pub func value() -> Int
}
impl Base { pub func value() -> Int { 42 } }
pub interface First implements Base {}
pub interface Second {
    pub func value() -> Int
}
impl Second { pub func value() -> Int { 0 } }
type Item implements First, Second {}
impl Item { use First.value }
func main() -> Int { Item {}.value() }
"#,
        42,
    );
}

#[test]
fn generic_selections_preserve_arguments_and_diamond_identity() {
    for selector in ["First<U>", "First"] {
        assert_result(
            &format!(
                r#"
pub interface First<T> {{ func echo(value: T) -> T }}
pub interface Second<T> {{ func echo(value: T) -> T }}
impl<T> First<T> {{ pub func echo(value: T) -> T {{ value }} }}
impl<T> Second<T> {{ pub func echo(value: T) -> T {{ value }} }}
type Item<U> implements First<U>, Second<U> {{ marker: U }}
impl Item<U> {{ use {selector}.echo }}
func main() -> Int {{ Item {{ marker: 0 }}.echo(42) }}
"#
            ),
            42,
        );
    }
    assert_result(
        r#"
pub interface Base<T> {
    pub func echo(value: T) -> T
}
impl<T> Base<T> { pub func echo(value: T) -> T { value } }
pub interface Left<T> implements Base<T> {}
pub interface Right<T> implements Base<T> {}
type Item implements Right<Int>, Left<Int> {}
func main() -> Int { Item {}.echo(42) }
"#,
        42,
    );
}

#[test]
fn malformed_or_misleading_default_selections_are_rejected() {
    for source in [
        format!("{DEFAULTS}\ntype Item implements First {{}}\nimpl Item {{ use Second.value }}"),
        format!("{DEFAULTS}\ntype Item implements First {{}}\nimpl Item {{ use First.missing }}"),
        format!("{DEFAULTS}\ntype Item implements First, Second {{}}\nimpl Item {{ use First.value\nuse Second.value }}"),
        format!("{DEFAULTS}\ntype Item implements First {{}}\nimpl Item {{ use First.value\nfunc value() -> Int {{ 42 }} }}"),
        "pub interface Required { func value() -> Int }\ntype Item implements Required {}\nimpl Item { use Required.value }".to_owned(),
        "pub interface Hidden {}\nimpl Hidden { func value() -> Int { 42 } }\ntype Item implements Hidden {}\nimpl Item { use Hidden.value }".to_owned(),
        "impl Missing { use First.value }".to_owned(),
        format!("{DEFAULTS}\ntype Item implements First {{}}\nimpl Item {{ use First.value\nuse First.value }}"),
        "pub interface First<T> {}\nimpl<T> First<T> { pub func value() -> Int { 42 } }\ntype Item<T> implements First<T> {}\nimpl<> Item<Int> { use First<Int>.value }".to_owned(),
        "pub interface First<T> {}\nimpl<T> First<T> { pub func value() -> Int { 42 } }\ntype Item<T> implements First<T> {}\nimpl Item<T & Copy> { use First<T>.value }".to_owned(),
        "pub interface First<T> {}\nimpl<T> First<T> { pub func value() -> Int { 42 } }\ntype Item implements First<Int>, First<String> {}\nimpl Item { use First.value }".to_owned(),
    ] {
        assert!(foster::compile(&source).is_err(), "{source}");
    }
    for source in [
        "use First.value",
        "type Item { use First.value }",
        "impl Item { use First.value() }",
        "impl Item { use First }",
    ] {
        assert!(foster::parse(source).is_err(), "{source}");
    }
}

#[test]
fn enums_can_select_defaults_independently_of_interface_order() {
    for interfaces in ["First, Second", "Second, First"] {
        assert_result(
            &format!(
                "{DEFAULTS}\nenum Choice = One | Two implements {interfaces}\nimpl Choice {{ use Second.value }}\nfunc main() -> Int {{ Choice.One.value() }}"
            ),
            2,
        );
    }
}

#[test]
fn import_aliases_preserve_default_lexical_scope() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/default_selection_modules");
    assert_eq!(
        foster::run_package(path).unwrap(),
        foster::vm::Value::Integer(42)
    );
}

#[test]
fn transparent_aliases_keep_interface_arguments_and_default_identity() {
    assert_result(
        r#"
pub interface First<T> {
    pub func echo(value: T) -> T
}
pub interface Second<T> {
    pub func echo(value: T) -> T
}
impl<T> First<T> { pub func echo(value: T) -> T { value } }
impl<T> Second<T> { pub func echo(value: T) -> T { value } }
type Preferred<T> = First<T>
type Item implements Preferred<Int>, Second<Int> {}
impl Item { use Preferred<Int>.echo }
func main() -> Int { Item {}.echo(42) }
"#,
        42,
    );
}

#[test]
fn generic_required_operations_dispatch_to_the_selection() {
    assert_result(
        r#"
pub interface First<T> { func tag() -> Int }
pub interface Second<T> { func tag() -> Int }
impl<T> First<T> { pub func tag() -> Int { 1 } }
impl<T> Second<T> { pub func tag() -> Int { 42 } }
type Item<T> implements First<T>, Second<T> { marker: T }
impl Item<T> { use Second<T>.tag }
func first(item: &First<Int>) -> Int { item.tag() }
func second(item: &Second<Int>) -> Int { item.tag() }
func main() -> Int {
let item = Item { marker: 0 }
assert(first(item) == 42)
assert(second(item) == 42)
item.tag()
}
"#,
        42,
    );
}

#[test]
fn explicit_generic_provider_disambiguates_inherited_instantiations() {
    assert_result(
        r#"
pub interface First<T> {
    pub func value() -> Int
}
impl<T> First<T> { pub func value() -> Int { 42 } }
type Item implements First<Int>, First<String> {}
impl Item { use First<Int>.value }
func main() -> Int { Item {}.value() }
"#,
        42,
    );
}

#[test]
fn local_overrides_and_selections_allow_renamed_owner_parameters() {
    assert_result(
        r#"
pub interface Provider<T> { func tag(value: T) -> Int }
impl<T> Provider<T> { pub func tag(value: T) -> Int { 1 } }
type Item<T> implements Provider<T> { marker: T }
impl Item<U> { func tag(value: U) -> Int { 42 } }
func main() -> Int { Item { marker: 0 }.tag(1) }
"#,
        42,
    );
    assert_result(
        r#"
pub interface First<T> { func tag(value: T) -> Int }
pub interface Second<T> { func tag(value: T) -> Int }
impl<T> First<T> { pub func tag(value: T) -> Int { 1 } }
impl<T> Second<T> { pub func tag(value: T) -> Int { 42 } }
type Item<T> implements First<T>, Second<T> { marker: T }
impl Item<U> { use Second<U>.tag }
func main() -> Int { Item { marker: 0 }.tag(1) }
"#,
        42,
    );
}
