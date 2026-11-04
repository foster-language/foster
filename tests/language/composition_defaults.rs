fn run(source: &str) -> String {
    let compilation = foster::compile(source).unwrap();
    foster::vm::run(&compilation).unwrap().to_string()
}

#[test]
fn rightmost_defaults_and_local_implementations_win() {
    assert_eq!(
        run(include_str!("../fixtures/programs/ordered_composition.fos")),
        "42"
    );
}

#[test]
fn concrete_composition_and_conflicting_interface_results_are_rejected() {
    for source in [
        "type A { pub value: Int } type B { pub value: String } interface C implements A, B {} func main() {}",
        "pub interface A {} pub interface B {} impl A { pub func value() -> Int { 1 } } impl B { pub func value() -> String { \"bad\" } } type C implements A, B {} func main() { C {}.value() }",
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
            "../fixtures/programs/ordered_generic_defaults.fos"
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
        let source = format!(
            r#"
pub interface A {{ func value() -> Int [read self] }}
pub interface B {{ func value() -> Int [read self]
func write(value: &Int) -> () [mut self] }}
impl A {{ pub func action(value: &Int) -> Int [read self, read value] {{ self.value() + value }} }}
impl B {{ {implementation} }}
type C implements A, B {{ value: Int }}
impl C {{ func value() -> Int {{ self.value }}
func write(value: &Int) -> () {{ self.value = value }} }}
func main() {{ C {{ value: 1 }}.action(2) }}
"#
        );
        let error = foster::compile(&source).unwrap_err().to_string();
        assert!(error.contains("incompatible"), "{error}");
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
impl C { func value() -> Int { self.value } }
func main() -> Int { C { value: 42 }.get() }
"#),
        "42"
    );
}
