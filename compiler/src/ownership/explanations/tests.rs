use crate::error::FosterError;

fn rejected(source: &str) -> FosterError {
    let error = match crate::compile(source) {
        Err(error) => error,
        Ok(_) => panic!("expected a borrow invalidation for:\n{source}"),
    };
    assert_eq!(error.code.as_deref(), Some("E0401"), "{error:?}");
    error
}

const CHAIN: &str = r#"
import core.list

func rebuild(items: List<Int>) -> () { items.clear() }
func refresh(fleet: List<Int>) -> () { rebuild(fleet) }
func main() -> Int {
    let values = [10, 20]
    let selected = ref values[0]
    refresh(values)
    selected
}
"#;

#[test]
fn explains_inferred_effects_through_renamed_arguments() {
    let error = rejected(CHAIN);
    let notes = error.notes.join("\n");
    for expected in [
        "Call to `main::refresh` applies its inferred effect `[reshape fleet.items]` to `values.items`",
        "`main::refresh` requires `[reshape fleet.items]` because it calls `main::rebuild`",
        "`main::rebuild` requires `[reshape items.items]` because it calls `core.list::List.clear`",
        "contract. Callers must respect",
        "even if this execution would not reallocate",
    ] {
        assert!(notes.contains(expected), "missing {expected}: {error:#?}");
    }
    for call in ["rebuild(fleet)", "items.clear()"] {
        let start = CHAIN.find(call).unwrap();
        assert!(
            error
                .labels
                .iter()
                .any(|label| label.range == (start..start + call.len()))
        );
    }
    assert!(error.help.as_deref().unwrap().contains("reacquire"));
}

#[test]
fn terminal_rendering_preserves_the_whole_explanation() {
    let error = rejected(CHAIN);
    let diagnostic = crate::diagnostic::Diagnostic::from_source_error(CHAIN, &error);
    let mut output = Vec::new();
    crate::diagnostic::write(&mut output, "main.fos", CHAIN, &diagnostic).unwrap();
    let output = String::from_utf8(output).unwrap();
    for expected in [
        "E0401",
        "main::refresh",
        "main::rebuild",
        "List.clear",
        "reacquire",
    ] {
        assert!(output.contains(expected), "missing {expected}: {output}");
    }
}

#[test]
fn explicit_bounds_explain_the_contract_without_guessing_from_the_body() {
    let source = CHAIN.replace(
        "func refresh(fleet: List<Int>) -> () { rebuild(fleet) }",
        "func refresh(fleet: List<Int>) -> () [reshape fleet.items] {}",
    );
    let error = rejected(&source);
    let notes = error.notes.join("\n");
    assert!(
        notes.contains("declared effect `[reshape fleet.items]`"),
        "{error:#?}"
    );
    assert!(notes.contains("declared contract"), "{error:#?}");
    assert!(!notes.contains("main::rebuild"), "{error:#?}");
    assert_eq!(error.labels.len(), 3);
}

#[test]
fn follows_only_the_affected_field_and_handles_a_borrowed_alias() {
    let source = r#"
import core.list

type Fleet = { left: List<Int>, right: List<Int> }
func other(items: List<Int>) -> () { items.push(99) }
func rebuild(items: List<Int>) -> () { items.clear() }
func refresh(fleet: Fleet) -> () {
    other(fleet.right)
    let alias = ref fleet.left
    rebuild(alias)
}
func main() -> Int {
    let fleet = Fleet { left: [10], right: [20] }
    let selected = ref fleet.left[0]
    refresh(fleet)
    selected
}
"#;
    let error = rejected(source);
    let notes = error.notes.join("\n");
    assert!(notes.contains("reshape fleet.left.items"), "{error:#?}");
    assert!(notes.contains("main::rebuild"), "{error:#?}");
    assert!(!notes.contains("main::other"), "{error:#?}");
}

#[test]
fn recursive_effects_find_a_non_recursive_cause() {
    let source = CHAIN.replace(
        "func rebuild(items: List<Int>) -> () { items.clear() }",
        "func rebuild(items: List<Int>) -> () { refresh(items)\nitems.clear() }",
    );
    let error = rejected(&source);
    let notes = error.notes.join("\n");
    assert!(notes.contains("List.clear"), "{error:#?}");
    assert!(error.notes.len() < 10, "{error:#?}");
    assert!(!notes.contains("unavailable"), "{error:#?}");
    assert_eq!(error, rejected(&source));
}

#[test]
fn long_explanations_keep_a_useful_prefix_and_report_truncation() {
    let mut source = String::from("import core.list\n");
    for index in 0..12 {
        source.push_str(&format!(
            "func step{index}(items: List<Int>) -> () {{ step{}(items) }}\n",
            index + 1
        ));
    }
    source.push_str("func step12(items: List<Int>) -> () { items.clear() }\n");
    source.push_str("func main() -> Int {\nlet values = [10]\nlet selected = ref values[0]\nstep0(values)\nselected\n}");
    let error = rejected(&source);
    let notes = error.notes.join("\n");
    assert!(notes.contains("main::step0"), "{error:#?}");
    assert!(notes.contains("main::step7"), "{error:#?}");
    assert!(!notes.contains("main::step8"), "{error:#?}");
    assert!(notes.contains("Further calls are omitted"), "{error:#?}");
    assert!(error.notes.len() <= 10, "{error:#?}");
}

#[test]
fn explains_implicit_receiver_replacement() {
    let source = r#"
type Item = { values: List<Int> }
impl Item {
    func reset() -> () { self = Item { values: [42] } }
}
func refresh(item: Item) -> () { item.reset() }
func main() -> Int {
    let item = Item { values: [10] }
    let selected = ref item.values[0]
    refresh(item)
    selected
}
"#;
    let error = rejected(source);
    let notes = error.notes.join("\n");
    assert!(notes.contains("main::Item.reset"), "{error:#?}");
    assert!(
        notes.contains("infers `[reshape self]` because its body replaces `self`"),
        "{error:#?}"
    );
}

#[test]
fn indirect_methods_explain_the_required_contract() {
    let source = r#"
type Reset = { func reset() -> () [reshape self] }
type Item = { values: List<Int> }
impl Item { func reset() -> () { self = Item { values: [42] } } }
func refresh(item: Reset) -> () { item.reset() }
func main() -> Int {
    let item = Item { values: [10] }
    let selected = ref item.values[0]
    refresh(item)
    selected
}
"#;
    let error = rejected(source);
    let notes = error.notes.join("\n");
    assert!(
        notes.contains("required effect `[reshape self]`"),
        "{error:#?}"
    );
    assert!(
        notes.contains("no single implementation is assumed"),
        "{error:#?}"
    );
    assert!(!notes.contains("main::Item.reset"), "{error:#?}");
}

#[test]
fn consuming_a_captured_owner_explains_the_move_and_how_to_keep_it_alive() {
    let source = r#"
func main() -> Int {
    let values = [10]
    let selected = ref values[0]
    let callback = [ref selected] () -> selected
    let taken = move values
    callback() + taken.length
}
"#;
    let error = rejected(source);
    assert!(
        error.message.contains("moving or destroying its owner"),
        "{error:#?}"
    );
    assert!(
        error
            .notes
            .iter()
            .any(|note| note.contains("does not keep that owner alive")),
        "{error:#?}"
    );
    assert!(
        error
            .help
            .as_deref()
            .unwrap()
            .contains("before transferring"),
        "{error:#?}"
    );
}

#[test]
fn replacing_a_captured_origin_explains_why_the_old_reference_cannot_retarget() {
    let source = r#"
func main() -> Int {
    let values = [10]
    let selected = ref values[0]
    let callback = [ref selected] () -> selected
    values = [20]
    callback()
}
"#;
    let error = rejected(source);
    assert!(
        error.message.contains("replacement of its origin"),
        "{error:#?}"
    );
    assert!(
        error
            .notes
            .iter()
            .any(|note| note.contains("does not silently retarget")),
        "{error:#?}"
    );
}

#[test]
fn cross_module_causes_do_not_label_foreign_byte_offsets() {
    let source = CHAIN
        .replace("rebuild(fleet)", "helper::rebuild(fleet)")
        .replace(
            "func rebuild(items: List<Int>) -> () { items.clear() }",
            "import helper",
        );
    let helper = "// An implementation in a different source module.\nimport core.list\npub func rebuild(items: List<Int>) -> () { items.clear() }";
    let mut package =
        crate::package::Package::from_program_with_core("helper", crate::parse(helper).unwrap())
            .unwrap();
    package.modules.insert(
        "main".into(),
        crate::package::Module {
            name: "main".into(),
            source_path: None,
            program: Some(crate::parse(&source).unwrap()),
            source: Some(source.clone()),
            origin: crate::package::ModuleOrigin::Input,
        },
    );
    let error = crate::compiler::check(package).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E0401"), "{error:#?}");
    let notes = error.notes.join("\n");
    assert!(notes.contains("helper::rebuild"), "{error:#?}");
    assert!(notes.contains("List.clear"), "{error:#?}");
    assert_eq!(error.labels.len(), 4, "{error:#?}");
    assert_eq!(
        &source[error.labels[3].range.clone()],
        "helper::rebuild(fleet)"
    );
}

#[test]
fn follows_every_parameter_exposing_the_same_storage_group() {
    let source = r#"
import core.list

func rebuild(owner: List<Int>, view: ref[owner] List<Int>) -> () { view.clear() }
func refresh(fleet: List<Int>) -> () { rebuild(fleet, ref fleet) }
func main() -> Int {
    let values = [10, 20]
    let selected = ref values[0]
    refresh(values)
    selected
}
"#;
    let error = rejected(source);
    let notes = error.notes.join("\n");
    assert!(notes.contains("main::rebuild"), "{error:#?}");
    assert!(notes.contains("[reshape owner.items]"), "{error:#?}");
    assert!(notes.contains("List.clear"), "{error:#?}");
    assert!(!notes.contains("No more body details"), "{error:#?}");
}
