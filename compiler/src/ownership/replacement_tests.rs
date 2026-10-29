const DEFINITIONS: &str = r#"
type Reset = { pub func reset() -> () [reshape self] }
type Nested = { value: Int }
type Item = & Reset & { value: Int, nested: Nested }
impl Item {
    func reset() -> () EFFECTS {
        self = Item { value: 42, nested: Nested { value: 43 } }
    }
    func increment() -> () [mut self.value] { self.value = self.value + 1 }
}
func generic<T & Reset>(item: T) -> () { item.reset() }
func update(item: Reset) -> () { generic(item) }
func forward(item: Reset) -> () { update(item) }
func related(owner: Reset, view: ref[owner] Reset) -> () { view.reset() }
"#;

fn source(body: &str, effects: &str) -> String {
    format!(
        "{}\nfunc main() -> Int {{\nlet item = Item {{ value: 10, nested: Nested {{ value: 11 }} }}\n{body}\n}}",
        DEFINITIONS.replace("EFFECTS", effects)
    )
}

fn reject(source: &str) -> crate::error::FosterError {
    let error = match crate::compile(source) {
        Err(error) => error,
        Ok(_) => panic!("expected an invalidated loan:\n{source}"),
    };
    assert_eq!(error.code.as_deref(), Some("E0401"), "{error:#?}\n{source}");
    assert!(
        error
            .notes
            .iter()
            .any(|note| note.contains("structural change")),
        "{error:#?}"
    );
    error
}

fn accept(source: &str) {
    crate::compile(source).unwrap_or_else(|error| panic!("{error:#?}\n{source}"));
}

#[test]
fn whole_receiver_replacement_invalidates_named_fields_and_direct_root_loans() {
    for effects in ["", "[reshape self]"] {
        for (borrow, use_value) in [
            ("item", "selected.value"),
            ("item.value", "selected"),
            ("item.nested.value", "selected"),
        ] {
            for call in [
                "item.reset()",
                "generic(item)",
                "update(item)",
                "forward(item)",
                "let alias = ref item\nupdate(alias)",
                "related(item, ref item)",
                "let change = [ref item] () -> item.reset()\nchange()",
                "let change = branch true { _ -> { let view = ref item\n[move view] () -> view.reset() } }\nchange()",
                "let action = update\naction(item)",
                "let action = (value: Item) -> value.reset()\naction(item)",
            ] {
                reject(&source(
                    &format!("let selected = ref {borrow}\n{call}\n{use_value}"),
                    effects,
                ));
            }
        }
    }
}

#[test]
fn named_field_invalidation_preserves_the_effect_explanation() {
    let error = reject(&source(
        "let selected = ref item.value\nforward(item)\nselected",
        "",
    ));
    let notes = error.notes.join("\n");
    assert!(notes.contains("main::forward"), "{error:#?}");
    assert!(notes.contains("[reshape item]"), "{error:#?}");
    assert!(
        notes.contains("required contract") || notes.contains("no single implementation"),
        "{error:#?}"
    );
}

#[test]
fn closures_and_aggregates_cannot_keep_replaced_named_fields_alive() {
    for (binding, use_value) in [
        ("let saved = [ref selected] () -> selected", "saved()"),
        (
            "let saved = Saved { field: ref selected }",
            "saved.field.copy()",
        ),
    ] {
        let definitions = "type Saved<T> = { field: T }\n";
        reject(&format!(
            "{definitions}{}",
            source(
                &format!("let selected = ref item.value\n{binding}\nupdate(item)\n{use_value}"),
                ""
            )
        ));
    }
}

#[test]
fn replacement_allows_last_use_reacquisition_and_current_parameter_access() {
    for body in [
        "let selected = ref item.value\nlet previous = selected.copy()\nupdate(item)\nprevious + item.value",
        "update(item)\nlet selected = ref item.value\nselected",
        "let selected = ref item.value\nselected\nitem.reset()\nlet selected_again = ref item.nested.value\nselected_again",
    ] {
        accept(&source(body, ""));
    }
    accept(&format!(
        "{}\nfunc twice(item: Item) -> Int {{ item.reset()\nitem.reset()\nitem.value }}\nfunc main() -> Int {{ twice(Item {{ value: 1, nested: Nested {{ value: 2 }} }}) }}",
        DEFINITIONS.replace("EFFECTS", "")
    ));
}

#[test]
fn nested_record_replacement_invalidates_its_field_borrows() {
    for effects in ["", "[reshape self.child]", "[reshape self]"] {
        for destructor in ["", "impl Child { func deinit() -> () { () } }"] {
            for call in [
                "owner.replace()",
                "forward(owner)",
                "let alias = ref owner\nalias.replace()",
                "let action = [ref owner] () -> owner.replace()\naction()",
                "replace_child(owner.child)",
            ] {
                reject(&format!(
                    r#"
type Child = {{ value: Int, func replace() -> () [reshape self] }}
{destructor}
type Owner = {{ child: Child, sibling: Int }}
impl Owner {{ func replace() -> () {effects} {{ self.child = Child {{ value: 42 }} }} }}
impl Child {{ func replace() -> () {{ self = Child {{ value: 42 }} }} }}
func forward(owner: Owner) -> () {{ owner.replace() }}
func replace_child(child: Child) -> () {{ child.replace() }}
func main() -> Int {{
    let owner = Owner {{ child: Child {{ value: 1 }}, sibling: 7 }}
    let selected = ref owner.child.value
    {call}
    selected
}}
"#
                ));
            }
        }
    }
}

#[test]
fn nested_replacement_preserves_scalar_and_sibling_borrows() {
    accept(
        r#"
type Child = { value: Int }
type Owner = { child: Child, sibling: Int }
impl Owner {
    func replace() -> () { self.child = Child { value: 42 } }
    func increment() -> () [mut self.child.value] { self.child.value = self.child.value + 1 }
}
func main() -> Int {
    let owner = Owner { child: Child { value: 1 }, sibling: 7 }
    let selected = ref owner.child.value
    owner.increment()
    assert(selected == 2)
    owner.child.value = 3
    assert(selected == 3)
    let sibling = ref owner.sibling
    owner.replace()
    let current = ref owner.child.value
    sibling + current
}
"#,
    );
}

#[test]
fn direct_scalar_assignment_preserves_loans_and_updates_predicates() {
    accept(
        r#"
func replace(number: Int) -> Int {
    let selected = ref number
    number = 42
    selected
}
func main() -> Int {
    let number = 1
    let selected = ref number
    number = 42
    assert(selected == 42)
    let flag = false
    let selected_flag = ref flag
    flag = number == 42
    assert(selected_flag)
    replace(number)
}
"#,
    );
}

#[test]
fn nested_replacement_tracks_borrows_issued_through_aliases() {
    for aliases in [
        "let alias = ref owner",
        "let first = ref owner\nlet alias = ref first",
    ] {
        let source = format!(
            r#"
type Child = {{ value: Int }}
type Owner = {{ child: Child, sibling: Child }}
impl Owner {{ func replace() -> () {{ self.child = Child {{ value: 42 }} }} }}
func main() -> Int {{
    let owner = Owner {{ child: Child {{ value: 1 }}, sibling: Child {{ value: 7 }} }}
    {aliases}
    let selected = ref alias.child.value
    owner.replace()
    selected
}}
"#
        );
        reject(&source);
        accept(&source.replace("ref alias.child.value", "ref alias.sibling.value"));
    }
}

#[test]
fn explicit_scalar_mutation_does_not_authorize_record_replacement() {
    let source = r#"
type Child = { value: Int }
type Owner = { child: Child }
impl Owner { func replace() -> () [mut self] { self.child = Child { value: 42 } } }
func main() -> Int { 0 }
"#;
    let error = match crate::compile(source) {
        Err(error) => error,
        Ok(_) => panic!("record replacement requires a structural effect"),
    };
    assert!(error.message.contains("reshape self.child"), "{error:#?}");
}

#[test]
fn scalar_writes_forget_comparison_facts_through_aliases() {
    for mutation in ["i = j", "change(i, j)"] {
        let source = format!(
            r#"
type Item = {{ value: Int }}
impl Item {{ func reset() -> () [reshape self] {{ self = Item {{ value: 42 }} }} }}
func change(number: Int, next: Int) -> () {{ number = next }}
func inspect(i: Int, j: Int) -> Int {{
    let items = [Item {{ value: 1 }}, Item {{ value: 2 }}]
    let alias = ref i
    branch alias != j {{
        true -> {{
            let selected = ref items[j].value
            {mutation}
            items[alias].reset()
            selected
        }}
        false -> 0
    }}
}}
func main() -> Int {{ inspect(0, 1) }}
"#
        );
        reject(&source);
        accept(&source.replace(mutation, "let unrelated = 0\nunrelated = 1"));
    }
}

#[test]
fn ordinary_field_mutation_preserves_named_field_loans() {
    accept(&source(
        "let selected = ref item.value\nitem.increment()\nselected",
        "",
    ));
}

#[test]
fn projected_replacement_preserves_disjoint_siblings_through_aliases() {
    let definitions = DEFINITIONS.replace("EFFECTS", "");
    for alias in ["ref pair", "ref first"] {
        let source = format!(
            "{definitions}\ntype Pair = {{ left: Item, right: Item }}\nfunc main() -> Int {{\nlet pair = Pair {{ left: Item {{ value: 1, nested: Nested {{ value: 2 }} }}, right: Item {{ value: 3, nested: Nested {{ value: 4 }} }} }}\nlet first = ref pair\nlet alias = {alias}\nlet selected = ref pair.right.value\nalias.left.reset()\nselected\n}}"
        );
        accept(&source);
        reject(&source.replace("ref pair.right.value", "ref pair.left.value"));
    }
}

#[test]
fn reshaping_list_contents_preserves_references_to_the_container() {
    for operation in ["values.push(20)", "first.push(20)", "second.push(20)"] {
        accept(&format!(
            "func main() -> Int {{\nlet values = [10]\nlet first = ref values\nlet second = ref first\n{operation}\nfirst.length + second.length\n}}"
        ));
    }
}

#[test]
fn captured_child_reshapes_preserve_container_references_and_disjoint_fields() {
    for capture in ["ref values", "move values"] {
        let binding = if capture.starts_with("move") {
            "let owned = [10]\nlet values = ref owned"
        } else {
            "let values = [10]"
        };
        accept(&format!(
            "func main() -> Int {{\n{binding}\nlet append = [{capture}] (value: Int) -> values.push(value)\nappend(20)\nappend(30)\n0\n}}"
        ));
    }
    accept(
        r#"
func main() -> Int {
    let values = [1]
    let append = branch true {
        _ -> {
            let view = ref values
            [move view] (value: Int) -> view.push(value)
        }
    }
    append(2)
    append(3)
    values.length
}
"#,
    );
    let definitions = DEFINITIONS.replace("EFFECTS", "");
    for binding in [
        "let change = [ref pair] () -> pair.left.reset()",
        "let change = branch true { _ -> { let view = ref pair\n[move view] () -> view.left.reset() } }",
    ] {
        let source = format!(
            "{definitions}\ntype Pair = {{ left: Item, right: Item }}\nfunc main() -> Int {{\nlet pair = Pair {{ left: Item {{ value: 1, nested: Nested {{ value: 2 }} }}, right: Item {{ value: 3, nested: Nested {{ value: 4 }} }} }}\nlet selected = ref pair.right.value\n{binding}\nchange()\nselected\n}}"
        );
        accept(&source);
        reject(&source.replace("ref pair.right.value", "ref pair.left.value"));
    }
}

#[test]
fn reference_fields_preserve_the_projected_invalidation_path() {
    let definitions = DEFINITIONS.replace("EFFECTS", "");
    for receiver in ["view.target", "alias.target"] {
        let source = format!(
            "{definitions}\ntype Pair = {{ left: Item, right: Item }}\ntype View<T> = {{ target: T }}\nfunc main() -> Int {{\nlet pair = Pair {{ left: Item {{ value: 1, nested: Nested {{ value: 2 }} }}, right: Item {{ value: 3, nested: Nested {{ value: 4 }} }} }}\nlet view = View {{ target: ref pair }}\nlet alias = ref view\nlet selected = ref pair.right.value\n{receiver}.left.reset()\nselected\n}}"
        );
        accept(&source);
        reject(&source.replace("ref pair.right.value", "ref pair.left.value"));
    }
}

#[test]
fn projected_replacement_preserves_distinct_constant_indices_through_an_alias() {
    let definitions = DEFINITIONS.replace("EFFECTS", "");
    let source = format!(
        "{definitions}\nfunc main() -> Int {{\nlet items = [Item {{ value: 1, nested: Nested {{ value: 2 }} }}, Item {{ value: 3, nested: Nested {{ value: 4 }} }}]\nlet alias = ref items\nlet selected = ref items[1].value\nalias[0].reset()\nselected\n}}"
    );
    accept(&source);
    reject(&source.replace("ref items[1].value", "ref items[0].value"));
}

#[test]
fn conditional_replacement_keeps_only_the_unaffected_paths_valid() {
    let definitions = DEFINITIONS.replace("EFFECTS", "");
    let source = format!(
        "{definitions}\nfunc choose(flag: Bool) -> Int {{\nlet item = Item {{ value: 10, nested: Nested {{ value: 11 }} }}\nlet selected = ref item.value\nif flag update(item)\nbranch flag {{ true -> item.value\nfalse -> selected }}\n}}\nfunc main() -> Int {{ choose(true) + choose(false) }}"
    );
    accept(&source);
    reject(&source.replace(
        "branch flag { true -> item.value\nfalse -> selected }",
        "selected",
    ));
}

#[test]
fn disjointness_must_cover_every_possible_alias_target() {
    for (left, right, valid) in [("i", "j", false), ("j", "i", false), ("i", "i", true)] {
        let source = format!(
            r#"
type Item = {{ value: Int }}
impl Item {{ func reset() -> () [reshape self] {{ self = Item {{ value: 42 }} }} }}
func choose(flag: Bool, i: Int, j: Int) -> Int {{
    let items = [Item {{ value: 1 }}, Item {{ value: 2 }}]
    let alias = branch flag {{ true -> ref items[{left}]
        false -> ref items[{right}] }}
    let selected = ref items[j].value
    branch i != j {{
        true -> {{ alias.reset()
            selected }}
        false -> 0
    }}
}}
func main() -> Int {{ choose(false, 0, 1) }}
"#
        );
        if valid {
            accept(&source);
        } else {
            reject(&source);
        }
    }
}

#[test]
fn captured_opaque_results_retain_their_conservative_owner_footprint() {
    reject(
        r#"
type Item = { value: Int }
impl Item { func reset() -> () [reshape self] { self = Item { value: 42 } } }
type Pair = { left: Item }
type Outer = { pair: Pair }
impl Outer { func view() -> ref[self] Pair { ref self.pair } }
func main() -> Int {
    let outer = Outer { pair: Pair { left: Item { value: 1 } } }
    let selected = ref outer.pair.left.value
    let view = outer.view()
    let change = [move view] () -> view.left.reset()
    change()
    selected
}
"#,
    );
}

#[test]
fn captured_storage_groups_cannot_be_shadowed_by_parameters() {
    let definitions = "type Root = { value: Int, func reset() -> () [reshape self] }\nimpl Root { func reset() -> () [reshape self] { self = Root { value: 42 } } }\n";
    for mode in ["ref", "move"] {
        let source = format!(
            "{definitions}
func change(owner: Root, other: Root) -> () {{
    let alias = ref owner
    let action = [{mode} alias] (owner: Root) -> alias.reset()
    action(other)
}}
func main() -> Int {{ 0 }}"
        );
        let error = match crate::compile(&source) {
            Err(error) => error,
            Ok(_) => panic!("the captured group must not be rebound"),
        };
        assert!(
            error.message.contains("shadows the storage group"),
            "{error:#?}"
        );
        assert!(
            error
                .help
                .as_deref()
                .is_some_and(|help| help.contains("rename the parameter")),
            "{error:#?}"
        );
        accept(&source.replace("(owner: Root) ->", "(item: Root) ->"));
    }
}

#[test]
fn callback_free_groups_apply_to_the_owner_even_when_an_argument_shares_it() {
    let source = r#"
type Item = { value: Int }
type Root = { value: Int, child: Item }
func inspect(owner: Root, child: ref[owner] Item, action: func(ref[owner] Item) -> () [reshape owner]) -> Int {
    let selected = ref owner.value
    action(child)
    selected
}
func main() -> Int { 0 }
"#;
    reject(source);
    accept(&source.replace(
        "action(child)\n    selected",
        "selected\n    action(child)\n    owner.value",
    ));
}

#[test]
fn alias_projection_cycles_widen_without_losing_possible_origins() {
    use super::{
        BasicBlock, Function, InvalidationKind, LoanDefinition, LoanId, MirPoint, Operation, Place,
        Program, ProvenanceState,
    };
    use crate::hir::{LocalId, Projection};
    use la_arena::RawIdx;
    use std::collections::{HashMap, HashSet};
    let alias = Place::local(LocalId::from_raw(RawIdx::from_u32(0)));
    let owner = Place::local(LocalId::from_raw(RawIdx::from_u32(1)));
    let mut projected = alias.clone();
    projected
        .projections
        .push(Projection::Field("child".into()));
    let function = Function {
        entry: 0,
        blocks: vec![BasicBlock::default()],
        result_provenance: Default::default(),
        loans: vec![projected, owner.clone()]
            .into_iter()
            .enumerate()
            .map(|(index, origin)| LoanDefinition {
                id: LoanId(index),
                origin,
                may_target_descendants: false,
                capture_groups: Default::default(),
                issued_at: MirPoint {
                    block: 0,
                    operation: 0,
                },
                parents: HashSet::from([LoanId(0), LoanId(1)]),
                span: 0..1,
            })
            .collect(),
    };
    let state = ProvenanceState {
        contents: HashMap::from([(alias.clone(), HashSet::from([LoanId(0), LoanId(1)]))]),
        ..Default::default()
    };
    let program = Program {
        reference_places: HashSet::from([alias.clone()]),
        ..Default::default()
    };
    let operation = Operation::Invalidate {
        place: alias,
        kind: InvalidationKind::Reshape,
        span: 0..1,
    };
    let places = super::regions::invalidation_places(
        &operation,
        &function,
        &state,
        &program.reference_places,
    );
    assert!(places.contains(&owner), "{places:?}");
    assert!(places.len() <= 8, "{places:?}");
}
