use foster::compile;

#[test]
fn ordinary_algorithms_support_borrowed_and_owned_iteration() {
    let source = include_str!("../fixtures/programs/interface_iterator_algorithms.fos");
    let compilation = compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap()
                .to_string(),
            "42"
        );
    }
}

#[test]
fn ordinary_borrowed_iterator_algorithms_retain_original_elements() {
    let source = r#"
import std.iter
import std.iter.filter
import std.iter.take
type Item { value: Int }
func main() -> Int {
    let values = [Item { value: 20 }, Item { value: 2 }]
    let cursor = filter::borrow_filter(values.iterator(), (item: &Item) -> item.value > 0)
    let references = iter::borrow_collect(take::borrow_take(move cursor, 2))
    let extended = (move references).append(&values[0])
    extended[2].value = 40
    extended[0].value + extended[1].value
}
"#;
    let compilation = compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap()
                .to_string(),
            "42"
        );
    }
    let invalid = source.replace(
        "    extended[2].value = 40",
        "    values.clear()\n    extended[2].value = 40",
    );
    let error = compile(&invalid)
        .err()
        .expect("appending reference elements must retain their source loans");
    assert_eq!(error.code.as_deref(), Some("E0401"), "{error:?}");
}

#[test]
fn reference_payload_assignment_updates_the_original_scalar() {
    let source = r#"
import core.option
import core.option.*

type Box { pub value: Int }
impl Box {
    func borrow() -> Option<&[self] Int> { Option.Some(& self.value) }
}
func main() -> Int {
    let owner = Box { value: 1 }
    branch owner.borrow() {
        Option.Some(value) -> { value = 42 }
        Option.None -> ()
    }
    owner.value
}
"#;
    let compilation = compile(source).unwrap();
    for optimize in [false, true] {
        let value =
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap();
        assert_eq!(value.to_string(), "42", "optimize={optimize}");
    }
}

#[test]
fn mutation_through_a_collection_borrow_requires_mutation_effects() {
    for subject in ["values.borrow(0)", "borrowed"] {
        let source = format!(
            r#"
import core.option
import core.option.*

import core.list
import core.list.*

type Item {{ pub value: Int }}
func inspect(values: &List<Item>) -> () [read values] {{
    let borrowed = values.borrow(0)
    branch {subject} {{
        Option.Some(item) -> {{ item.value = 42 }}
        Option.None -> ()
    }}
    ()
}}
func main() {{ inspect([Item {{ value: 1 }}]) }}
"#
        );
        let error = compile(&source).expect_err("read effect cannot mutate borrowed storage");
        assert!(error.message.contains("effect"), "{error:?}");
    }
}

#[test]
fn collection_borrows_cannot_survive_removal_or_escape_the_owner() {
    for constructor in [
        ":collection_update {
    let updated_collection = ListMap.empty()
    updated_collection.put(0, Item { value: 42 })
    move updated_collection
}",
        ":collection_update {
    let updated_collection = HashMap.empty((key: &Int) -> 0)
    updated_collection.put(0, Item { value: 42 })
    move updated_collection
}",
        "[Item { value: 42 }]",
    ] {
        for body in [
            "let borrowed = values.borrow(0)\nvalues.remove(0)\nbranch borrowed { Option.Some(item) -> item.value\nOption.None -> 0 }",
            "values.borrow(0)",
        ] {
            let source = format!(
                r#"
import core.option
import core.option.*

import core.list
import core.list.*

import std.collections.map
import std.collections.map.*

import std.collections.hash_map
import std.collections.hash_map.*

type Item {{ pub value: Int }}
func main() {{
    let values = {constructor}
    {body}
}}
"#
            );
            let error = compile(&source)
                .err()
                .unwrap_or_else(|| panic!("accepted invalid borrow: {source}"));
            assert!(
                matches!(error.code.as_deref(), Some("E0401" | "E0402")),
                "{error:?}"
            );
        }
    }
}

#[test]
fn collection_get_is_not_available() {
    let error = compile("func main() { [1].get(0) }").unwrap_err();
    assert!(error.message.contains("get"), "{error:?}");
}

#[test]
fn collection_borrow_can_forward_an_exposed_input_group() {
    let source = r#"
import core.option
import core.option.*

import core.list
import core.list.*

func selected(values: &List<Int>) -> Option<&[values] Int> {
    values.borrow(0)
}

func main() -> Int {
    let values = [42]
    branch selected(& values) {
        Option.Some(value) -> value
        Option.None -> 0
    }
}
"#;
    assert_eq!(foster::run(source).unwrap().to_string(), "42");
}

#[test]
fn consuming_receiver_cannot_return_a_reference_into_itself() {
    let source = r#"
type Box { value: Int }
impl Box {
    func invalid() -> &[self] Int [consume self] { & self.value }
}
func main() { Box { value: 42 }.invalid() }
"#;
    assert!(compile(source).is_err());
}

#[test]
fn collection_operations_transfer_noncopyable_elements() {
    let source = include_str!("../fixtures/programs/collection_transfer.fos");
    let compilation = compile(source).unwrap();
    for optimize in [false, true] {
        let result =
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap();
        assert_eq!(result.to_string(), "42");
    }
}

#[test]
fn copying_collection_methods_require_copy_even_for_empty_inputs() {
    for operation in [
        "copy_at(0)",
        "copy_first()",
        "copy_last()",
        "copy_slice(0, 0)",
        "copy_iterator()",
        "copy_filter((item: &Item) -> true)",
    ] {
        for values in ["[]", "[Item { value: 1 }]"] {
            let source = format!(
                "import core.list.List\ntype Item {{ value: Int }}\nfunc inspect(values: &List<Item>) {{ values.{operation} }}\nfunc main() {{ inspect({values}) }}"
            );
            assert!(
                compile(&source).is_err(),
                "accepted unavailable copying operation: {source}"
            );
        }
    }
}

#[test]
fn every_collection_copy_iterator_requires_copy_on_empty_storage() {
    for (module, ty, factory) in [
        ("map", "ListMap<Item, Int>", "ListMap.empty()"),
        (
            "hash_map",
            "HashMap<Int, Item>",
            "HashMap.empty((key: &Int) -> key)",
        ),
        ("set", "ListSet<Item>", "ListSet.empty()"),
        (
            "hash_set",
            "HashSet<Item>",
            "HashSet.empty((item: &Item) -> item.value)",
        ),
        ("stack", "ListStack<Item>", "ListStack.empty()"),
        ("queue", "ListQueue<Item>", "ListQueue.empty()"),
        ("deque", "ListDeque<Item>", "ListDeque.empty()"),
    ] {
        let name = ty.split('<').next().unwrap();
        let source = format!(
            "import std.collections.{module}.{name}\ntype Item {{ value: Int }}\nfunc inspect(values: &{ty}) {{ values.copy_iterator() }}\nfunc main() {{ inspect({factory}) }}"
        );
        compile(&source.replace("copy_iterator()", "length()")).unwrap();
        assert!(
            compile(&source).is_err(),
            "accepted a copying cursor for {ty}"
        );
    }
}

#[test]
fn borrowed_collection_iteration_cannot_escape_or_survive_reshape() {
    for body in [
        "let cursor = values.iterator()\nvalues.push(Item { value: 2 })\ncursor.next()",
        "values.iterator()",
        "let cursor = values.iterator()\nlet item = cursor.next()\nvalues.clear()\nitem",
    ] {
        let source = format!(
            "type Item {{ value: Int }}\nfunc main() {{ let values = [Item {{ value: 1 }}]\n{body} }}"
        );
        assert!(
            compile(&source).is_err(),
            "accepted invalid collection loan: {source}"
        );
    }
}

#[test]
fn consuming_required_parameters_do_not_leak_names_into_caller_effects() {
    let source = r#"
import core.string.String
import core.list.List
func inspect(value: &String, values: &List<String>) -> () [read value, reshape values.items] {
    values.push(value.copy())
}
func main() -> Int {
    let value = "kept"
    let values = []
    inspect(value, values)
    assert(value == "kept" && values.length == 1)
    42
}
"#;
    assert_eq!(foster::run(source).unwrap().to_string(), "42");
}

#[test]
fn yielded_references_keep_collection_provenance_after_cursor_destruction() {
    let source = r#"
import core.list.List
import core.option.Option
type Item { value: Int }
func first(values: &List<Item>) -> Option<&[values] Item> {
    let cursor = values.iterator()
    cursor.next()
}
func main() -> Int {
    let values = [Item { value: 42 }]
    branch first(values) { Option.Some(item) -> item.value Option.None -> 0 }
}
"#;
    assert_eq!(foster::run(source).unwrap().to_string(), "42");
    let escaped = source
        .replace("func main() -> Int {", "func main() {")
        .replace(
            "branch first(values) { Option.Some(item) -> item.value Option.None -> 0 }",
            "first(values)",
        );
    assert!(compile(&escaped).is_err());
}

#[test]
fn borrowing_iterator_contract_cannot_return_its_own_local_storage_as_an_input_loan() {
    let source = r#"
import core.option.Option
import std.iter.BorrowIterator
type Item { value: Int }
type Fake { local: Item }
impl Fake {
    func next() -> Option<&[self] Item> [mut self] { Option.Some(& self.local) }
}
func invalid(owner: &Item) -> BorrowIterator<&[owner] Item> {
    Fake { local: Item { value: 1 } }
}
func main() { invalid(Item { value: 42 }) }
"#;
    assert!(compile(source).is_err());
}

#[test]
fn iterator_algorithms_work_for_explicit_implementations() {
    let source = r#"
import std.iter as iter
import std.iter.Iterator
import core.option.Option
type Counter implements Iterator<Int> { index: Int }
impl Counter {
    func next() -> Option<Int> {
        return Option.None if self.index >= 3
        self.index = self.index + 1
        Option.Some(self.index)
    }
}
func cursor() -> Iterator<Int> { Counter { index: 0 } }
func main() -> Int {
    let values = iter::collect(cursor())
    assert(values == [1, 2, 3])
    42
}
"#;
    assert_eq!(foster::run(source).unwrap().to_string(), "42");
}

#[test]
fn iteration_does_not_hide_mutation_from_read_only_collection_contracts() {
    let source = r#"
import core.list.List
type Item { value: Int }
func inspect(values: &List<Item>) -> () [read values] {
    for item in values { item.value = 42 }
}
func main() { inspect([Item { value: 1 }]) }
"#;
    let error = compile(source).unwrap_err();
    assert!(error.message.contains("effect"), "{error:?}");
}

#[test]
fn moved_collection_elements_preserve_their_contained_loans() {
    for operation in [
        "values.remove(0)",
        "(move values).into_iterator().next()",
        "values.drain().pop()",
    ] {
        let source = format!(
            r#"
import core.option.Option
type Item {{ value: Int }}
func main() -> Int {{
    let owner = Item {{ value: 42 }}
    let values = [(& owner)]
    let removed = {operation}
    branch removed {{ Option.Some(item) -> item.value Option.None -> 0 }}
}}
"#
        );
        let invalid = source.replace(
            "    branch removed",
            "    owner = Item { value: 0 }\n    branch removed",
        );
        let error = compile(&invalid)
            .err()
            .unwrap_or_else(|| panic!("accepted dangling contents through {operation}"));
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error:?}");
        let escaped = source.replace("func main() -> Int", "func main()").replace(
            "branch removed { Option.Some(item) -> item.value Option.None -> 0 }",
            "removed",
        );
        assert!(
            compile(&escaped).is_err(),
            "accepted escaped contents: {escaped}"
        );
    }
}

#[test]
fn lists_do_not_expose_implicit_copy_accessors_or_sequence_adaptation() {
    for source in [
        "func main() { [1].head }",
        "func main() { [1].rest() }",
        "func inspect(values: &Sequence<Int>) -> Int { values.length() }\nfunc main() { inspect([1]) }",
    ] {
        assert!(
            compile(source).is_err(),
            "accepted obsolete list surface: {source}"
        );
    }
}

#[test]
fn consumed_wrappers_transfer_existing_loans_but_cannot_lend_owned_fields() {
    let source = r#"
type Item { value: Int }
type View<Storage> { item: Storage, local: Item }
impl<> View<&[self] Item> {
    func transfer() -> &[self] Item [consume self] { move self.item }
}
func main() -> Int {
    let owner = Item { value: 42 }
    let view = View { item: & owner, local: Item { value: 0 } }
    let item = (move view).transfer()
    item.value
}
"#;
    assert_eq!(foster::run(source).unwrap().to_string(), "42");
    let invalid = source.replace("move self.item", "& self.local");
    let error = compile(&invalid).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E0402"), "{error:?}");
}

#[test]
fn borrowed_lazy_pipelines_support_noncopyable_inputs() {
    let source = r#"
import std.iter as iter
import std.iter.map
import std.iter.filter
import std.iter.skip
import std.iter.take
type Item { value: Int }
func main() -> Int {
    let values = [Item { value: 1 }, Item { value: 20 }, Item { value: 22 }]
    let cursor = filter::borrow_filter(values.iterator(), (item: &Item) -> item.value > 1)
    let numbers = iter::borrow_collect(take::borrow_take(skip::borrow_skip(map::borrow_map((move cursor), (item: &Item) -> item.value), 0), 2))
    assert(values.length == 3 && values[0].value == 1)
    numbers[0] + numbers[1]
}
"#;
    let compilation = compile(source).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap()
                .to_string(),
            "42"
        );
    }
    let invalid = source.replace("    let numbers", "    values.clear()\n    let numbers");
    assert!(compile(&invalid).is_err());
}

#[test]
fn borrowed_callable_iteration_transfers_noncopyable_results() {
    let source = r#"
import core.list.List
type Item { value: Int }
func gather<T>(callbacks: &List<func() -> T>) -> List<T> {
    let result = []
    for callback in callbacks { result.push(callback()) }
    result
}
func main() -> Int {
    let values = gather([() -> Item { value: 42 }])
    values[0].value
}
"#;
    assert_eq!(foster::run(source).unwrap().to_string(), "42");
}

#[test]
fn consumed_insertions_preserve_loans_through_aliases() {
    for insertion in [
        "values.push(& owner)",
        "let alias = & values\nalias.push(& owner)",
    ] {
        let source = format!(
            r#"
import core.option.Option
type Item {{ value: Int }}
func main() -> Int {{
    let owner = Item {{ value: 42 }}
    let values = []
    {insertion}
    owner = Item {{ value: 0 }}
    branch values.pop() {{ Option.Some(item) -> item.value Option.None -> 0 }}
}}
"#
        );
        let error = compile(&source)
            .err()
            .unwrap_or_else(|| panic!("lost insertion loan: {source}"));
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error:?}");
    }
}

#[test]
fn borrowed_iterator_results_cannot_forge_an_external_group_using_owned_fields() {
    let source = r#"
import core.option.Option
import std.iter.BorrowIterator
pub type Item { value: Int }
pub type Fake<Storage> { source: Storage, local: Item }
impl<> Fake<&[self] Item> {
    pub func next() -> Option<&[self] Item> { Option.Some(& self.local) }
}
func main() {}
"#;
    let error = compile(source)
        .err()
        .expect("accepted a reference to the cursor's owned field as an external loan");
    assert_eq!(error.code.as_deref(), Some("E0402"), "{error:?}");
}

#[test]
fn copied_scalar_fields_do_not_borrow_a_mutable_receiver() {
    let source = r#"
type Item { value: Int }
impl Item {
    func snapshot() -> Item [mut self] {
        self.value = self.value + 1
        Item { value: self.value }
    }
}
func main() -> Int {
    let owner = Item { value: 41 }
    let saved = owner.snapshot()
    owner = Item { value: 0 }
    saved.value
}
"#;
    assert_eq!(foster::run(source).unwrap().to_string(), "42");
}

#[test]
fn consuming_callbacks_preserve_references_carried_by_moved_elements() {
    let source = r#"
type Item { value: Int }
func apply<T>(value: T, transform: &func(T) -> T) -> T [consume value] {
    transform(move value)
}
func main() -> Int {
    let owner = Item { value: 42 }
    let values = apply([(& owner)], (items) -> move items)
    values[0].value
}
"#;
    assert_eq!(foster::run(source).unwrap().to_string(), "42");
    let invalid = source.replace(
        "    values[0].value",
        "    owner = Item { value: 0 }\n    values[0].value",
    );
    let error = compile(&invalid)
        .err()
        .expect("lost the moved callback argument's contained loan");
    assert_eq!(error.code.as_deref(), Some("E0401"), "{error:?}");
}

#[test]
fn container_mutation_keeps_alias_pointee_invalidation() {
    let source = r#"
import core.list
type Target { values: List<Int> }
type Holder<Storage> { target: Storage }
impl<> Holder<&[self] Target> {
    func reset() -> () [reshape self] { self.target.values.clear() }
}
func main() -> Int {
    let owner = Target { values: [42] }
    let borrowed = & owner.values[0]
    let holder = Holder { target: & owner }
    holder.reset()
    borrowed
}
"#;
    let error = compile(source)
        .err()
        .expect("ignored mutation through the holder's alias");
    assert_eq!(error.code.as_deref(), Some("E0401"), "{error:?}");
}

#[test]
fn collection_defaults_preserve_noncopy_payloads_and_owned_accumulators() {
    let compilation =
        compile(include_str!("../fixtures/programs/collection_defaults.fos")).unwrap();
    for optimize in [false, true] {
        let code =
            foster::vm::compile_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap();
        let decoded = foster::vm::decode_program(&foster::vm::encode_program(&code).unwrap())
            .unwrap()
            .into_verified()
            .unwrap();
        assert_eq!(
            foster::vm::Machine::new(&decoded)
                .run_main()
                .unwrap()
                .to_string(),
            "42"
        );
    }
}

fn collection_default_definitions() -> &'static str {
    include_str!("../fixtures/programs/collection_defaults.fos")
        .split_once("func main()")
        .unwrap()
        .0
}

#[test]
fn default_borrowed_results_are_invalidated_by_source_reshape() {
    for operation in [
        "first()",
        "last()",
        "find((item: &Item) -> item.value == 42)",
    ] {
        let source = format!(
            "{}\nfunc main() -> Int {{\nlet bag = Bag {{ values: [Item {{ value: 42 }}] }}\nlet selected = bag.{operation}\nbag.values.push(Item {{ value: 0 }})\nbranch selected {{ Option.Some(item) -> item.value\n Option.None -> 0 }}\n}}",
            collection_default_definitions()
        );
        let error = compile(&source)
            .err()
            .expect("default lost the source storage dependency");
        assert!(
            matches!(error.code.as_deref(), Some("E0401" | "E0402")),
            "{operation}: {error:?}"
        );
    }
}

#[test]
fn default_borrowed_results_cannot_escape_local_storage() {
    let source = format!(
        "{}\nfunc leak(owner: &Bag<Item>) -> Option<&[owner] Item> {{\nlet local = Bag {{ values: [Item {{ value: 42 }}] }}\nlocal.last()\n}}\nfunc main() -> Int {{ 0 }}",
        collection_default_definitions()
    );
    let error = compile(&source)
        .err()
        .expect("default allowed a reference to local storage to escape");
    assert!(
        matches!(error.code.as_deref(), Some("E0401" | "E0402")),
        "{error:?}"
    );
}

#[test]
fn structural_matching_does_not_install_collection_defaults() {
    let definitions = collection_default_definitions()
        .split_once("type Item")
        .unwrap()
        .0
        .replace("Bag", "Bare")
        .replace(" implements Collection<T>", "");
    let source = format!(
        "{definitions}\nfunc main() -> Int {{ Bare {{ values: [42] }}.first().unwrap_or(0) }}"
    );
    let error = compile(&source)
        .err()
        .expect("structural matching installed undeclared default bodies");
    assert!(error.message.contains("first"), "{error:?}");
}
