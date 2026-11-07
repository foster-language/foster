#[test]
fn borrowed_map_compiles() {
    foster_compiler::compile(include_str!(
        "../../tests/fixtures/programs/borrowed_map_callback.fos"
    ))
    .unwrap();
}

#[test]
fn callbacks_stored_in_captured_containers_keep_their_effects() {
    let error = foster_compiler::compile(
        r#"
import core.list
import std.iter
import std.iter.map
func invalid(value: &Int) -> List<Int> [read value] {
    let actions = []
    actions.push([& value] () -> { value = value + 1
        value })
    iter::collect(map::map([1].into_iterator(), [& actions] (item: &Int) -> actions[0]() + item))
}
"#,
    )
    .expect_err("container hid callback mutation");
    assert!(error.message.contains("effect"), "{error:?}");
}

#[test]
fn capture_capability_does_not_grant_argument_mutation() {
    let error = foster_compiler::compile(
        r#"
import core.list
func apply(action: &func(&List<Int>) -> Int [reshape $captures], values: &List<Int>) -> Int {
    action(values)
}
func mutate(values: &List<Int>) -> Int { values.push(2)
    0 }
func main() -> Int { apply(mutate, [1]) }
"#,
    )
    .expect_err("capture capability granted argument mutation");
    assert!(error.message.contains("callable contract"), "{error:?}");
}

#[test]
fn borrowed_map_rejects_invalidated_capture_before_iteration() {
    let error = foster_compiler::compile(
        r#"
import core.list
import std.iter
import std.iter.map
func main() -> Int {
    let values = [1]
    let selected = & values[0]
    let pending = map::map([1].into_iterator(), [& selected] (value: &Int) -> selected + value)
    values.push(2)
    iter::collect(pending)[0]
}
"#,
    )
    .expect_err("iterator used an invalidated capture");
    assert!(
        error.message.contains("invalid") || error.message.contains("borrow"),
        "{error:?}"
    );
}

#[test]
fn borrowed_map_string_results_run() {
    let compiled = foster_compiler::compile(include_str!(
        "../../tests/fixtures/programs/borrowed_map_callback_strings.fos"
    ))
    .unwrap();
    let program = foster_compiler::vm::compile(&compiled).unwrap();
    assert_eq!(
        foster_vm::run(&program.into_verified().unwrap()).unwrap(),
        foster_vm::Value::Integer(42)
    );
}

#[test]
fn immediate_capture_callback_obeys_caller_permissions() {
    let error = foster_compiler::compile(
        r#"
func apply(action: &func() -> Int [mut $captures]) -> Int { action() }
func invalid(value: &Int) -> Int [read value] {
    apply([& value] () -> { value = value + 1
        value })
}
"#,
    )
    .expect_err("immediate callback hid mutation");
    assert!(error.message.contains("effect"), "{error:?}");
}

#[test]
fn immediate_capture_callback_invalidates_borrowed_elements() {
    let error = foster_compiler::compile(
        r#"
import core.list
func apply(action: &func() -> Int [reshape $captures]) -> Int { action() }
func main() -> Int {
    let values = [1]
    let element = & values[0]
    apply([& values] () -> { values.push(2)
        0 })
    element
}
"#,
    )
    .expect_err("temporary callback hid reshaping");
    assert!(
        error.message.contains("invalid") || error.message.contains("borrow"),
        "{error:?}"
    );
}

#[test]
fn borrowed_callbacks_preserve_effects_through_aliases_and_branches() {
    for selected in [
        "pending",
        "branch flag { true -> move pending _ -> move other }",
    ] {
        let source = format!(
            r#"
import core.list
import std.iter
import std.iter.map
func invalid(visited: &List<Int>, flag: &Bool) -> List<Int> [read visited, read flag] {{
    let alias = & visited
    let pending = map::map([1].into_iterator(), [& alias] (value: &Int) -> {{
        alias.push(value)
        value
    }})
    let other = [2].into_iterator()
    let chosen = {selected}
    iter::collect(chosen)
}}
"#
        );
        let error = foster_compiler::compile(&source).expect_err("alias hid callback mutation");
        assert!(error.message.contains("effect"), "{error:?}");
    }
}

#[test]
fn borrowed_map_construction_is_lazy() {
    foster_compiler::compile(
        r#"
import core.list
import std.iter
import std.iter.map
func build(visited: &List<Int>) -> () [read visited] {
    let pending = map::map([1].into_iterator(), [& visited] (value: &Int) -> {
        visited.push(value)
        value
    })
    ()
}
"#,
    )
    .unwrap();
}

#[test]
fn borrowed_map_keeps_named_iterator_captures_live() {
    foster_compiler::compile(
        r#"
import core.list
import std.iter
import std.iter.map
func main() -> Int {
    let visited = []
    let pending = map::map([20, 22].into_iterator(), [& visited] (value: &Int) -> {
        visited.push(value)
        value
    })
    assert(visited.empty?)
    let values = iter::collect(pending)
    assert(visited.length == 2)
    values[0] + values[1]
}
"#,
    )
    .unwrap();
}

#[test]
fn pure_callbacks_still_reject_mutation() {
    let error = foster_compiler::compile(
        r#"
func apply(action: &func() -> Int) -> Int { action() }
func main() -> Int {
    let count = 0
    apply([& count] () -> { count = count + 1
        count })
}
"#,
    )
    .expect_err("mutation erased into pure callback");
    assert!(error.message.contains("callable contract"), "{error:?}");
}

#[test]
fn borrowed_map_returned_by_helper_preserves_effects() {
    let error = foster_compiler::compile(
        r#"
import core.list
import std.iter
import std.iter.map
func make(visited: &List<Int>) {
    map::map([1].into_iterator(), [& visited] (value: &Int) -> {
        visited.push(value)
        value
    })
}
func invalid(visited: &List<Int>) -> List<Int> [read visited] {
    iter::collect(make(visited))
}
"#,
    )
    .expect_err("returned iterator hid mutation");
    assert!(error.message.contains("effect"), "{error:?}");
}
#[test]
fn borrowed_map_cannot_escape_its_origin() {
    let error = foster_compiler::compile(
        r#"
import core.list
import std.iter
import std.iter.map
func invalid() {
    let visited = []
    map::map([1].into_iterator(), [& visited] (value: &Int) -> {
        visited.push(value)
        value
    })
}
"#,
    )
    .expect_err("invalid callback accepted");
    assert!(error.message.contains("borrow"), "{error:?}");
}

#[test]
fn borrowed_map_cannot_hide_mutation_from_read_contract() {
    let error = foster_compiler::compile(
        r#"
import core.list
import std.iter
import std.iter.map
func invalid(visited: &List<Int>) -> List<Int> [read visited] {
    iter::collect(map::map([1].into_iterator(), [& visited] (value: &Int) -> {
        visited.push(value)
        value
    }))
}
"#,
    )
    .expect_err("invalid callback accepted");
    assert!(error.message.contains("effect"), "{error:?}");
}

#[test]
fn borrowed_map_invalidates_element_borrows_when_collected() {
    let error = foster_compiler::compile(
        r#"
import core.list
import std.iter
import std.iter.map
func main() -> Int {
    let visited = [0]
    let selected = & visited[0]
    let values = iter::collect(map::map([1].into_iterator(), [& visited] (value: &Int) -> {
        visited.push(value)
        value
    }))
    selected
}
"#,
    )
    .expect_err("invalid callback accepted");
    assert!(
        error.message.contains("invalid") || error.message.contains("borrow"),
        "{error:?}"
    );
}

#[test]
fn symbolic_storage_regions_are_distinct_from_fields() {
    let source = r#"
type Holder { items: List<Int> }
func grow(holder: &Holder) -> () [reshape holder.items$items] { holder.items.push(42) }
func main() -> Int {
    let holder = Holder { items: [] }
    grow(holder)
    holder.items[0]
}
"#;
    let compiled = foster_compiler::compile(source).unwrap();
    let program = foster_compiler::vm::compile(&compiled).unwrap();
    assert_eq!(
        foster_vm::run(&program.into_verified().unwrap()).unwrap(),
        foster_vm::Value::Integer(42)
    );
    for bound in ["holder$items", "holder.items.items"] {
        let error =
            foster_compiler::compile(&source.replace("holder.items$items", bound)).unwrap_err();
        assert!(error.message.contains("effect"), "{error:?}");
    }
}

#[test]
fn ordinary_captures_group_does_not_grant_environment_permissions() {
    foster_compiler::compile("func update(captures: &Int) -> () [mut captures] { captures = 42 }\nfunc main() -> Int { let value = 0\nupdate(value)\nvalue }").unwrap();
    let error = foster_compiler::compile(
        "func apply(action: &func() -> Int [mut captures]) -> Int { action() }",
    )
    .unwrap_err();
    assert!(
        error.message.contains("undeclared effect group `captures`"),
        "{error:?}"
    );
}

#[test]
fn old_list_projection_does_not_grant_symbolic_region_access() {
    let error = foster_compiler::compile(
        "func grow(values: &List<Int>) -> () [reshape values.items] { values.push(42) }",
    )
    .unwrap_err();
    assert!(error.message.contains("effect"), "{error:?}");
}
