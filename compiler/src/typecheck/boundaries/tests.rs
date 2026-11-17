use crate::error::FosterError;

fn rejected(source: &str) -> FosterError {
    match crate::compile(source) {
        Err(error) => error,
        Ok(_) => panic!("expected rejection for:\n{source}"),
    }
}

const CELL: &str = r#"
type Cell { value: Int }
func replace(owner: &Cell, next: Int) -> () [reshape owner] {
    owner = Cell { value: next }
}
"#;

#[test]
fn interface_conversion_cannot_hide_stronger_implementation_effects() {
    let source = r#"
interface Edit { func change() -> () [mut self] }
pub type Cell { value: Int }
impl Cell { pub func change() -> () [reshape self] { self = Cell { value: 42 } } }
func invoke(item: &Edit) -> () [mut item] { item.change() }
func main() -> Int { let item = Cell { value: 1 }
    invoke(item)
    item.value }
"#;
    let error = rejected(source);
    assert!(
        error.message.contains("incompatible implementation"),
        "{error:#?}"
    );
    let notes = error.notes.join("\n");
    assert!(
        notes.contains("requires `reshape` access to `self`"),
        "{error:#?}"
    );
    assert!(
        notes.contains("interface contract grants `mut`"),
        "{error:#?}"
    );
    crate::compile(&source.replace(
        "[reshape self] { self = Cell { value: 42 } }",
        "[mut self] { self.value = 42 }",
    ))
    .unwrap();
}

#[test]
fn callable_erasure_checks_permissions_after_parameter_renaming() {
    let source = format!(
        "{CELL}\ntype Action = func(&[slot] Cell, Int) -> () [mut slot]\nfunc erase(action: Action) -> Action {{ action }}\nfunc main() -> Int {{ let action = erase(replace)\n42 }}"
    );
    let error = rejected(&source);
    assert!(
        error.message.contains("callable contract is incompatible"),
        "{error:#?}"
    );
    assert!(
        error.notes.iter().any(
            |n| n.contains("requires `reshape` access to `slot`") && n.contains("grants `mut`")
        ),
        "{error:#?}"
    );
    crate::compile(&source.replace("[mut slot]", "[reshape slot]")).unwrap();
}

#[test]
fn partial_application_keeps_captured_authority_and_call_site_explanation() {
    let source = format!(
        "{CELL}\nfunc restricted(owner: &Cell) -> () [mut owner] {{ let action = replace(& owner, _)\naction(42) }}\nfunc main() -> Int {{ 42 }}"
    );
    let error = rejected(&source);
    assert!(error.message.contains("undeclared effect"), "{error:#?}");
    assert!(
        error
            .notes
            .iter()
            .any(|n| n.contains("requires `reshape` access to `owner`")
                && n.contains("grants `mut`")),
        "{error:#?}"
    );
    assert!(
        error
            .labels
            .iter()
            .any(|l| l.message.contains("This call requires")),
        "{error:#?}"
    );
    crate::compile(&source.replace(
        "restricted(owner: &Cell) -> () [mut owner]",
        "restricted(owner: &Cell) -> () [reshape owner]",
    ))
    .unwrap();
}

#[test]
fn reborrowing_keeps_the_original_permission_path() {
    let source = format!(
        "{CELL}\nfunc restricted(owner: &Cell) -> () [mut owner] {{ let first = & owner\nlet second = & first\nreplace(second, 42) }}\nfunc main() -> Int {{ 42 }}"
    );
    let error = rejected(&source);
    assert!(error.message.contains("reshape owner"), "{error:#?}");
    assert!(
        error
            .notes
            .iter()
            .any(|n| n.contains("enclosing contract grants `mut` access to `owner`")),
        "{error:#?}"
    );
    crate::compile(&source.replace(
        "restricted(owner: &Cell) -> () [mut owner]",
        "restricted(owner: &Cell) -> () [reshape owner]",
    ))
    .unwrap();
}

#[test]
fn partial_application_and_reborrowing_cannot_drop_loans() {
    for setup in [
        "let alias = & item\nlet selected = & alias[0]\nitem.push(9)\nselected",
        "let action = inspect(& item[0], _)\nitem.push(9)\naction(0)",
    ] {
        let source = format!(
            "import core.list\nfunc inspect(item: &Int, offset: Int) -> Int {{ item + offset }}\nfunc main() -> Int {{ let item = [42]\n{setup} }}"
        );
        let error = rejected(&source);
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error:#?}");
        assert!(
            error.labels.len() >= 2,
            "origin, invalidation and use must remain explained: {error:#?}"
        );
        crate::compile(&source.replace("item.push(9)", "()")).unwrap();
    }
}

#[test]
fn partial_container_borrow_keeps_authority_to_reshape_its_elements() {
    let source = r#"
import core.list
func count(items: &List<Int>, offset: Int) -> Int { items.length() + offset }
func main() -> Int {
    let items = [1]
    let action = count(& items, _)
    items.push(2)
    action(40)
}
"#;
    let checked = crate::compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&checked, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
}

#[test]
fn erased_captures_and_interface_views_keep_their_original_loans() {
    let sources = [
        r#"
import core.list
func erase(action: func() -> Int) -> func() -> Int { action }
func main() -> Int {
    let item = [42]
    let selected = & item[0]
    let action = erase([& selected] () -> selected)
    item.push(9)
    action()
}
"#,
        r#"
interface Inspect { func get() -> Int [read self] }
pub type Cell { value: Int, text: String }
impl Cell { pub func get() -> Int [read self] { self.value } }
func view(item: &Inspect) -> &[item] Inspect { & item }
func main() -> Int {
    let item = Cell { value: 42, text: "old" }
    let selected = view(item)
    item = Cell { value: 9, text: "new" }
    selected.get()
}
"#,
    ];
    for source in sources {
        let error = rejected(source);
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error:#?}");
        assert!(error.labels.len() >= 2, "{error:#?}");
        crate::compile(
            &source
                .replace("item.push(9)", "()")
                .replace("item = Cell { value: 9, text: \"new\" }", "()"),
        )
        .unwrap();
    }
}

#[test]
fn nested_callable_result_origins_cannot_be_relabelled_by_erasure() {
    use super::super::{Checker, Ty};
    let checked = crate::compile("type Box<T> { value: T }\nfunc main() -> Int { 42 }").unwrap();
    let record = checked
        .hir
        .records
        .iter()
        .find(|(_, r)| r.name == "Box")
        .unwrap()
        .0;
    let function = checked
        .hir
        .functions
        .iter()
        .find(|(_, f)| f.name == "main")
        .unwrap()
        .0;
    let checker = Checker::new(&checked.hir);
    let reference = |name: &str| Ty::Reference(name.into(), Box::new(Ty::Int));
    let callback = |result: &str| {
        Ty::Function(
            vec![reference("left"), reference("right")],
            Box::new(Ty::Record(record, vec![reference(result)])),
        )
    };
    // Check the normalized boundary contracts before caller argument groups
    // could merge. The same check must run through borrowed/container views.
    for shell in 0..8 {
        let wrap = |ty| match shell {
            0 => ty,
            1 => Ty::Reference("callable".into(), Box::new(ty)),
            2 => Ty::Record(record, vec![ty]),
            3 => Ty::RawList(Box::new(ty)),
            4 => Ty::Sequence(Box::new(ty)),
            5 => Ty::Remote(Box::new(ty)),
            6 => Ty::Future(Box::new(ty)),
            _ => Ty::Record(
                record,
                vec![Ty::Future(Box::new(Ty::RawList(Box::new(ty))))],
            ),
        };
        let expected = wrap(callback("left"));
        let actual = wrap(callback("right"));
        let error = checker
            .check_callable_result_origins(&expected, &actual, function)
            .unwrap_err();
        assert!(
            error.message.contains("result provenance is incompatible"),
            "{error:#?}"
        );
        assert!(error.notes.iter().any(|n| n.contains("origin dependency")));
        checker
            .check_callable_result_origins(&actual, &actual, function)
            .unwrap();
        // Nested callback inputs reverse the boundary direction; wrapping a
        // callback in storage must not bypass that contravariant check either.
        let takes = |ty| Ty::Function(vec![ty], Box::new(Ty::Int));
        checker
            .check_callable_result_origins(&takes(expected), &takes(actual.clone()), function)
            .unwrap_err();
        checker
            .check_callable_result_origins(&takes(actual.clone()), &takes(actual), function)
            .unwrap();
    }
}

#[test]
fn broad_published_bounds_remain_valid_and_aliases_keep_authority() {
    let source = format!(
        "{CELL}\nfunc broad(owner: &Cell) -> () [reshape owner] {{ owner.value = 42 }}\nfunc alias(owner: &Cell) -> &[owner] Cell {{ & owner }}\nfunc permitted(owner: &Cell) -> () [reshape owner] {{ broad(alias(owner)) }}\nfunc main() -> Int {{ let item = Cell {{ value: 0 }}\npermitted(item)\nitem.value }}"
    );
    let checked = crate::compile(&source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&checked, crate::vm::CompileOptions { optimize }).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
}
