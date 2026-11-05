//! The same source and expectations must hold for both execution engines and optimization modes.
use foster::{native, vm};

#[test]
fn library_parameter_defaults_preserve_values_and_borrowed_callbacks() {
    check(
        "library-parameter-defaults",
        include_str!("../fixtures/programs/library_parameter_defaults.fos"),
        Ok("42"),
    );
}

#[test]
fn native_contract_arguments_preserve_storage_and_cleanup() {
    check_stdout(
        "native-contract-arguments",
        include_str!("../fixtures/programs/native_contract_arguments.fos"),
        "consumed\nfields\noriginal\n42",
    );
}

#[test]
fn contract_views_keep_original_cleanup_and_plain_partial_moves() {
    check_stdout(
        "contract-cleanup-obligations",
        include_str!("../fixtures/programs/contract_cleanup_obligations.fos"),
        "original\n42",
    );
}

#[test]
fn uniform_cleanup_keeps_child_obligations_and_parent_remainders() {
    check_stdout(
        "uniform-cleanup",
        include_str!("../fixtures/programs/uniform_cleanup.fos"),
        "42",
    );
}

#[test]
fn shared_contract_views_preserve_items_and_reference_storage() {
    check_stdout(
        "shared-contract-storage",
        include_str!("../fixtures/programs/shared_contract_storage.fos"),
        "original\n42",
    );
}

#[test]
fn indexed_contract_references_preserve_the_original_element_storage() {
    check(
        "indexed-contract-storage",
        include_str!("../fixtures/programs/native_indexed_contract_storage.fos"),
        Ok("42"),
    );
}

#[test]
fn computed_member_receivers_preserve_value_semantics() {
    check(
        "computed-member-receivers",
        include_str!("../fixtures/programs/native_computed_member_receivers.fos"),
        Ok("42"),
    );
}

#[test]
fn contract_receiver_replacement_preserves_original_items_and_storage() {
    check_stdout(
        "contract-receiver-replacement",
        include_str!("../fixtures/programs/contract_receiver_replacement.fos"),
        "preserve\npreserve\npreserve\n42",
    );
}

#[test]
fn nested_contract_patterns_clean_partial_bindings_in_both_backends() {
    check_stdout(
        "native-pattern-ownership",
        include_str!("../fixtures/programs/native_pattern_ownership.fos"),
        "payload\ndrop wide\n42",
    );
}

#[test]
fn failed_local_cleanup_releases_the_prepared_contract_result() {
    check_process_output(
        "prepared-return-cleanup",
        include_str!("../fixtures/programs/native_return_cleanup.fos"),
        "",
        Some("local cleanup failed"),
    );
}

#[test]
fn managed_reference_replacement_releases_the_original_item() {
    check_stdout(
        "reference-replacement-cleanup",
        include_str!("../fixtures/programs/native_reference_replacement_cleanup.fos"),
        "1\n42\n42",
    );
}

#[test]
fn managed_reference_replacement_failure_keeps_the_transferred_item() {
    check_process_output(
        "reference-replacement-failure",
        include_str!("../fixtures/programs/native_reference_replacement_failure.fos"),
        "1\n7\n42",
        Some("replacement cleanup failed"),
    );
}

#[test]
fn owned_contract_results_preserve_original_items_and_destructors() {
    check_stdout(
        "contract-owned-results",
        include_str!("../fixtures/programs/contract_owned_results.fos"),
        "viewed\ndrop wide\nreturned\ndrop pair\ndrop envelope\ndrop envelope\n42",
    );
}

#[test]
fn owned_contract_results_release_original_items_on_failure() {
    let source = include_str!("../fixtures/programs/contract_owned_results.fos").replace(
        "println(\"returned\")",
        "assert(false, \"owned result failed\")",
    );
    check_process_output(
        "contract-owned-failure",
        &source,
        "viewed\ndrop wide\ndrop envelope\ndrop envelope",
        Some("owned result failed"),
    );
}

#[test]
fn implicit_parameter_storage_allows_purer_method_implementations() {
    check(
        "implicit-parameter-contracts",
        include_str!("../fixtures/programs/implicit_parameter_contracts.fos"),
        Ok("42"),
    );
}

#[test]
fn integer_ranges_handle_large_results_and_signed_boundaries() {
    check(
        "integer-ranges",
        r#"
import core.int
func main() -> Int {
    assert(3.range(3).length == 0)
    assert(4.range(2).length == 0)
    let high = 9223372036854775806.range(9223372036854775807)
    assert(high.length == 1 && high[0] == 9223372036854775806)
    let low = (-9223372036854775807 - 1).range(-9223372036854775806)
    assert(low.length == 2 && low[1] == -9223372036854775807)
    let values = (-50000).range(50000)
    assert(values.length == 100000)
    let expected = -50000
    assert(values[0] == -50000 && values[50000] == 0 && values[99999] == 49999)
    for value in (-50000).range(-49872) {
        assert(value == expected)
        expected = expected + 1
    }
    assert(expected == -49872)
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn buffer_read_requirements_are_callable_through_a_composed_view() {
    check(
        "buffer-composed-read",
        include_str!("../fixtures/programs/buffer_composed_read.fos"),
        Ok("42"),
    );
}

#[test]
fn buffer_view_methods_match_named_owner_groups() {
    let source = include_str!("../fixtures/programs/buffer_view_named_groups.fos");
    check("buffer-view-named-groups", source, Ok("42"));
    check(
        "buffer-view-forwarded-borrow",
        &source.replace(
            "inspect(source, window)",
            "let borrowed = & source\ninspect(borrowed, window)",
        ),
        Ok("42"),
    );
}

#[test]
fn c_argument_packets_preserve_layout_growth_and_snapshots() {
    check(
        "c-argument-packets",
        include_str!("../fixtures/programs/c_argument_packets.fos"),
        Ok("42"),
    );
}

#[test]
fn c_argument_capacity_rejects_negative_lengths() {
    check(
        "c-argument-capacity",
        "import std.ffi.CArguments\nfunc main() -> Int { let packet = CArguments.with_capacity(-1)\n42 }",
        Err("C argument capacity cannot be negative"),
    );
}

#[test]
fn typed_buffers_agree_in_both_backends() {
    check(
        "typed-buffers",
        include_str!("../fixtures/programs/typed_buffers.fos"),
        Ok("42"),
    );
}

#[test]
fn typed_buffer_access_preserves_live_aliases() {
    check(
        "typed-buffer-aliases",
        include_str!("../fixtures/programs/typed_buffer_aliases.fos"),
        Ok("42"),
    );
}

#[test]
fn typed_buffer_static_calls_reuse_projected_references() {
    check(
        "typed-buffer-static-access",
        include_str!("../fixtures/programs/typed_buffer_static_access.fos"),
        Ok("42"),
    );
}

#[test]
fn typed_buffer_bounds_fail_in_both_backends() {
    for (name, body, message) in [
        (
            "negative-size",
            "buffer::integers(-1, 0)\n0",
            "Buffer length cannot be negative",
        ),
        ("read-upper", "buffer::integers(2, 0).read(2)", "index"),
        ("read-negative", "buffer::integers(2, 0).read(-1)", "index"),
        (
            "write-empty",
            "let b = buffer::integers(0, 0)\nb.write(0, 42)\n0",
            "index",
        ),
        (
            "write-upper",
            "let b = buffer::integers(2, 0)\nb.write(2, 42)\n0",
            "index",
        ),
        (
            "write-negative-byte",
            "let b = buffer::bytes(2, Byte.unchecked(0))\nb.write(-1, Byte.unchecked(255))\n0",
            "index",
        ),
        (
            "read-empty-float",
            "buffer::floats(0, 0.0).read(0)\n0",
            "index",
        ),
        (
            "view-range",
            "buffer::integers(2, 0).view(1, 3)\n0",
            "Buffer view out of bounds",
        ),
        (
            "view-write",
            "let b = buffer::integers(4, 0)\nlet v = b.view(1, 2)\nv.write(1, 42)\n0",
            "Buffer view index out of bounds",
        ),
    ] {
        let source =
            format!("import core.buffer\nimport core.byte\nfunc main() -> Int {{\n{body}\n}}");
        check_process_output(&format!("typed-buffer-{name}"), &source, "", Some(message));
    }
}

#[test]
fn typed_buffer_read_failure_cleans_the_owner_once() {
    check_process_output(
        "typed-buffer-read-cleanup",
        include_str!("../fixtures/programs/typed_buffer_read_cleanup.fos"),
        "owner dropped",
        Some("index"),
    );
}

#[test]
fn list_clear_preserves_reuse_and_runs_element_cleanup() {
    check_stdout(
        "list-clear",
        include_str!("../fixtures/programs/list_clear.fos"),
        "1\n2\n3\n4\n42",
    );
}

#[test]
fn list_clear_cleans_remaining_elements_after_deinit_failure() {
    check_process_output(
        "list-clear-failure",
        include_str!("../fixtures/programs/list_clear_failure.fos"),
        "1\n2",
        Some("clear cleanup failed"),
    );
}

#[test]
fn borrowed_list_slices_agree_in_both_backends() {
    check(
        "borrowed-list-slices",
        include_str!("../fixtures/programs/list_slices.fos"),
        Ok("42"),
    );
}

#[test]
fn lookup_and_membership_contracts_agree_in_both_backends() {
    check(
        "membership-contracts",
        include_str!("../fixtures/programs/membership_contracts.fos"),
        Ok("42"),
    );
}

#[test]
fn small_capability_contracts_agree_in_both_backends() {
    check(
        "capability-contracts",
        include_str!("../fixtures/programs/capability_contracts.fos"),
        Ok("42"),
    );
}

#[test]
fn self_types_agree_in_both_backends() {
    check(
        "self-type",
        include_str!("../fixtures/programs/self_type.fos"),
        Ok("42"),
    );
}

#[test]
fn random_boundaries_agree_in_both_backends() {
    check(
        "random-boundaries",
        include_str!("../fixtures/programs/random_boundaries.fos"),
        Ok("42"),
    );
}

#[test]
fn borrowed_map_callback_on_both_backends() {
    check(
        "borrowed-map-callback",
        include_str!("../fixtures/programs/borrowed_map_callback.fos"),
        Ok("42"),
    );
    check(
        "borrowed-map-strings",
        include_str!("../fixtures/programs/borrowed_map_callback_strings.fos"),
        Ok("42"),
    );
}

#[test]
fn interpolated_strings_on_both_backends() {
    check(
        "interpolated-strings",
        include_str!("../fixtures/programs/interpolated_strings.fos"),
        Ok("42"),
    );
}

#[test]
fn string_if_empty_on_both_backends() {
    check(
        "string-if-empty",
        r#"
import core.string
import core.string.*
import static core.string.*
type Text { value: String }
func main() -> Int {
    let source = Text { value: "fallback" }
    let text = "λ🙂"
    assert(text.if_empty(() -> panic("unexpected fallback")) == text)
    assert(" ".if_empty(() -> panic("whitespace is nonempty")) == " ")
    assert("".if_empty([& source] () -> source.value.copy()) == "fallback")
    assert(source.value == "fallback" && text == "λ🙂")
    assert("".if_empty(() -> "") == "")
    let fallback = () -> "reusable"
    assert("".if_empty(fallback) == "reusable")
    assert(fallback() == "reusable")
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn string_strip_prefix_on_both_backends() {
    check(
        "string-strip-prefix",
        r#"
import core.string
import core.string.*
import static core.string.*
func main() -> Int {
    let text = "const const Int"
    let prefix = "const "
    assert(text.strip_prefix(prefix) == "const Int")
    assert(text == "const const Int" && prefix == "const ")
    assert("Int".strip_prefix("longer") == "Int")
    assert("Int".strip_prefix("Int") == "")
    assert("Int".strip_prefix("") == "Int")
    assert("".strip_prefix("x") == "")
    assert("".strip_prefix("") == "")
    assert("const Int".strip_prefix("Const ") == "const Int")
    assert("λ🙂text".strip_prefix("λ🙂") == "text")
    assert("étail".strip_prefix("e") == "́tail")
    assert("éclair".strip_prefix("é") == "éclair")
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn if_statements_on_both_backends() {
    check(
        "if-statements",
        include_str!("../fixtures/programs/if_statements.fos"),
        Ok("42"),
    );
}

#[test]
fn if_statements_cleanup_and_propagate_on_both_backends() {
    check_stdout(
        "if-statement-cleanup",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
import core.result
import core.result.*
import static core.result.*
type Resource implements Drop { id: Int }
impl Resource { func deinit() -> () { println(self.id) } }
func take(value: Resource) -> () [consume value] { () }
func produce() -> Resource { Resource { id: 3 } }
func exercise(flag: &Bool) -> () {
    let value = Resource { id: 1 }
    if flag take(move value)
    println(2)
    if flag {
        produce()
    }
}
func fail(value: Resource) -> Result<Int, Int> [consume value] { Result.Error(7) }
func propagate(flag: &Bool) -> Result<Int, Int> {
    if flag try fail(Resource { id: 4 })
    Result.Ok(42)
}
func main() -> Int {
    exercise(false)
    exercise(true)
    assert(propagate(false) == Result.Ok(42))
    assert(propagate(true) == Result.Error(7))
    42
}
"#,
        "2\n1\n1\n2\n3\n4\n42",
    );
}

#[test]
fn conditional_branch_implicit_default_on_both_backends() {
    check(
        "conditional-branch-default",
        include_str!("../fixtures/programs/conditional_branch_default.fos"),
        Ok("42"),
    );
}

#[test]
fn returned_reference_arguments_agree_on_both_backends() {
    check(
        "returned-reference-arguments",
        include_str!("../fixtures/programs/returned_reference_arguments.fos"),
        Ok("42"),
    );
}

#[test]
fn deferred_initialization_cleanup_on_both_backends() {
    check_stdout(
        "deferred-initialization",
        include_str!("../fixtures/programs/deferred_initialization.fos"),
        "9\n9\n4\n10\n1\n1\n5\n20\n6\n6\n42",
    );
}

#[test]
fn deferred_initialization_failure_cleanup_on_both_backends() {
    check_process_output(
        "deferred-initialization-failure",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Resource implements Drop { id: Int }
impl Resource { func deinit() -> () { println(self.id) } }
type Pair implements Drop { first: Resource, second: Resource }
impl Pair { func deinit() -> () { println(99) } }
func fail() -> Resource { panic("unfinished") }
func main() {
    let pair = Pair { first: Resource { id: 8 }, second: ?? }
    pair.second = fail()
}

"#,
        "8",
        Some("unfinished"),
    );
}

#[test]
fn deferred_generic_and_scalar_fields_on_both_backends() {
    check(
        "deferred-generic",
        r#"
type Item<T> { value: T, ready: Bool, ratio: Float }
func build(flag: &Bool) -> Item<Int> {
    let item = Item { value: ??, ready: ??, ratio: ?? }
    branch {
        flag -> { item.value = 42 }
        _ -> { item.value = 40 }
    }
    item.ready = true
    item.ratio = 1.5
    item
}
func main() -> Int {
    let item = build(true)
    assert(item.ready)
    assert(item.ratio == 1.5)
    item.value
}
"#,
        Ok("42"),
    );
}

#[test]
fn named_scopes_cleanup_and_transfer_on_both_backends() {
    check_stdout(
        "named-scopes",
        include_str!("../fixtures/programs/named_scopes.fos"),
        "3\n2\n4\n1\n6\n7\n8\n9\n5\n42",
    );
}

#[test]
fn named_scopes_cleanup_on_failure_on_both_backends() {
    check_process_output(
        "named-scopes-failure",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Resource implements Drop { id: Int }
impl Resource { func deinit() -> () { println(self.id) } }
func main() {
    let outer = Resource { id: 1 }
    :request {
        let inner = Resource { id: 2 }
        panic("scope failed")
    }
}
"#,
        "2\n1",
        Some("scope failed"),
    );
}

#[test]
fn shared_cse_preserves_loop_results_on_both_backends() {
    let source = include_str!("../../benchmarks/scalar_cse.fos")
        .replace("200000", "2000")
        .replace("100000", "1000");
    check("scalar-cse", &source, Ok("3000"));
}

#[test]
fn constrained_implementation_preserves_concrete_values() {
    check(
        "impl-constraints",
        include_str!("../fixtures/programs/impl_constraints.fos"),
        Ok("42"),
    );
}

#[test]
fn type_branch_capability_and_concrete_narrowing() {
    check(
        "type-branch",
        include_str!("../fixtures/programs/type_branch.fos"),
        Ok("42"),
    );
}

#[test]
fn type_branch_queries_borrow_without_copying_or_extra_cleanup() {
    check_stdout(
        "type-branch-cleanup",
        r#"
import core.copy
import core.copy.*
import static core.copy.*
import core.drop
import core.drop.*
import static core.drop.*
type Item { value: Int }
impl Item {
    func copy() -> Self { println(1)
        Item { value: self.value } }
    func deinit() -> () { println(2) }
}
func inspect<T>(value: &T) -> Int [read value] {
    branch value {
        is Item -> value.value
        _ -> 0
    }
}
func can<T>(value: &T) -> Bool [read value] {
    branch value {
        is Copy -> true
        _ -> false
    }
}
func main() -> Int {
    let value = Item { value: 42 }
    assert(inspect(value) == 42)
    assert(can(value))
    println(9)
    42
}
"#,
        "9\n2\n42",
    );
}

#[test]
fn map_borrow_supports_noncopyable_values() {
    for (name, constructor) in [
        ("list-map-borrow-owned", "ListMap.empty()"),
        ("hash-map-borrow-owned", "HashMap.empty((key: &Int) -> 0)"),
    ] {
        let source = r#"
import core.option
import core.option.*
import static core.option.*
import std.collections.map
import std.collections.map.*
import static std.collections.map.*
import std.collections.hash_map
import std.collections.hash_map.*
import static std.collections.hash_map.*
type Resource { value: Int }
func main() -> Int {
    let values = __MAP__
    values.put(1, Resource { value: 42 })
    assert(values.borrow(99) == Option.None)
    assert(values.length() == 1)
    branch values.borrow(1) {
        Option.Some(value) -> value.value
        Option.None -> 0
    }
}
"#
        .replace("__MAP__", constructor);
        check(name, &source, Ok("42"));
    }
}

#[test]
fn map_access_preserves_originals_and_releases_removed_values_once() {
    check_stdout(
        "map-access-cleanup",
        r#"
import core.copy
import core.copy.*
import static core.copy.*
import core.drop
import core.drop.*
import static core.drop.*
import core.option
import core.option.*
import static core.option.*
import std.collections.map
import std.collections.map.*
import static std.collections.map.*
import std.collections.hash_map
import std.collections.hash_map.*
import static std.collections.hash_map.*
type Item implements Copy, Drop { id: Int }
impl Item {
    func copy() -> Self { Item { id: self.id + 10 } }
    func deinit() -> () { println(self.id) }
}
func exercise(values: &Map<Int, Item>) -> () [reshape values] {
    branch values.borrow(1) {
        Option.Some(item) -> { assert(item.id == 1) }
        Option.None -> { assert(false) }
    }
    println(20)
    branch values.remove(1) {
        Option.Some(item) -> { assert(item.id == 1) }
        Option.None -> { assert(false) }
    }
    println(30)
    assert(values.length() == 1)
    assert(values.contains_key?(2))
    ()
}
func ordered() -> () {
    let values = ListMap.empty()
    values.put(1, Item { id: 1 })
    values.put(2, Item { id: 2 })
    exercise(values)
}
func hashed() -> () {
    let values = HashMap.empty((key: &Int) -> 0)
    values.put(1, Item { id: 1 })
    values.put(2, Item { id: 2 })
    exercise(values)
}
func main() -> Int {
    ordered()
    hashed()
    42
}
"#,
        "20\n1\n30\n2\n20\n1\n30\n2\n42",
    );
}

#[test]
fn map_access_borrows_and_removes_without_consuming_maps() {
    check(
        "map-access",
        include_str!("../fixtures/programs/map_access.fos"),
        Ok("42"),
    );
}

#[test]
fn scalar_optimization_preserves_mutation_and_reference_aliases() {
    check(
        "scalar-barriers",
        r#"
func update(value: &Int) -> Int [mut value] {
    let before = 20 + 22
    value = value + 1
    let after = 3 * 4
    before + after + value
}
func main() -> Int {
    let values = [5, 9]
    let selected = & values[0]
    let result = update(& selected)
    result + values[0]
}
"#,
        Ok("66"),
    );
}

#[test]
fn scalar_operands_are_read_before_later_mutations() {
    check(
        "scalar-operand-order",
        include_str!("../fixtures/programs/scalar_operand_order.fos"),
        Ok("42"),
    );
}

#[test]
fn mutable_symbol_reborrows_preserve_identity_and_caller_storage() {
    check(
        "symbol-reborrows",
        include_str!("../fixtures/programs/symbol_reborrows.fos"),
        Ok("42"),
    );
}

#[test]
fn generic_contract_results_preserve_items_and_reference_storage() {
    check_stdout(
        "generic-contract-results",
        include_str!("../fixtures/programs/generic_contract_results.fos"),
        "9\n7\n42",
    );
}

#[test]
fn scalar_values_are_read_before_cleanup_and_builtin_arguments() {
    check_stdout(
        "scalar-value-cleanup",
        r#"
type Owner { value: Int }
impl Owner { func deinit() -> () { println(self.value) } }
func implicit() -> Int { let owner = Owner { value: 42 }
    let selected = & owner.value
    selected }
func explicit() -> Int { let owner = Owner { value: 7 }
    let selected = & owner.value
    return selected }
func update(number: &Int) -> Int { number = 40
    2 }
func print_values(number: &Int) -> () { println(number, update(number)) }
func main() -> Int {
    assert(explicit() == 7)
    let number = 1
    print_values(number)
    implicit()
}
"#,
        "7\n1 2\n42\n42",
    );
}

#[test]
fn assertion_condition_is_read_before_message_effects() {
    check(
        "assert-condition-order",
        r#"
func message(flag: &Bool) -> String { flag = true
    "expected failure" }
func verify(flag: &Bool) -> Int { assert(flag, message(flag))
    42 }
func main() -> Int { let flag = false
    verify(flag) }
"#,
        Err("expected failure"),
    );
}

#[test]
fn ssa_callable_joins_convert_branch_and_loop_arguments() {
    check(
        "ssa-callable-joins",
        r#"
func first(value: &Int) -> Int { value + 1 }
func second(value: &Int) -> Int { value + 2 }
func choose(flag: &Bool) -> Int {
    let callback = first
    let count = 0
    loop {
        callback = branch flag { true -> first
            _ -> second }
        count = count + 1
        break if count == 2
    }
    callback(20)
}
func main() -> Int { choose(true) + choose(false) }
"#,
        Ok("43"),
    );
}

#[test]
fn reordered_generic_intersection_dispatch_runs_on_both_backends() {
    check(
        "reordered-intersection-dispatch",
        r#"
interface A<T> { func first() -> T [read self] }
interface B<T> { func second() -> T [read self] }
type Item implements A<Int>, B<Bool> { pub first: Int, pub second: Bool }
impl Item { func first() -> Int { self.first }
func second() -> Bool { self.second } }
interface Contract { pub func apply<T, U>(value: &A<T> & B<U>, marker: &T) -> Int }
type Implementation implements Contract {}
impl Implementation {
    func apply<X, Y>(value: &B<Y> & A<X>, marker: &X) -> Int { 42 }
}

func through(receiver: &Contract, value: &Item) -> Int { receiver.apply(value, 5) }
func main() -> Int { through(Implementation {}, Item { first: 7, second: true }) }
"#,
        Ok("42"),
    );
}

#[test]
fn concrete_intersection_arguments_preserve_borrow_and_consume_cleanup() {
    check_stdout(
        "concrete-intersection-ownership",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
interface A { pub func first() -> Int }
interface B { pub func second() -> Int }
type Item implements A, B, Drop { value: Int }
impl Item {
    func first() -> Int { self.value }
    func second() -> Int { self.value }
    func deinit() -> () { println(99) }
}
interface Contract {
    pub func read(value: &A & B) -> Int
    pub func take(value: A & B) -> Int [consume value]
}
type Implementation implements Contract {}
impl Implementation {
    func read(value: &B & A) -> Int {
        value.first() + value.second()
    }
    func take(value: B & A) -> Int [consume value] {
        value.first() + value.second()
    }
}
func through(receiver: &Contract) -> Int {
    let value = Item { value: 21 }
    println(receiver.read(value))
    println(value.first())
    println(receiver.take(move value))
    42
}
func main() -> Int { through(Implementation {}) }
"#,
        "42\n21\n99\n42\n42",
    );
}

#[test]
fn nested_closure_factories_preserve_hidden_borrowers() {
    check(
        "nested-closure-factories",
        r#"
func wrap(keep: func() -> Int, discard: &func() -> Int) -> func() -> Int {
    [move keep] () -> keep()
}
func choose<T>(keep: T, discard: &T) -> T { keep }
func get_factory() -> func(func() -> Int, &func() -> Int) -> func() -> Int { wrap }
func nested(keep: func() -> Int, discard: &func() -> Int) -> func() -> func() -> Int {
    [move keep] () -> { let inner = move keep
        [move inner] () -> inner() }
}
func main() -> Int {
    let left = [21]
    let right = [99]
    let selected = & left[0]
    let ignored = & right[0]
    let keep = [& selected] () -> selected
    let discard = [& ignored] () -> ignored
    let factory = get_factory()
    let chosen = choose(move keep, discard)
    let first = factory(move chosen, discard)
    let outer = nested(move first, discard)
    let reader = outer()
    let change = [& right] () -> right.push(100)
    change()
    reader() + reader()
}
"#,
        Ok("42"),
    );
}

#[test]
fn dynamic_callable_selection_preserves_shared_reference_results() {
    check_stdout(
        "dynamic-callable-selection",
        r#"
func first(left: &Int, right: &[left] Int) -> &[left] Int { & left }
func also_first(left: &Int, right: &[left] Int) -> &[left] Int { & left }
func choose(index: &Int, flag: &Bool) -> Int {
    let left = [21]
    let right = [99]
    let callbacks = branch flag { true -> [first, also_first]
        _ -> [also_first, first] }
    let callback = callbacks[index]
    let selected = callback(& left[0], & right[0])
    right.push(100)
    println(selected)
    21
}
func main() -> Int { choose(0, true) + choose(1, false) }
"#,
        "21\n21\n42",
    );
}

#[test]
fn computed_integer_predicates_preserve_snapshots_and_failures() {
    check(
        "computed-integer-predicates",
        r#"
func choose(a: &Int, limit: &Int) -> Int {
    let values = [10]
    let selected = & values[0]
    let change = (a + 1) * 2 < limit - 1
    branch { change -> values.push(20)
        _ -> () }
    branch { (a + 1) * 2 >= limit - 1 -> selected
        _ -> 0 }
}
func main() -> Int {
    assert(choose(1, 10) == 0)
    assert(choose(5, 10) == 10)
    let value = 3
    let saved = value + 1 > 2
    value = 0
    assert(saved)
    42
}
"#,
        Ok("42"),
    );
    check(
        "computed-integer-predicate-overflow",
        r#"
func compare(value: &Int) -> Bool {
    let saved = value + 1 > 0
    saved
}
func main() -> Bool { compare(9223372036854775807) }
"#,
        Err("overflow"),
    );
}

#[test]
fn library_integer_storage_preserves_scalar_behavior() {
    check(
        "integer-storage",
        r#"
import core.int
import core.int.*
import static core.int.*
type Pair { left: Int, right: Int }
func identity<T>(value: T) -> T [consume value] { value }
func copied(value: &int::Int) -> int::Int { value.copy() }
func update(value: &Int) -> () [mut value] { value = value.copy() + 1
    () }
func main() -> Int {
    let minimum = -9223372036854775807 - 1
    let maximum = 9223372036854775807
    assert(copied(minimum) == minimum)
    assert(copied(maximum) == maximum)
    assert(copied(-1) == -1)
    let values = [identity(20.copy()), 21.copy()]
    update(& values[1])
    let pair = Pair { left: values[0].copy(), right: values[1].copy() }
    let captured = [move pair] () -> pair.left + pair.right
    assert(minimum.as_string() == "-9223372036854775808")
    assert(maximum.as_string() == "9223372036854775807")
    captured()
}
"#,
        Ok("42"),
    );
}

#[test]
fn sequence_collection_contracts_preserve_implementations() {
    check(
        "sequence-collections",
        include_str!("../fixtures/programs/sequence_collections.fos"),
        Ok("42"),
    );
}

#[test]
fn constant_index_callable_selection_preserves_reference_results() {
    check_stdout(
        "constant-callable-index",
        r#"
func first(left: &Int, right: &[left] Int) -> &[left] Int { & left }
func second(left: &Int, right: &[left] Int) -> &[left] Int { & right }
func choose_first() -> () {
    let left = [10]
    let right = [32]
    let callbacks = [first, second]
    let callback = callbacks[0]
    let selected = callback(& left[0], & right[0])
    right.push(99)
    println(selected)
}
func choose_second() -> () {
    let left = [10]
    let right = [32]
    let callbacks = [first, second]
    let selected = callbacks[1](& left[0], & right[0])
    left.push(99)
    println(selected)
}
func main() -> Int { choose_first()
    choose_second()
    42 }
"#,
        "10\n32\n42",
    );
}

#[test]
fn saved_boolean_conditions_preserve_snapshots_and_safe_borrows() {
    check(
        "saved-booleans",
        r#"
func choose(ready: &Bool, allowed: &Bool) -> Int {
    let values = [10]
    let selected = & values[0]
    let can_update = ready && allowed
    branch { can_update -> values.push(20)
        _ -> () }
    branch { not ready || not allowed -> selected
        _ -> 0 }
}
func tick(count: &Int) -> Bool [mut count] {
    count = count + 1
    true
}
func main() -> Int {
    assert(choose(false, false) == 10)
    assert(choose(false, true) == 10)
    assert(choose(true, false) == 10)
    assert(choose(true, true) == 0)
    let ready = true
    let allowed = true
    let snapshot = ready && allowed
    let alias = snapshot
    ready = false
    allowed = false
    assert(snapshot)
    assert(alias)
    let count = 0
    let once = tick(& count) && false
    let skipped = false && tick(& count)
    assert(not once)
    assert(not skipped)
    assert(count == 1)
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn partial_inherited_defaults_preserve_concrete_receivers() {
    check(
        "partial-inherited-defaults",
        include_str!("../fixtures/programs/partial_inherited_defaults.fos"),
        Ok("42"),
    );
}

#[test]
fn grapheme_accessors_work_without_imports() {
    check(
        "implicit-graphemes",
        r#"
func main() -> Int {
    let text = "é👩‍💻"
    let count = [move text] () -> text.length
    assert(count() == 2)
    assert("é!".head == "é")
    assert("é!".rest == "!")
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn grapheme_string_operations_agree_in_both_backends() {
    check(
        "graphemes",
        include_str!("../fixtures/programs/graphemes.fos"),
        Ok("42"),
    );
}

#[test]
fn builtin_sequence_tail_calls_preserve_concrete_types() {
    check(
        "concrete-sequence-tails",
        r#"
import core.string
import core.string.*
import static core.string.*
import core.list
import core.list.*
import static core.list.*
import core.bytes
import core.bytes.*
import static core.bytes.*
import std.sequence
import std.sequence.*
import static std.sequence.*

func tail<T>(values: &Sequence<T>) -> Sequence<T> { values.rest() }
func main() -> Int {
    let text = "Aé!"
    let numbers = [1, 2, 3]
    let octets = "abc".bytes
    assert(text.rest() == text.rest)
    assert(text.rest().rest() == "!")
    assert(numbers.copy_rest() == numbers.copy_rest())
    assert(numbers.copy_rest().copy_rest() == [3])
    assert(octets.rest() == octets.rest)
    assert(octets.rest().hex() == "6263")
    assert("".rest() == "")
    assert(tail(text).head() == "é")
    assert(numbers.copy_rest().copy_head() == 2)
    assert(tail(octets).length() == 2)
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn grapheme_boundaries_conform_to_unicode_in_both_backends() {
    let cases = include_str!("../../tools/unicode/17.0.0/GraphemeBreakTest.txt")
        .lines()
        .map(|line| line.split('#').next().unwrap().trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    assert!(cases.len() > 700);
    let source = include_str!("../fixtures/programs/grapheme_conformance.fos")
        .replace("__CASES__", &cases.join("\\n"));
    check("grapheme-conformance", &source, Ok("42"));
}

#[test]
fn for_loops_agree_in_both_backends() {
    check(
        "for-loops",
        include_str!("../fixtures/programs/for_loops.fos"),
        Ok("42"),
    );
}

#[test]
fn while_loops_agree_in_both_backends() {
    check(
        "while-loops",
        include_str!("../fixtures/programs/while_loops.fos"),
        Ok("42"),
    );
}

#[test]
fn returned_callables_can_be_forwarded_selected_and_nested() {
    check(
        "returned-callables",
        include_str!("../fixtures/programs/returned_callables.fos"),
        Ok("42"),
    );
}

#[test]
fn code_point_arithmetic_promotes_both_operands_to_int() {
    check(
        "code-point-arithmetic",
        r#"
func main() -> Int {
    assert('9' - '0' == 9)
    assert('0' - '9' == -9)
    assert('😀' - 'a' == 128415)
    assert('a' + 'b' == 195)
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn standard_library_sha256_agrees_in_both_backends() {
    check(
        "sha256",
        include_str!("../fixtures/programs/sha256.fos"),
        Ok("42"),
    );
}

#[test]
fn unicode_classification_and_casing_agree_in_both_backends() {
    check(
        "unicode",
        include_str!("../fixtures/programs/unicode.fos"),
        Ok("42"),
    );
}

#[test]
fn unicode_mappings_conform_to_ucd_in_both_backends() {
    check(
        "unicode-conformance",
        include_str!("../fixtures/programs/unicode_conformance.fos"),
        Ok("42"),
    );
}

#[test]
fn collection_contracts_preserve_concrete_implementations() {
    check(
        "collection-contracts",
        include_str!("../fixtures/programs/collection_contracts.fos"),
        Ok("42"),
    );
}

#[test]
fn map_contract_borrows_preserve_storage() {
    check(
        "map-contract-borrow",
        include_str!("../fixtures/programs/map_contract_borrow.fos"),
        Ok("42"),
    );
}

#[test]
fn contract_reference_receivers_preserve_storage() {
    check(
        "contract-reference-receivers",
        include_str!("../fixtures/programs/contract_reference_receivers.fos"),
        Ok("42"),
    );
}

#[test]
fn enum_payload_references_preserve_storage() {
    check(
        "enum-payload-references",
        include_str!("../fixtures/programs/enum_payload_references.fos"),
        Ok("42"),
    );
}

#[test]
fn selected_composition_defaults_agree_in_both_backends() {
    check(
        "selected-generics",
        include_str!("../fixtures/programs/selected_generic_defaults.fos"),
        Ok("42"),
    );
    check(
        "selected-composition",
        include_str!("../fixtures/programs/selected_composition.fos"),
        Ok("42"),
    );
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/composition_defaults");
    let compilation = foster::check_package(path).unwrap();
    check_compilation("default-lexical-scope", &compilation, Ok("42"));
}

#[test]
fn foster_hash_collections_agree_in_both_backends() {
    check(
        "hash-collections",
        include_str!("../fixtures/programs/hash_collections.fos"),
        Ok("42"),
    );
}

#[test]
fn implicit_unit_results_agree_in_both_backends() {
    check(
        "unit-results",
        include_str!("../fixtures/programs/unit_results.fos"),
        Ok("42"),
    );
}

#[test]
fn foster_library_loops_slices_and_builders_agree() {
    check(
        "library-algorithms",
        include_str!("../fixtures/programs/library_algorithms.fos"),
        Ok("42"),
    );
}

#[test]
fn explicit_list_copy_and_borrow_agree_in_both_backends() {
    check(
        "list-at-result",
        r#"
import core.option.Option
import core.list
import core.list.*
import static core.list.*
import core.copy
import core.copy.*
import static core.copy.*
import core.result
import core.result.*
import static core.result.*
type Plain { value: Int }
type Item implements Copy { value: Int }
impl Item {
    func copy() -> Self { Item { value: self.value + 1 } }
}
func checked(values: &List<Int>, index: &Int) -> Option<Int> {
    let value = try<Some> values.copy_at(index)
    Option.Some(value + 1)
}
func main() -> Bool {
    assert([41].copy_at(0) == Option.Some(41))
    assert([41].copy_at(-1) == Option.None)
    assert([41].copy_at(1) == Option.None)
    assert(checked([41], 0) == Option.Some(42))
    assert(checked([], 0) == Option.None)
    assert([Plain { value: 1 }].borrow(0).present?())
    assert([Plain { value: 1 }].borrow(9).absent?())
    assert([Item { value: 41 }].copy_at(0) == Option.Some(Item { value: 42 }))
    assert(["hello"].copy_at(0) == Option.Some("hello"))
    true
}
"#,
        Ok("true"),
    );
}

struct Scratch(std::path::PathBuf);

#[test]
fn destructors_follow_ownership_and_run_before_fields() {
    check_stdout(
        "deinit",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
import core.copy
import core.copy.*
import static core.copy.*
type Tracked implements Drop, Copy { id: Int }
impl Tracked {
    func copy() -> Self { Tracked { id: self.id + 10 } }
    func deinit() -> () { println(self.id) }
}
type Outer implements Drop { child: Tracked }
impl Outer { func deinit() -> () { println(100) } }
func finish_value(value: Tracked) -> () [consume value] { println(200) }
func scope() -> () {
    let value = Tracked { id: 1 }
    let copied = value.copy()
    finish_value(move copied)
    println(300)
    let moved = value
    println(moved.id)
    ()
}
func main() -> Int {
    scope()
    let outer = Outer { child: Tracked { id: 2 } }
    println(400)
    42
}
"#,
        "200\n11\n300\n1\n1\n400\n100\n2\n42",
    );
}

fn check_stdout(name: &str, source: &str, expected: &str) {
    check_process_output(name, source, expected, None);
}

#[test]
fn checked_arithmetic_failures_clean_staged_arguments_without_invoking_callee() {
    for (name, expression, message) in [
        ("add", "maximum + one", "overflow"),
        ("subtract", "minimum - one", "overflow"),
        ("multiply", "maximum * two", "overflow"),
        ("divide", "one / zero", "division"),
        ("divide-overflow", "minimum / negative_one", "division"),
        ("negate", "-minimum", "overflow"),
        ("shift-left", "Byte.unchecked(1) << eight", "shift"),
        ("shift-right", "Byte.unchecked(1) >> negative_one", "shift"),
    ] {
        let source = r#"
import core.drop
import core.drop.*
import static core.drop.*
import core.byte
import core.byte.*
import static core.byte.*
type Item implements Drop { id: Int }
impl Item {
    func deinit() -> () { println(self.id) }
    func receive(argument: Item, value: &Int, later: Item) -> Int [consume self, consume argument, consume later] {
        println(999)
        value
    }
}
func make(id: &Int) -> Item { println(id + 10)
    Item { id: id }
}
func evaluate(maximum: &Int, minimum: &Int, one: &Int, two: &Int, zero: &Int, negative_one: &Int, eight: &Int) -> Int {
    let owner = Item { id: 3 }
    make(1).receive(make(2), __EXPRESSION__, make(4))
}
func main() -> Int { evaluate(9223372036854775807, -9223372036854775807 - 1, 1, 2, 0, -1, 8) }
"#.replace("__EXPRESSION__", expression);
        check_process_output(
            &format!("arithmetic-cleanup-{name}"),
            &source,
            "11\n12\n2\n1\n3",
            Some(message),
        );
    }
}

fn check_process_output(name: &str, source: &str, expected: &str, failure: Option<&str>) {
    let compilation = foster::compile(source).unwrap();
    let prepared = native::prepare(&compilation).unwrap();
    let scratch = Scratch::new(name);
    for optimize in [false, true] {
        let bytecode =
            vm::compile_with_options(&compilation, vm::CompileOptions { optimize }).unwrap();
        let path = scratch.0.join(format!("program-{optimize}.fbc"));
        std::fs::write(&path, vm::encode_program(&bytecode).unwrap()).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_foster"))
            .arg("run")
            .arg(path)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            failure.is_none(),
            "VM {name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if let Some(message) = failure {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(message),
                "VM {name}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .replace("\r\n", "\n")
                .trim(),
            expected,
            "VM {name}, optimize={optimize}"
        );
        let path = scratch.0.join(format!(
            "program-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        prepared
            .build_executable(&path, native::CompileOptions { optimize })
            .unwrap();
        let output = std::process::Command::new(path).output().unwrap();
        assert_eq!(
            output.status.success(),
            failure.is_none(),
            "native {name}, optimize={optimize}, status={}: {}\nstdout: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        if let Some(message) = failure {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(message),
                "native {name}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .replace("\r\n", "\n")
                .trim(),
            expected,
            "native {name}, optimize={optimize}"
        );
    }
}

#[test]
fn destructors_handle_replacement_branches_and_loop_exits() {
    check_stdout(
        "deinit-control-flow",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
func finish_value(value: Item) -> () [consume value] { println(60) }
func early() -> () { let item = Item { id: 7 }
 return () if true
 () }
func main() -> Int {
    let item = Item { id: 1 }
    println(10)
    item = Item { id: 2 }
    println(20)
    branch { true -> { let inner = Item { id: 3 }
 println(30)
 () }
 _ -> () }
    let index = 0
    loop {
        let inner = Item { id: 4 + index }
        index = index + 1
        continue if index == 1
        break
    }
    finish_value(Item { id: 6 })
    early()
    println(80)
    42
}
"#,
        "10\n1\n20\n30\n3\n4\n5\n60\n6\n7\n80\n2\n42",
    );
}

#[test]
fn list_at_copy_results_have_independent_cleanup() {
    check_stdout(
        "deinit-list-copy",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
import core.copy
import core.copy.*
import static core.copy.*
import core.option.Option
import core.list
import core.list.*
import static core.list.*
import core.result
import core.result.*
import static core.result.*
type Item implements Drop, Copy { id: Int }
impl Item {
    func copy() -> Self { Item { id: self.id + 10 } }
    func deinit() -> () { println(self.id) }
}
type Resource implements Drop { id: Int }
impl Resource { func deinit() -> () { println(self.id) } }
func read_first<T & Copy>(values: &List<T>) -> Option<T> { values.copy_at(0) }
func main() -> Int {
    let values = [Item { id: 1 }]
    let resources = [Resource { id: 2 }]
    assert(resources.borrow(0).present?())
    branch read_first(values) {
        Option.Some(copied) -> { assert(copied.id == 11)
 println(30)
 () }
        Option.None -> { assert(false)
 () }
    }
    println(50)
    42
}
"#,
        "30\n11\n50\n2\n1\n42",
    );
}

#[test]
fn enum_destructors_observe_the_live_payload() {
    check_stdout(
        "deinit-enum",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
enum Choice = Value(Int) | Empty implements Drop
impl Choice {
    func deinit() -> () {
        branch self { Choice.Value(value) -> println(value)
 Choice.Empty -> println(0) }
    }
}
func main() -> Int {
    let first = Choice.Value(1)
    let second = Choice.Empty
    println(10)
    42
}
"#,
        "10\n0\n1\n42",
    );
}

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "foster-parity-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn check(name: &str, source: &str, expected: Result<&str, &str>) {
    let compilation = foster::compile(source).unwrap();
    check_compilation(name, &compilation, expected);
}

#[test]
fn tcp_connections_close_on_return_try_failure_and_runtime_failure() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let source = format!(
        r#"
import std.net.tcp
import std.net.tcp.*
import static std.net.tcp.*
import core.result
import core.result.*
import static core.result.*
type Worker {{}}
func fail() -> Result<(), NetworkError> {{
    Result.Error(NetworkError {{ operation: "test", message: "expected" }})
}}
func use_socket(connection: Connection, mode: &Int) -> Result<(), NetworkError> [consume connection] {{
    try connection.write_text("ping")
    branch {{
        mode == 1 -> {{
            try fail()
            ()
        }}
        mode == 2 -> {{
            try (move connection).close()
            ()
        }}
        mode == 3 -> {{
            let values = [1]
            assert(values[mode] == 1)
            ()
        }}
        _ -> ()
    }}
    Result.Ok(())
}}
impl Worker {{
    func execute(mode: &Int) -> Result<(), NetworkError> {{
        let connection = try tcp::connect("127.0.0.1", {port})
        use_socket(move connection, mode)
    }}
}}
func observe() -> Result<String, NetworkError> {{
    let connection = try tcp::connect("127.0.0.1", {port})
    try connection.set_timeout(5000)
    let response = ""
    loop {{
        // TCP reads can split a write; deliberately collect several chunks.
        let chunk = try connection.read_text(2)
        break if chunk == ""
        response = response + chunk
    }}
    Result.Ok(response)
}}
func main() -> Bool {{
    let mode = 0
    loop {{
        break if mode == 4
        let worker = remote Worker {{}}
        let outcome = await worker.execute(mode)
        assert(outcome.error?() == (mode == 3), "unexpected remote outcome")
        assert(observe() == Result.Ok("closed"), "connection close was not observed")
        mode = mode + 1
    }}
    true
}}
"#
    );
    let compilation = foster::compile(&source).unwrap();
    let prepared = native::prepare(&compilation).unwrap();
    let scratch = Scratch::new("tcp-drop");
    for optimize in [false, true] {
        // Compilation can exceed the server's accept deadline under parallel CI load.
        // Prepare both backends before starting the server's I/O timeouts.
        let program = vm::compile_with_options(&compilation, vm::CompileOptions { optimize })
            .unwrap()
            .into_verified()
            .unwrap();
        let executable = scratch
            .0
            .join(format!("tcp-{optimize}{}", std::env::consts::EXE_SUFFIX));
        prepared
            .build_executable(&executable, native::CompileOptions { optimize })
            .unwrap();
        for native_run in [false, true] {
            let server_socket = listener.try_clone().unwrap();
            let server = std::thread::spawn(move || -> std::io::Result<()> {
                let accept = || {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    loop {
                        match server_socket.accept() {
                            Ok((stream, _)) => return Ok(stream),
                            Err(error)
                                if error.kind() == std::io::ErrorKind::WouldBlock
                                    && Instant::now() < deadline =>
                            {
                                std::thread::sleep(Duration::from_millis(5))
                            }
                            Err(error) => return Err(error),
                        }
                    }
                };
                for _ in 0..4 {
                    let mut stream = accept()?;
                    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                    let mut ping = [0; 4];
                    stream.read_exact(&mut ping)?;
                    assert_eq!(&ping, b"ping");
                    let mut byte = [0];
                    assert_eq!(
                        stream.read(&mut byte)?,
                        0,
                        "socket should close before the next connection"
                    );
                    let mut observer = accept()?;
                    observer.write_all(b"closed")?;
                }
                Ok(())
            });
            let result = if native_run {
                let output = std::process::Command::new(&executable).output().unwrap();
                (
                    output.status.success(),
                    String::from_utf8_lossy(&output.stdout).trim().to_owned(),
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                )
            } else {
                match vm::Machine::new(&program).run_main() {
                    Ok(value) => (true, value.to_string(), String::new()),
                    Err(error) => (false, String::new(), error.to_string()),
                }
            };
            let server_result = server.join().unwrap();
            assert!(
                server_result.is_ok(),
                "native={native_run}, optimize={optimize}: TCP server failed: {server_result:?}"
            );
            assert!(
                result.0,
                "native={native_run}, optimize={optimize}: {}",
                result.2
            );
            assert_eq!(result.1, "true");
        }
    }
}

#[test]
fn tcp_listeners_release_the_port_and_borrows_preserve_the_owner() {
    let reservation = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = reservation.local_addr().unwrap().port();
    drop(reservation);
    check(
        "tcp-listener-drop",
        &format!(
            r#"
import std.net.tcp
import std.net.tcp.*
import static std.net.tcp.*
import core.result
import core.result.*
import static core.result.*
func borrowed(listener: &Listener) -> Bool {{
    assert(listener.location.port() == {port})
    tcp::listen("127.0.0.1", {port}).error?()
}}
func lifetime(explicit: &Bool) -> Result<(), NetworkError> {{
    let listener = try tcp::listen("127.0.0.1", {port})
    assert(borrowed(listener))
    branch {{
        explicit -> {{ try (move listener).close()
            () }}
        _ -> ()
    }}
    Result.Ok(())
}}
func main() -> Bool {{
    assert(lifetime(false).success?())
    assert(lifetime(false).success?())
    assert(lifetime(true).success?())
    lifetime(false).success?()
}}
"#
        ),
        Ok("true"),
    );
}

fn check_compilation(
    name: &str,
    compilation: &foster::compiler::Compilation,
    expected: Result<&str, &str>,
) {
    let prepared = native::prepare(compilation).unwrap();
    let scratch = Scratch::new(name);
    for optimize in [false, true] {
        let result = vm::run_with_options(compilation, vm::CompileOptions { optimize });
        match expected {
            Ok(value) => assert_eq!(
                result.unwrap().to_string(),
                value,
                "VM {name}, optimize={optimize}"
            ),
            Err(message) => assert!(
                result.unwrap_err().to_string().contains(message),
                "VM {name}"
            ),
        }
        let executable = scratch.0.join(format!(
            "program-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        prepared
            .build_executable(&executable, native::CompileOptions { optimize })
            .unwrap();
        let output = std::process::Command::new(executable).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        match expected {
            Ok(value) => {
                assert!(
                    output.status.success(),
                    "native {name}, optimize={optimize}: {stderr}"
                );
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout).trim(),
                    value,
                    "native {name}, optimize={optimize}"
                );
            }
            Err(message) => {
                assert!(
                    !output.status.success(),
                    "native {name} unexpectedly succeeded"
                );
                assert!(stderr.contains(message), "native {name}: {stderr}");
            }
        }
    }
}

#[test]
fn collection_cursors_release_visited_and_unvisited_values_on_failure() {
    check_process_output(
        "cursor-cleanup",
        r#"
import std.iter
import std.iter.*
import static std.iter.*
import core.option
import core.option.*
import static core.option.*
import core.drop
import core.drop.*
import static core.drop.*
type Held implements Drop { id: Int }
impl Held { func deinit() -> () { println(self.id) } }
func main() -> Int {
    let cursor = [Held { id: 1 }, Held { id: 2 }].into_iterator()
    branch cursor.next() {
        Option.Some(value) -> { assert(value.id == 1) }
        Option.None -> { assert(false) }
    }
    assert(false, "cursor failure")
    0
}
"#,
        "1\n2",
        Some("cursor failure"),
    );
}

#[test]
fn collection_cursors_preserve_snapshots_and_decode_utf8() {
    check(
        "collection-cursors",
        r#"
import core.copy.Copy
import std.iter
import std.iter.*
import static std.iter.*
import std.iter.map
import std.iter.map.*
import static std.iter.map.*
import std.iter.take
import std.iter.take.*
import static std.iter.take.*
import core.option
import core.option.*
import static core.option.*
import core.string
import core.string.*
import static core.string.*
import core.byte
import core.byte.*
import static core.byte.*
func saved() -> Iterator<String> {
    let source = ["first", "second"]
    source.copy_iterator()
}
func empty_list() -> List<Int> { [] }
func main() -> Bool {
    let source = [1, 2, 3]
    let first = source.copy_iterator()
    let second = source.copy_iterator()
    source.push(4)
    source[0] = 99
    assert(first.next() == Option.Some(1))
    assert(iter::collect(second) == [1, 2, 3])
    assert(iter::collect(first) == [2, 3])
    assert(first.next() == Option.None)
    assert(first.next() == Option.None)
    assert(source == [99, 2, 3, 4])
    assert(iter::collect(saved()) == ["first", "second"])
    assert(iter::borrow_count(empty_list().iterator()) == 0)
    let text = "aλ€🦀"
    let letters = text.iterator()
    let other = text.iterator()
    text = "changed"
    assert(letters.next() == Option.Some("a"))
    assert(letters.next() == Option.Some("λ"))
    assert(letters.next() == Option.Some("€"))
    assert(letters.next() == Option.Some("🦀"))
    assert(letters.next() == Option.None)
    assert(letters.next() == Option.None)
    assert(iter::collect(other) == ["a", "λ", "€", "🦀"])
    assert(iter::count("".iterator()) == 0)
    assert(iter::collect(take::take(map::map("aλ€🦀".iterator(), (value: String) -> value), 3)) == ["a", "λ", "€"])
    let octets = "ab".bytes.iterator()
    assert(octets.next() == Option.Some(Byte.unchecked(97)))
    assert(octets.next() == Option.Some(Byte.unchecked(98)))
    assert(octets.next() == Option.None)
    assert(iter::count("".bytes.iterator()) == 0)
    true
}
"#,
        Ok("true"),
    );
}

#[test]
fn generic_sequence_iterators_dispatch_all_builtin_representations() {
    check(
        "sequence-iterators",
        r#"
import core.copy.Copy
import std.iter
import std.iter.*
import static std.iter.*
import core.option
import core.option.*
import static core.option.*
import core.bytes
import core.bytes.*
import static core.bytes.*
import core.byte
import core.byte.*
import static core.byte.*
import std.iter.map
import std.iter.map.*
import static std.iter.map.*
import std.iter.filter
import std.iter.filter.*
import static std.iter.filter.*
import std.iter.skip
import std.iter.skip.*
import static std.iter.skip.*
import std.iter.take
import std.iter.take.*
import static std.iter.take.*
func iterator<T & Copy>(values: Sequence<T>) -> Iterator<T> [consume values] {
    iter::copy_from_sequence(move values)
}
func main() -> Bool {
    let numbers = [7, 8].into_iterator()
    assert(numbers.next() == Option.Some(7))
    assert(numbers.next() == Option.Some(8))
    assert(numbers.next() == Option.None)
    assert(numbers.next() == Option.None)
    let text = iterator("λ🦀")
    assert(text.next() == Option.Some("λ"))
    assert(text.next() == Option.Some("🦀"))
    assert(text.next() == Option.None)
    let characters = ['λ', '🦀'].into_iterator()
    assert(iter::collect(characters) == ['λ', '🦀'])
    let octets = iterator("ab".bytes)
    assert(octets.next() == Option.Some(Byte.unchecked(97)))
    assert(octets.next() == Option.Some(Byte.unchecked(98)))
    assert(octets.next() == Option.None)
    let values = [1, 2, 3]
    let first = values.copy_iterator()
    let second = values.copy_iterator()
    assert(first.next() == Option.Some(1))
    assert(second.next() == Option.Some(1))
    assert(iter::count(first) == 2)
    assert(iter::count(second) == 2)
    assert(values == [1, 2, 3])
    let words = ["one", "two"].into_iterator()
    assert(iter::collect(words) == ["one", "two"])
    assert(iter::count(iterator("")) == 0)
    let pipeline = iter::collect(take::take(skip::skip(filter::filter(map::map([1, 2, 3, 4, 5].into_iterator(), (value: &Int) -> value * 2), (value: &Int) -> value > 4), 1), 2))
    assert(pipeline == [8, 10])
    true
}
"#,
        Ok("true"),
    );
}

#[test]
fn generic_sequence_user_accessors_can_change_tail_representation() {
    check(
        "sequence-user-accessors",
        r#"
import core.copy.Copy
import std.iter
import std.iter.*
import static std.iter.*
import std.sequence
import std.sequence.*
import static std.sequence.*
import core.string
import core.string.*
import static core.string.*
type TextSlice implements Sequence<String> { text: String }
impl TextSlice {
    func empty?() -> Bool { self.text.empty? }
    func length() -> Int { self.text.length }
    func head() -> String { self.text.head }
    func rest() -> String { self.text.rest }
}
func letters(values: Sequence<String>) -> List<String> [consume values] {
    let cursor = iter::copy_from_sequence(move values)
    iter::collect(cursor)
}
func measure<T>(values: &Sequence<T>) -> Int { values.length() }
func main() -> Bool {
    assert(letters(TextSlice { text: "λ🦀!" }) == ["λ", "🦀", "!"])
    assert(letters(TextSlice { text: "" }) == "".graphemes())
    assert(letters(TextSlice { text: "ab" }) == ["a", "b"])
    assert(measure(TextSlice { text: "λ🦀!" }) == 3)
    assert(measure("ab".bytes) == 2)
    assert(sequence::count("banana".graphemes(), (value: &String) -> value == "a") == 3)
    assert(sequence::count([1, 2, 3], (value: &Int) -> value > 1) == 2)
    true
}
"#,
        Ok("true"),
    );
}

#[test]
fn generic_sequence_failure_releases_the_callers_values() {
    check_process_output(
        "sequence-failure",
        r#"
import std.iter
import std.iter.*
import static std.iter.*
import std.iter.map
import std.iter.map.*
import static std.iter.map.*
import core.drop
import core.drop.*
import static core.drop.*
type Held implements Drop { text: String }
impl Held { func deinit() -> () { println(self.text) } }
func main() -> Int {
    let held = Held { text: "cleaned" }
    let cursor = map::map([1, 2, 3].into_iterator(), (value: &Int) -> {
        assert(value < 2, "sequence failure")
        value
    })
    iter::collect(cursor)
    0
}
"#,
        "cleaned",
        Some("sequence failure"),
    );
}

#[test]
fn aggregates_compare_by_value() {
    check(
        "equality",
        r#"
import core.list
import core.list.*
import static core.list.*
type Point { x: Int, label: String }
enum Choice = Number(Int) | Text(String) | Empty
func empty() -> List<Int> { [] }
func main() -> Bool {
    assert(Point { x: 1, label: "a" } == Point { x: 1, label: "a" })
    assert(Point { x: 1, label: "a" } != Point { x: 2, label: "a" })
    assert([1, 2] == [1, 2])
    assert([1, 2] != [1, 3])
    assert([1] != [1, 2])
    assert(Choice.Number(1) == Choice.Number(1))
    assert(Choice.Number(1) != Choice.Number(2))
    assert(Choice.Empty == Choice.Empty)
    assert(Choice.Number(1) != Choice.Empty)
    assert([Choice.Text("abc")] == [Choice.Text("a" + "bc")])
    assert([[1], [2]] == [[1], [2]])
    assert([0.0] == [-0.0])
    assert(empty() == empty())
    assert("abc".bytes == ("a" + "bc").bytes)
    assert("abc".bytes != "abd".bytes)
    assert([Point { x: 1, label: "a" }].contains?(Point { x: 1, label: "a" }))
    let nan = 0.0 / 0.0
    assert([nan] != [nan])
    let values = [1, 2]
    values[0] = 3
    values == [3, 2]
}
"#,
        Ok("true"),
    );
}

#[test]
fn assignment_evaluates_the_value_before_the_destination() {
    check(
        "assignment-order",
        r#"
type Trace { value: Int }

impl Trace {
    func mark(digit: &Int) -> Int [mut self.value] {
        self.value = self.value * 10 + digit
        digit
    }
}

func main() -> Int {
    let trace = Trace { value: 0 }
    let values = [0]
    values[trace.mark(2) - 2] = trace.mark(1)
    trace.value * 100 + values[0]
}
"#,
        Ok("1201"),
    );
}

#[test]
fn calls_aggregates_projections_and_branches_follow_source_order() {
    check(
        "evaluation-order",
        r#"
type Trace { value: Int }
type Sink {}
type Pair { a: Int, z: Int }

impl Trace {
    func mark(digit: &Int) -> Int [mut self.value] {
        self.value = self.value * 10 + digit
        digit
    }

    func reset() -> () [mut self.value] {
        self.value = 0
        ()
    }
}
func combine(left: &Int, right: &Int) -> Int { left * 10 + right }

impl Trace {
    func callable() -> func(&Int, &Int) -> Int [mut self.value] {
        self.mark(1)
        combine
    }

    func sink() -> Sink [mut self.value] {
        self.mark(1)
        Sink {}
    }
}

impl Sink {
    func accept(value: &Int) -> Int { value }
}

impl Trace {
    func values() -> List<Int> [mut self.value] {
        self.mark(1)
        [7]
    }

    func record(digit: &Int, answer: &Bool) -> Bool [mut self.value] {
        self.mark(digit)
        answer
    }
}

func main() -> Int {
    let trace = Trace { value: 0 }

    assert(combine(trace.mark(1), trace.mark(2)) == 12)
    assert(trace.value == 12)

    trace.reset()
    assert(trace.callable()(trace.mark(2), trace.mark(3)) == 23)
    assert(trace.value == 123)

    trace.reset()
    assert(trace.sink().accept(trace.mark(2)) == 2)
    assert(trace.value == 12)

    trace.reset()
    let values = [trace.mark(1), trace.mark(2)]
    assert(values == [1, 2] && trace.value == 12)

    trace.reset()
    let pair = Pair { z: trace.mark(1), a: trace.mark(2) }
    assert(pair.z == 1 && pair.a == 2 && trace.value == 12)

    trace.reset()
    assert(trace.mark(1) * 10 + trace.mark(2) == 12)
    assert(trace.value == 12)

    trace.reset()
    assert(trace.values()[trace.mark(2) - 2] == 7)
    assert(trace.value == 12)

    trace.reset()
    let selected = branch {
        trace.record(1, false) -> 0
        trace.record(2, true) -> 7
        _ -> 9
    }
    assert(selected == 7 && trace.value == 12)
    trace.value
}
"#,
        Ok("12"),
    );
}

#[test]
fn partial_application_captures_operands_once_in_source_order() {
    check(
        "partial-application-timing",
        r#"
type Trace { value: Int }
type Sink {}

impl Trace {
    func mark(digit: &Int) -> Int [mut self.value] {
        self.value = self.value * 10 + digit
        digit
    }

    func reset() -> () [mut self.value] {
        self.value = 0
        ()
    }
}

func combine(left: &Int, middle: &Int, right: &Int) -> Int {
    left * 100 + middle * 10 + right
}

impl Trace {
    func callable() -> func(&Int, &Int, &Int) -> Int [mut self.value] {
        self.mark(1)
        combine
    }

    func sink() -> Sink [mut self.value] {
        self.mark(1)
        Sink {}
    }
}

impl Sink {
    func accept(prefix: &Int, value: &Int) -> Int { prefix * 10 + value }
}

func main() -> Int {
    let trace = Trace { value: 0 }
    let combine_middle = trace.callable()(trace.mark(2), _, trace.mark(3))
    assert(trace.value == 123)
    assert(combine_middle(4) == 243)
    assert(combine_middle(5) == 253)
    assert(trace.value == 123)

    trace.reset()
    let accept_value = trace.sink().accept(trace.mark(2), _)
    assert(trace.value == 12)
    assert(accept_value(7) == 27)
    assert(trace.value == 12)

    let make_code_point = from_code_point(_)
    assert(make_code_point(65) == 'A')
    trace.value
}
"#,
        Ok("12"),
    );
}

#[test]
fn borrowed_temporaries_share_the_complete_full_expression() {
    check(
        "full-expression-temporaries",
        r#"
func make(value: &Int) -> Int { value }

func combine(first: &Int, second: &Int) -> Int {
    first * 10 + second
}

func main() -> Int {
    combine(& (make(4)), & (make(2)))
}
"#,
        Ok("42"),
    );
}

#[test]
fn minimum_integer_negation_is_a_language_error() {
    check(
        "negation",
        "func main() -> Int { let value = -9223372036854775807 - 1\n -value }",
        Err("overflow"),
    );
}

#[test]
fn assertions_are_language_errors() {
    check(
        "assertion",
        "func main() { assert(false, \"parity failure\") }",
        Err("parity failure"),
    );
}

#[test]
fn ownership_and_remote_ordering_agree() {
    check(
        "ownership-remote",
        r#"
import core.result as outcomes
import core.result.*
import static core.result.*

type Counter { value: Int }
impl Counter {
    func increment(amount: &Int) -> Int [mut self] {
        self.value = self.value + amount
        self.value
    }
}
func set(value: &Int, replacement: &Int) -> Int [mut value] {
    value = replacement
}
func take(value: String) -> () [consume value] { () }
func main() -> Int {
    let text = "before"
    take(move text)
    text = "after"
    assert(text == "after", "text assignment")
    let values = [0, 2]
    set(& values[0], 40)
    assert(values == [40, 2], "reference assignment")
    let worker = remote Counter { value: 0 }
    let first = worker.increment(20)
    let second = worker.increment(2)
    (await first).unwrap_or(0) + (await second).unwrap_or(0)
}
"#,
        Ok("42"),
    );
}

#[test]
fn generic_calls_preserve_values() {
    check(
        "generics",
        r#"
type Echo<T> { value: T }
impl<T> Echo<T> {
    func get() -> T { self.value }
}
func identity<T>(value: T) -> T { value }
func main() -> Bool { identity(Echo { value: true }.get()) }
"#,
        Ok("true"),
    );
}

#[test]
fn generic_remote_calls_preserve_logical_types() {
    check(
        "remote-generics",
        r#"
import core.result as outcomes
import core.result.*
import static core.result.*

type Echo {}
impl Echo {
    func identity<T>(value: T) -> T { value }
    func tag<T>(value: &T) -> Int { 1 }
}
func main() -> Int {
    let worker = remote Echo {}
    let number = (await worker.identity(41)).unwrap_or(0)
    let tag = (await worker.tag(:hello)).unwrap_or(0)
    assert((await worker.identity(:hello)).unwrap_or(:fallback) == :hello)
    number + tag
}
"#,
        Ok("42"),
    );
}

#[test]
fn nested_remote_awaits_preserve_native_frames_and_owned_values() {
    check(
        "nested-remote-awaits",
        include_str!("../fixtures/programs/native_virtual_threads.fos"),
        Ok("42"),
    );
}

#[test]
fn verifier_rejects_inconsistent_specialized_call_results() {
    for source in [
        "type Echo<T> { value: T }\nimpl Echo<T> {\n    func get() -> T { self.value }\n}\nfunc main() -> Bool { Echo { value: true }.get() }",
        "func identity<T>(value: T) -> T { value }\nfunc main() -> Bool { identity(true) }",
    ] {
        let compilation = foster::compile(source).unwrap();
        let mut program =
            vm::compile_with_options(&compilation, vm::CompileOptions { optimize: false }).unwrap();
        assert!(vm::verify(&program).is_ok());
        assert!(vm::decode_program(&vm::encode_program(&program).unwrap()).is_ok());
        program
            .functions
            .get_mut(&program.metadata.main.unwrap())
            .unwrap()
            .result_type = foster::codegen::types::ExecutableType::Integer;
        assert!(
            vm::verify(&program).is_err(),
            "{:#?}",
            program.functions[&program.metadata.main.unwrap()]
        );
        assert!(vm::encode_program(&program).is_err());
    }
}

#[test]
fn remote_failures_are_contained_sticky_and_typed() {
    check(
        "remote-failure",
        r#"
import core.result
import core.result.*
import static core.result.*
import core.remote_error
import core.remote_error.*
import static core.remote_error.*
type Worker { value: Int }
impl Worker {
    func good() -> Int { self.value }
    func domain() -> Result<Int, String> { Result.Error("domain") }
    func fail() -> Int {
        self.value = 9
        assert(false, "worker failed")
        self.value = 100
        100
    }
    func later(text: String) -> String [consume text] { text }
}
func main() -> Int {
    let worker = remote Worker { value: 42 }
    let completed = worker.good()
    let domain = await worker.domain()
    assert(domain == Result.Ok(Result.Error("domain")))
    let failed = worker.fail()
    let queued = worker.later("queued")
    let failure = await failed
    assert(failure == Result.Error(RemoteError.Failed("assertion failed: worker failed")))
    assert((await queued).error?())
    assert((await worker.later("later")).error?())
    assert((await completed) == Result.Ok(42))
    let healthy = remote Worker { value: 7 }
    assert((await healthy.good()) == Result.Ok(7))
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn discarded_remote_requests_require_completion_before_owner_exit() {
    let error = foster::compile(
        r#"
 type Worker {}
 impl Worker { func fail() -> () { assert(false) } }
 func main() -> Int { let worker = remote Worker {}
 worker.fail()
 42 }
 "#,
    )
    .expect_err("discarded request was accepted");
    assert_eq!(error.code.as_deref(), Some("E0730"));
}

#[test]
fn completed_remote_outcomes_outlive_the_owner_and_receiver_cleanup() {
    check_stdout(
        "remote-completed",
        r#"
import core.result
import core.result.*
import static core.result.*
import core.remote_error
import core.remote_error.*
import static core.remote_error.*
import core.drop
import core.drop.*
import static core.drop.*
type Held implements Drop {}
impl Held { func deinit() -> () { println("closed") } }
type Worker { held: Held }
impl Worker { func value() -> Int { 42 } }
func completed() -> Future<Result<Int, RemoteError>> {
    let worker = remote Worker { held: Held {} }
    let earlier = worker.value()
    await worker.value()
    earlier
}
func main() -> Int { (await completed()).unwrap_or(0) }
"#,
        "closed\n42",
    );
}

#[test]
fn vm_remote_shutdown_resolves_pending_futures_without_draining() {
    let compilation = foster::compile(
        r#"
import core.result
import core.result.*
import static core.result.*
import core.remote_error
import core.remote_error.*
import static core.remote_error.*
type Worker {}
impl Worker {
    func barrier() -> Int { 0 }
    func forever() -> Int { loop {}
0 }
    func queued() -> Int { assert(false, "queued work started")
0 }
}
type Job {
    owner: Remote<Worker>
    running: Future<Result<Int, RemoteError>>
    queued: Future<Result<Int, RemoteError>>
}
func start() -> Job {
    let worker = remote Worker {}
    let running = worker.forever()
    let queued = worker.queued()
    await worker.barrier()
    Job { owner: move worker, running: move running, queued: move queued }
}
func finish(worker: Remote<Worker>) -> () [consume worker] { () }
func main() -> Bool {
    let job = start()
    let running = move job.running
    let queued = move job.queued
    finish(move job.owner)
    assert((await running) == Result.Error(RemoteError.Shutdown))
    assert((await queued) == Result.Error(RemoteError.Shutdown))
    true
}
"#,
    )
    .unwrap();
    // Exercise the runtime backstop using editable bytecode, then verify it again.
    // Checked HIR and its ownership evidence must remain immutable. Native shutdown
    // is covered directly by the native runtime's owner-shutdown test.
    for optimize in [false, true] {
        let mut program =
            vm::compile_with_options(&compilation, vm::CompileOptions { optimize }).unwrap();
        let unit = u16::try_from(program.metadata.constants.len()).unwrap();
        program.metadata.constants.push(vm::Constant::Unit);
        let resolvers = program
            .functions
            .iter()
            .filter_map(|(id, f)| f.name.ends_with(".resolve").then_some(*id))
            .collect::<Vec<_>>();
        let start = program
            .functions
            .values_mut()
            .find(|f| f.name == "start")
            .unwrap();
        let mut removed = 0;
        for instruction in start.body.instructions_mut() {
            let destination = match instruction {
                vm::Instruction::Await { destination, .. } => Some(*destination),
                vm::Instruction::CallMethod {
                    destination,
                    function,
                    ..
                } if resolvers.contains(function) => Some(*destination),
                _ => None,
            };
            if let Some(destination) = destination {
                *instruction = vm::Instruction::LoadConstant {
                    destination,
                    constant: unit,
                };
                removed += 1;
            }
        }
        assert_eq!(removed, 1);
        let program = program.into_verified().unwrap();
        assert_eq!(
            vm::Machine::new(&program).run_main().unwrap(),
            vm::Value::Bool(true)
        );
    }
}

#[test]
fn remote_runtime_failures_stop_nested_execution() {
    for (name, result_type, expression) in [
        ("overflow", "Int", "9223372036854775807 + value"),
        ("division", "Int", "value / 0"),
        ("shift", "Byte", "Byte.unchecked(value) << 8"),
        ("bounds", "Int", "[value][9]"),
        ("text-head", "String", "\"\".head"),
        ("code-point", "CodePoint", "from_code_point(1114112)"),
        ("byte", "Byte", "Byte.unchecked(256)"),
        ("float", "Float", "parse_float(\"invalid\")"),
    ] {
        let source = format!(
            r#"
import core.result as outcomes
import core.result.*
import static core.result.*

import core.byte
import core.byte.*
import static core.byte.*
import core.float
import core.float.*
import static core.float.*
func nested(value: &Int) -> {result_type} {{ {expression} }}
type Worker {{}}
impl Worker {{
    func fail() -> {result_type} {{
        let value = nested(1)
        println("must not continue after failure")
        value
    }}
}}
func main() -> Bool {{
    assert((Byte.unchecked(1) << 7).int == 128)
    let worker = remote Worker {{}}
    (await worker.fail()).error?()
}}
"#
        );
        check(&format!("remote-{name}"), &source, Ok("true"));
    }
}

#[test]
fn borrowed_remote_failure_releases_access_and_remains_terminal() {
    check(
        "borrowed-remote-failure",
        r#"
import core.result
import core.result.*
import static core.result.*
import core.remote_error
import core.remote_error.*
import static core.remote_error.*
type Worker { value: Int }
impl Worker {
    func check() -> Int {
        assert(self.value != 0, "borrowed failure")
        self.value
    }
    func set(value: &Int) { self.value = value }
}
func main() -> Bool {
    let state = Worker { value: 0 }
    let reader = remote & state
    assert((await reader.check()).error?())
    state.set(42)
    (await reader.check()) == Result.Error(RemoteError.Failed("assertion failed: borrowed failure"))
}
"#,
        Ok("true"),
    );
}

#[test]
fn overloaded_remote_methods_deliver_typed_outcomes() {
    check(
        "overloaded-remote",
        r#"
import core.result
import core.result.*
import static core.result.*
import core.remote_error
import core.remote_error.*
import static core.remote_error.*
type Worker {}
impl Worker {
    func get(value: &Int) -> Int { value }
    func get(value: &CodePoint) -> Int {
        assert(false, "overloaded failure")
        0
    }
}
func main() -> Bool {
    let worker = remote Worker {}
    assert((await worker.get(42)) == Result.Ok(42))
    (await worker.get('x')) == Result.Error(RemoteError.Failed("assertion failed: overloaded failure"))
}
"#,
        Ok("true"),
    );
}

#[test]
fn destructors_continue_after_failure_and_preserve_the_original_error() {
    let declarations = r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item implements Drop { id: Int }
impl Item {
    func deinit() -> () {
        println(self.id)
        assert(self.id != 2, "cleanup failed")
    }
}
"#;
    for (name, body, expected, error) in [
        (
            "deinit-unwind",
            "let first = Item { id: 1 }\nlet second = Item { id: 2 }\nassert(false, \"original failed\")\n42",
            "2\n1",
            "original failed",
        ),
        (
            "deinit-failure",
            "let first = Item { id: 1 }\nlet second = Item { id: 2 }\n42",
            "2\n1",
            "cleanup failed",
        ),
    ] {
        let source = format!("{declarations}\nfunc main() -> Int {{ {body} }}");
        check_process_output(name, &source, expected, Some(error));
    }
}

#[test]
fn projected_moves_transfer_cleanup_to_the_new_owner() {
    check_stdout(
        "deinit-projected-move",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
type Box { child: Item }
func finish_value(value: Item) -> () [consume value] { println(10) }
func main() -> Int {
    let box = Box { child: Item { id: 1 } }
    finish_value(move box.child)
    println(20)
    let values = [Item { id: 2 }]
    finish_value(move values[0])
    println(30)
    42
}
"#,
        "10\n1\n20\n10\n2\n30\n42",
    );
}

#[test]
fn remote_consumed_arguments_run_deinit_before_completion() {
    check_stdout(
        "deinit-remote",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
import core.result
import core.result.*
import static core.result.*
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
type Worker { id: Int }
impl Worker {
    func inspect(item: Item) -> Int [consume item] {
        println(10)
        item.id
    }
}
func main() -> Int {
    let worker = remote Worker { id: 0 }
    assert(await worker.inspect(Item { id: 1 }) == Result.Ok(1))
    println(20)
    42
}
"#,
        "10\n1\n20\n42",
    );
}

#[test]
fn destructor_temporaries_survive_the_full_expression() {
    check_stdout(
        "deinit-temporaries",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
func inspect(value: &Item) -> Int { println(10)
    value.id }
func later() -> Int { println(20)
    40 }
func combine(left: &Int, right: &Int) -> Int { println(30)
    left + right }
func main() -> Int {
    let result = combine(inspect(Item { id: 2 }), later())
    println(50)
    result
}
"#,
        "10\n20\n30\n2\n50\n42",
    );
}

#[test]
fn invalid_destructors_and_partial_moves_are_rejected() {
    for (source, expected) in [
        (
            "type Item { id: Int }\nimpl Item { func deinit() -> Int { 0 } }",
            "deinit must return ()",
        ),
        (
            "type Item { id: Int }\nimpl Item { func deinit() -> () {} }\nfunc main() -> () { Item { id: 1 }.deinit() }",
            "cannot be called directly",
        ),
        (
            "type Item { name: String }\nimpl Item { func deinit() -> () {} }\nfunc main() -> String { let item = Item { name: \"x\" }\nmove item.name }",
            "cannot move a field",
        ),
        (
            "import core.copy\nimport core.copy.*\nimport static core.copy.*\ntype Item implements Copy { id: Int }\nimpl Item { func copy() -> Int { 1 } }\nfunc require_copy(value: &Copy) -> () {}\nfunc main() -> () { require_copy(Item { id: 1 }) }",
            "requires its own identity",
        ),
    ] {
        let error = match foster::compile(source) {
            Err(error) => error,
            Ok(_) => panic!("invalid source was accepted: {source}"),
        };
        assert!(error.to_string().contains(expected), "{error}");
    }
}

#[test]
fn empty_resources_and_closure_environments_keep_their_drop_identity() {
    check_stdout(
        "deinit-empty-closure",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
import core.copy
import core.copy.*
import static core.copy.*
type Empty implements Drop, Copy {}
impl Empty {
    func copy() -> Self { Empty {} }
    func deinit() -> () { println(1) }
}
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
enum Parcel = Packed(Item)
func main() -> Int {
    let original = Empty {}
    let copied = original.copy()
    let child = Item { id: 3 }
    let parcel = Parcel.Packed(child)
    let captured = Item { id: 4 }
    let callback = [move captured] () -> captured.id
    assert(callback() == 4)
    println(2)
    42
}
"#,
        "2\n4\n3\n1\n1\n42",
    );
}

#[test]
fn indirect_callable_result_provenance_agrees_in_both_backends() {
    check_stdout(
        "callable-result-provenance",
        r#"
type Holder<T> { callback: T }
func describe(value: &Int) -> String { "number" }
func make() -> func(&Int) -> String { describe }
func invoke(callback: &func(&Int) -> String, value: &Int) -> String { callback(value) }
func first(left: &Int, right: &[left] Int) -> &[left] Int { & left }
func main() -> Int {
    let values = [10]
    let selected = & values[0]
    let held = Holder { callback: describe }
    let text = held.callback(selected)
    let forwarded = invoke(held.callback, selected)
    let captured = [& selected] () -> { selected
        "number" }
    let snapshot = captured()
    let factory_result = make()
    let returned_text = factory_result(selected)
    let callbacks = [describe]
    callbacks.push(describe)
    callbacks[0] = describe
    let listed_text = callbacks[0](selected)
    values.push(20)
    assert(text.length + forwarded.length + snapshot.length + returned_text.length + listed_text.length == 30)
    let left = [10]
    let right = [20]
    let choice = branch { true -> Holder { callback: first }
        _ -> Holder { callback: first } }
    let answer = choice.callback(& left[0], & right[0])
    right.push(30)
    println(answer)
    42
}
"#,
        "10\n42",
    );
}

#[test]
fn compound_ownership_conditions_and_short_circuit_effects_agree() {
    check(
        "compound-conditions",
        r#"
func choose(a: &Bool, b: &Bool) -> Int {
    let values = [10]
    let selected = & values[0]
    branch { a && b -> values.push(20)
 _ -> () }
    branch { not a || not b -> selected
 _ -> 0 }
}
func bump(count: &Int) -> Bool [mut count] {
    count = count + 1
    true
}
func main() -> Int {
    let count = 0
    false && bump(& count)
    true || bump(& count)
    true && bump(& count)
    false || bump(& count)
    assert(count == 2)
    choose(false, false) + choose(false, true) + choose(true, false) + choose(true, true) + count
}
"#,
        Ok("32"),
    );
}

#[test]
fn nested_indexed_assignments_update_the_original_place() {
    check(
        "nested-indexed-writes",
        r#"
type Item { text: String, number: Int }
type Box { items: List<Item> }
func main() -> Int {
    let items = [Item { text: "before", number: 1 }]
    items[0].text = "after"
    assert(items[0].text == "after")
    let nested = [[Item { text: "before", number: 2 }]]
    nested[0][0].number = 42
    assert(nested[0][0].number == 42)
    let box = Box { items: [Item { text: "before", number: 3 }] }
    box.items[0].text = "changed"
    assert(box.items[0].text == "changed")
    let matrix = [[1, 2]]
    matrix[0][1] = 42
    assert(matrix[0][1] == 42)
    let alias = & items
    alias[0].number = 42
    assert(items[0].number == 42)
    42
}
"#,
        Ok("42"),
    );
}

#[test]
fn nested_indexed_writes_preserve_iterator_snapshots() {
    check(
        "nested-index-snapshot",
        r#"
import core.copy.Copy
import std.iter
import std.iter.*
import static std.iter.*
import core.option
import core.option.*
import static core.option.*
import core.string
import core.string.*
import static core.string.*
type Item implements Copy { text: String, number: Int }
impl Item { func copy() -> Self { Item { text: self.text.copy(), number: self.number } } }
func rename(items: &List<Item>) -> () [reshape items] {
    items[0].text = "after"
    ()
}
func main() -> Bool {
    let items = [Item { text: "before", number: 1 }]
    let snapshot = items.copy_iterator()
    items[0].text = "after"
    assert(items[0].text == "after")
    let passed = [Item { text: "before", number: 2 }]
    let passed_snapshot = passed.copy_iterator()
    rename(& passed)
    assert(passed[0].text == "after")
    assert(branch passed_snapshot.next() { Option.Some(item) -> item.text == "before"
 _ -> false })
    branch snapshot.next() { Option.Some(item) -> item.text == "before"
 _ -> false }
}
"#,
        Ok("true"),
    );
}

#[test]
fn nested_indexed_writes_evaluate_rhs_then_each_index_once() {
    check_stdout(
        "nested-index-order",
        r#"
type Item { number: Int }
func index(label: &String) -> Int { println(label)
0 }
func value() -> Int { println("rhs")
42 }
func main() -> Int {
    let items = [[Item { number: 0 }]]
    items[index("outer")][index("inner")].number = value()
    items[0][0].number
}
"#,
        "rhs\nouter\ninner\n42",
    );
}

#[test]
fn nested_indexed_writes_replace_owned_fields_and_drop_them_once() {
    check_stdout(
        "nested-index-drop",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Resource implements Drop { id: Int }
impl Resource { func deinit() -> () { println(self.id) } }
type Item { resource: Resource }
func main() -> Int {
    let items = [Item { resource: Resource { id: 1 } }]
    items[0].resource = Resource { id: 2 }
    println(10)
    42
}
"#,
        "1\n10\n2\n42",
    );
}

#[test]
fn nested_indexed_writes_keep_bounds_checks_and_failure_order() {
    for (outer, inner, trace) in [
        (0, -1, "rhs\nouter\ninner"),
        (0, 1, "rhs\nouter\ninner"),
        (1, 0, "rhs\nouter"),
    ] {
        let source = format!(
            r#"
type Item {{ number: Int }}
func index(label: &String, value: &Int) -> Int {{ println(label)
value }}
func value() -> Int {{ println("rhs")
42 }}
func main() -> Int {{
    let items = [[Item {{ number: 0 }}]]
    items[index("outer", {outer})][index("inner", {inner})].number = value()
    0
}}
"#
        );
        check_process_output("nested-index-bounds", &source, trace, Some("index"));
    }
}

#[test]
fn nested_indexed_writes_support_generic_and_callable_fields() {
    check(
        "nested-index-generic",
        r#"
type Box<T> { value: T }
func set<T>(items: &List<Box<T>>, value: T) -> () [reshape items, consume value] { items[0].value = value
() }
func first(value: &Int) -> Int { value }
func second(value: &Int) -> Int { value + 1 }
func main() -> Int {
    let items = [Box { value: 0 }]
    set(& items, 41)
    assert(items[0].value == 41)
    let words = [Box { value: "before" }]
    set(& words, "after")
    assert(words[0].value == "after")
    let callbacks = [Box { value: first }]
    callbacks[0].value = second
    callbacks[0].value(items[0].value)
}
"#,
        Ok("42"),
    );
}

#[test]
fn nested_indexed_writes_preserve_disjoint_loans() {
    check(
        "nested-index-disjoint",
        r#"
type Item { left: List<Int>, right: List<Int> }
func main() -> Int {
    let items = [Item { left: [10], right: [20] }]
    let selected = & items[0].left[0]
    items[0].right = [42]
    assert(items[0].right[0] == 42)
    selected
}
"#,
        Ok("10"),
    );
}

#[test]
fn indexed_references_return_as_values() {
    check(
        "indexed-reference-results",
        r#"
type Item { left: List<Int>, right: List<Int> }
func integer() -> Int {
    let items = [Item { left: [42], right: [20] }]
    let selected = & items[0].left[0]
    selected
}
func boolean() -> Bool {
    let values = [true]
    let selected = & values[0]
    return selected
}
func floating() -> Float {
    let values = [1.5]
    let selected = & values[0]
    selected
}
func main() -> Int {
    assert(boolean())
    assert(floating() == 1.5)
    integer()
}
"#,
        Ok("42"),
    );
}

#[test]
fn indexed_reference_results_cannot_escape_local_managed_origins() {
    let error = foster::compile(
        r#"
func text() -> String {
    let values = ["returned text"]
    let selected = & values[0]
    selected
}

func main() -> String { text() }
"#,
    )
    .unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E0402"), "{error}");
}

#[test]
fn concrete_library_aliases_dispatch_on_both_backends() {
    check(
        "explicit-library-contracts",
        r#"
import core.result
import core.result.*
import static core.result.*
import core.byte
import core.byte.*
import static core.byte.*
import core.bytes.buffer
import core.bytes.buffer.*
import static core.bytes.buffer.*
import core.list
type ListView = List<Int>
type TextView = String
type BufferView = ByteBuffer
func increment(value: &Int) -> Int { value + 1 }
func inspect(values: &ListView) -> Int {
    let mapped = values.map(increment)
    mapped.copy_at(0).unwrap_or(0)
}
func text_size(text: TextView) -> Int { text.trim().length }
func fill(builder: &BufferView) -> Int {
    builder.push(Byte.unchecked(42))
    builder.length()
}
func main() -> Int { inspect([34]) + text_size(" answer ") + fill(ByteBuffer.empty()) }
"#,
        Ok("42"),
    );
}

#[test]
fn cursors_preserve_checkpoints_and_unicode_boundaries() {
    check(
        "cursor",
        include_str!("../fixtures/programs/cursor.fos"),
        Ok("42"),
    );
}

#[test]
fn generic_cursor_dispatch_preserves_reader_state() {
    check(
        "cursor-dispatch",
        include_str!("../fixtures/programs/cursor_dispatch.fos"),
        Ok("42"),
    );
}

#[test]
fn user_record_names_do_not_select_builtin_representations() {
    check(
        "core-name-collisions",
        include_str!("../fixtures/programs/core_name_collisions.fos"),
        Ok("42"),
    );
}

#[test]
fn type_branch_uniform_structural_conformance() {
    check(
        "type-conformance",
        include_str!("../fixtures/programs/type_conformance.fos"),
        Ok("42"),
    );
}

#[test]
fn selected_try_propagates_custom_enum_outcomes() {
    check(
        "selected-try",
        include_str!("../fixtures/programs/selected_try.fos"),
        Ok("42"),
    );
}

#[test]
fn selected_try_preserves_owned_failure_cleanup() {
    check_stdout(
        "selected-try-cleanup",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
enum Input = Match(Int) | Failed(Item)
enum Output = Done(Int) | Failed(Item)
func convert(input: Input) -> Output [consume input] {
    let local = Item { id: 1 }
    let value = try<Match> move input
    Output.Done(value)
}
func main() -> Int {
    branch convert(Input.Failed(Item { id: 2 })) {
        Output.Failed(item) -> { println(item.id + 10)
            () }
        Output.Done(_) -> { assert(false)
            () }
    }
    42
}
"#,
        "1\n12\n2\n42",
    );
}

#[test]
fn never_branches_and_calls_preserve_value_results() {
    check(
        "never-values",
        r#"
func fail() -> Never { panic("unexpected failure") }
func choose(ok: &Bool) -> Int { branch { ok -> 42 _ -> fail() } }
func early(ok: &Bool) -> Int { branch { ok -> { return 42 } _ -> { assert(false, "stop") } } }
func main() -> Int { assert(choose(true) == 42)
    early(true) }
"#,
        Ok("42"),
    );
}

#[test]
fn never_panic_unwinds_owners_and_is_not_caught_by_try() {
    check_process_output(
        "never-cleanup",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
import core.result
import core.result.*
import static core.result.*
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
func fail(item: Item) -> Never [consume item] {
    let local = Item { id: 2 }
    panic("deliberate panic")
}
func outcome() -> Result<Int, String> { fail(Item { id: 1 }) }
func main() -> Result<Int, String> {
    let outer = Item { id: 3 }
    let value = try outcome()
    println(99)
    Result.Ok(value)
}
"#,
        "2\n1\n3",
        Some("deliberate panic"),
    );
}

#[test]
fn never_panic_cleans_arguments_before_invocation() {
    check_process_output(
        "never-staged-cleanup",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
func take(item: Item, value: &Int) -> Int [consume item] { println(99)
    value }
func main() -> Int { take(Item { id: 1 }, panic("argument panic")) }
"#,
        "1",
        Some("argument panic"),
    );
}

#[test]
fn never_entry_reports_failure() {
    check(
        "never-entry",
        "func main() -> Never { panic(\"entry panic\") }",
        Err("entry panic"),
    );
}

#[test]
fn record_destructuring_matches_on_both_backends() {
    check(
        "record-destructuring",
        include_str!("../fixtures/programs/record_destructuring.fos"),
        Ok("42"),
    );
}

#[test]
fn record_destructuring_transfers_cleanup_once() {
    check_stdout(
        "record-destructuring-cleanup",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item { value: Int }
impl Item {
    func deinit() -> () { println(self.value) }
}
type Pair { first: Item, second: Item }
func make() -> Pair { Pair { first: Item { value: 1 }, second: Item { value: 2 } } }
func main() -> Int {
    let { first } = make()
    println(first.value + 10)
    42
}
"#,
        "11\n1\n2\n42",
    );
}

#[test]
fn record_destructuring_from_a_projected_source_cleans_up_once() {
    check_stdout(
        "record-destructuring-projection",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item { value: Int }
impl Item { func deinit() -> () { println(self.value) } }
type Pair { first: Item, second: Item }
type Outer { pair: Pair }
func main() -> Int {
    let outer = Outer { pair: Pair { first: Item { value: 1 }, second: Item { value: 2 } } }
    let { first } = outer.pair
    println(first.value + outer.pair.second.value)
    42
}
"#,
        "3\n1\n2\n42",
    );
}

#[test]
fn record_branch_bindings_do_not_duplicate_cleanup() {
    check_stdout(
        "record-pattern-cleanup",
        r#"
import core.drop
import core.drop.*
import static core.drop.*
type Item { value: Int }
impl Item { func deinit() -> () { println(9) } }
type Pair { first: Item, second: Item }
func main() -> Int {
    let pair = Pair { first: Item { value: 1 }, second: Item { value: 2 } }
    let answer = branch pair {
        { first: item, second: { value: 0 } } -> item.value
        { first, second } -> first.value + second.value
    }
    println(answer)
    42
}
"#,
        "3\n9\n9\n42",
    );
}

#[test]
fn record_destructuring_preserves_ordinary_parameter_mutation() {
    check(
        "record-destructuring-call",
        r#"
type Counter { value: Int }
type Pair { first: Int, second: Int }
func make(counter: &Counter) -> Pair [mut counter] {
    counter.value = counter.value + 1
    Pair { first: 20, second: 22 }
}
func main() -> Int {
    let counter = Counter { value: 0 }
    let { first, second } = make(counter)
    assert(counter.value == 1)
    first + second
}
"#,
        Ok("42"),
    );
}

#[test]
fn parameter_storage_groups_on_both_backends() {
    check(
        "parameter-groups",
        include_str!("../fixtures/programs/parameter_groups.fos"),
        Ok("42"),
    );
}

#[test]
fn expanded_branch_coverage_agrees_in_both_backends() {
    check(
        "branch-coverage",
        include_str!("../fixtures/programs/branch_coverage.fos"),
        Ok("42"),
    );
}

#[test]
fn unit_results_agree_in_both_backends() {
    check(
        "explicit-unit-results",
        include_str!("../fixtures/programs/explicit_unit_results.fos"),
        Ok("42"),
    );
    check(
        "unit-result-failure",
        "func stopped() -> () { panic(\"unit result failure\") }\nfunc main() -> Int { stopped()\n42 }",
        Err("unit result failure"),
    );
}

#[test]
fn unit_results_preserve_cleanup() {
    check_stdout(
        "unit-result-cleanup",
        include_str!("../fixtures/programs/unit_result_cleanup.fos"),
        "1\n10\n2\n20\n3\n30\n5\n50\n40\n4\n42",
    );
}

#[test]
fn enum_parameters_agree_in_both_backends() {
    check(
        "enum-parameters",
        include_str!("../fixtures/programs/enum_parameters.fos"),
        Ok("42"),
    );
    check_stdout(
        "enum-parameter-cleanup",
        include_str!("../fixtures/programs/enum_parameter_cleanup.fos"),
        "1\n1\n10\n2\n2\n20\n42",
    );
}

#[test]
fn enum_parameter_examples_agree_in_both_backends() {
    check(
        "enum-linked-list",
        include_str!("../fixtures/programs/linked_list.fos"),
        Ok("13"),
    );
    check_stdout(
        "enum-showcase",
        include_str!("../fixtures/programs/showcase_enums.fos"),
        "Ada scored 42\nError: missing score\n42",
    );
}

#[test]
fn list_constants_agree_in_both_backends() {
    check(
        "list-constants",
        include_str!("../fixtures/programs/list_constants.fos"),
        Ok("42"),
    );
}

#[test]
fn core_bytes_agree_in_both_backends() {
    check(
        "core-bytes",
        include_str!("../fixtures/programs/core_bytes.fos"),
        Ok("42"),
    );
}

#[test]
fn float_math_agrees_in_both_backends() {
    check(
        "float-math",
        include_str!("../fixtures/programs/float_math.fos"),
        Ok("42"),
    );
}

#[test]
fn numeric_conversions_agree_in_both_backends() {
    check(
        "numeric-conversions",
        include_str!("../fixtures/programs/numeric_conversions.fos"),
        Ok("42"),
    );
}

#[test]
fn labelled_scope_exits_cleanup_nested_loops_on_both_backends() {
    check_stdout(
        "labelled-scope-exits",
        r#"
import core.drop
import core.drop.Drop
type Resource implements Drop { id: Int }
impl Resource { func deinit() -> () { println(self.id) } }
func main() -> Int {
    :request {
        let first = Resource { id: 1 }
        loop {
            let second = Resource { id: 2 }
            :child {
                let third = Resource { id: 3 }
                break request if false
                loop { break request if true }
            }
            panic("unreachable loop tail")
        }
        panic("unreachable scope tail")
    }
    println(4)
    42
}
"#,
        "3\n2\n1\n4\n42",
    );
}

#[test]
fn labelled_scope_exits_preserve_enclosing_expression_temporaries() {
    check_stdout(
        "labelled-scope-temporaries",
        r#"
import core.drop
import core.drop.Drop
type Resource implements Drop { id: Int }
impl Resource { func deinit() -> () { println(self.id) } }
func observe(value: &Resource, marker: &()) -> Int {
    println(value.id)
    value.id + 41
}
func main() -> Int {
    observe(Resource { id: 1 }, :work {
        observe(Resource { id: 2 }, :child {
            let inner = Resource { id: 3 }
            observe(Resource { id: 4 }, :exit { break work })
        })
    })
}
"#,
        "4\n3\n2\n1\n1\n42",
    );
}

#[test]
fn implicit_receiver_replacement_preserves_caller_storage() {
    check(
        "implicit-receiver-replacement",
        include_str!("../fixtures/programs/implicit_receiver_replacement.fos"),
        Ok("42"),
    );
}

#[test]
fn borrowed_parameter_reads_follow_helper_replacement() {
    check(
        "parameter-replacement-reads",
        r#"
pub type Item { value: Int, pub func reset() -> () [reshape self] }
impl Item {
    pub func reset() -> () [reshape self] { self = Item { value: 42 } }
}
func update(item: &Item) -> () { item.reset() }
func inspect(item: &Item) -> Int {
    update(item)
    item.value
}
func inspect_branch(item: &Item) -> Int {
    if item.value == 1 update(item)
    item.value
}
func inspect_capture(item: &Item) -> Int {
    let observe = [& item] () -> {
        update(item)
        item.value
    }
    observe()
}
func replaced(item: &Item) -> &[item] Item {
    update(item)
    & item
}
func replace_number(number: &Int) -> () { number = 42 }
func inspect_number(number: &Int) -> Int {
    replace_number(number)
    number
}
func replace_text(text: &String) -> () { text = "after" }
func inspect_text(text: &String) -> Bool {
    replace_text(text)
    text == "after"
}
func main() -> Int {
    let item = Item { value: 1 }
    let saved = item.value
    assert(inspect(item) == 42)
    assert(saved == 1)
    assert(inspect_branch(Item { value: 1 }) == 42)
    assert(inspect_capture(Item { value: 1 }) == 42)
    assert(replaced(Item { value: 1 }).value == 42)
    assert(inspect_number(1) == 42)
    let text = "before"
    assert(inspect_text(text))
    assert(text == "after")
    inspect(item)
}
"#,
        Ok("42"),
    );
}

#[test]
fn nested_record_replacement_preserves_unaffected_borrows_and_cleanup() {
    check_stdout(
        "nested-record-replacement",
        include_str!("../fixtures/programs/nested_record_replacement.fos"),
        "3\n42\n42",
    );
}

#[test]
fn nested_scalar_read_modify_write_preserves_aliases() {
    check(
        "nested-scalar-aliases",
        include_str!("../fixtures/programs/nested_scalar_aliases.fos"),
        Ok("42"),
    );
}

#[test]
fn structural_field_contracts_preserve_storage_obligations() {
    check(
        "structural-field-contracts",
        include_str!("../fixtures/programs/structural_field_contracts.fos"),
        Ok("42"),
    );
}

#[test]
fn receiver_replacement_preserves_disjoint_and_reacquired_borrows() {
    check(
        "receiver-replacement-borrows",
        include_str!("../fixtures/programs/receiver_replacement_borrows.fos"),
        Ok("42"),
    );
}

#[test]
fn contract_reference_parameters_preserve_argument_storage() {
    check(
        "contract-reference-parameters",
        include_str!("../fixtures/programs/contract_reference_parameters.fos"),
        Ok("42"),
    );
}

#[test]
fn private_contract_parameters_preserve_argument_storage() {
    check(
        "private-contract-parameters",
        include_str!("../fixtures/programs/private_contract_parameters.fos"),
        Ok("42"),
    );
}

#[test]
fn structural_reference_parameters_preserve_field_layouts() {
    check(
        "structural-reference-fields",
        include_str!("../fixtures/programs/structural_reference_fields.fos"),
        Ok("42"),
    );
}

#[test]
fn nested_reference_calls_preserve_original_storage() {
    check(
        "nested-reference-calls",
        include_str!("../fixtures/programs/nested_reference_calls.fos"),
        Ok("42"),
    );
}

#[test]
fn contract_reference_results_preserve_returned_storage() {
    check(
        "contract-reference-results",
        include_str!("../fixtures/programs/contract_reference_results.fos"),
        Ok("42"),
    );
}

#[test]
fn structural_return_branches_preserve_original_items() {
    check(
        "structural-return-branches",
        include_str!("../fixtures/programs/structural_return_branches.fos"),
        Ok("42"),
    );
}

#[test]
fn structural_return_branches_keep_original_cleanup() {
    check_stdout(
        "structural-return-branch-cleanup",
        include_str!("../fixtures/programs/structural_return_branch_cleanup.fos"),
        "selected\ndrop first\nselected\ndrop second\n42",
    );
}

#[test]
fn structural_return_branches_keep_original_cleanup_on_failure() {
    let declarations = include_str!("../fixtures/programs/structural_return_branch_cleanup.fos")
        .split("func main()")
        .next()
        .unwrap();
    for (first, expected) in [(true, "drop first"), (false, "drop second")] {
        let source = format!(
            "{declarations}\nfunc main() -> Int {{\nlet item = chosen({first})\nassert(false, \"selected branch failed\")\nitem.get()\n}}"
        );
        check_process_output(
            &format!("structural-return-branch-failure-{first}"),
            &source,
            expected,
            Some("selected branch failed"),
        );
    }
}

#[test]
fn compiled_contract_reference_results_preserve_returned_storage() {
    let source = include_str!("../fixtures/programs/contract_reference_results.fos");
    let mut package =
        foster::package::Package::from_program_with_core("main", foster::parse(source).unwrap())
            .unwrap();
    package
        .symbol_modules
        .insert("main".into(), ("contracts".into(), "main".into()));
    let producer = foster::compiler::check(package).unwrap();
    let bytes = foster::library::encode(&foster::library::build(&producer).unwrap()).unwrap();
    let scratch = Scratch::new("compiled-contract-reference-results");
    std::fs::create_dir_all(scratch.0.join("src")).unwrap();
    std::fs::write(scratch.0.join("contracts.flib"), bytes).unwrap();
    std::fs::write(scratch.0.join("foster.toml"), "[package]\nname = 'result_consumer'\n[dependencies]\ncontracts = { path = 'contracts.flib' }\n").unwrap();
    std::fs::write(
        scratch.0.join("src/main.fos"),
        r#"
import contracts.Value
import static contracts.forwarded
type Actual implements Value { pub extra: String, pub value: Int }
impl Actual { func read() -> Int { self.value }
func increment() -> () { self.value = self.value + 1 } }
func bump(item: &Value) -> () { item.increment()
item.increment() }
func main() -> Int {
    let item = Actual { extra: "preserved", value: 40 }
    let answer = forwarded(item)
    bump(answer)
    assert(answer.read() == 42)
    assert(item.extra == "preserved")
    item.value
}
"#,
    )
    .unwrap();
    let project = foster::project::Project::load(&scratch.0).unwrap();
    let compilation = foster::check_project(&project).unwrap();
    check_compilation(
        "compiled-contract-reference-result-consumer",
        &compilation,
        Ok("42"),
    );
}

#[test]
fn compiled_contract_reference_parameters_preserve_argument_storage() {
    let source = include_str!("../fixtures/programs/contract_reference_parameters.fos")
        .replace("interface Replace {", "pub interface Replace {")
        .replace("func update(", "pub func update(");
    let mut package =
        foster::package::Package::from_program_with_core("main", foster::parse(&source).unwrap())
            .unwrap();
    package
        .symbol_modules
        .insert("main".into(), ("contracts".into(), "main".into()));
    let producer = foster::compiler::check(package).unwrap();
    let library = foster::library::build(&producer).unwrap();
    let bytes = foster::library::encode(&library).unwrap();
    foster::library::decode(&bytes).unwrap();
    let scratch = Scratch::new("compiled-contract-reference-parameters");
    std::fs::create_dir_all(scratch.0.join("src")).unwrap();
    std::fs::write(scratch.0.join("contracts.flib"), bytes).unwrap();
    std::fs::write(scratch.0.join("foster.toml"), "[package]\nname = 'contract_consumer'\n[dependencies]\ncontracts = { path = 'contracts.flib' }\n").unwrap();
    std::fs::write(
        scratch.0.join("src/main.fos"),
        r#"
import contracts.Replace
import static contracts.update
type Item implements Replace { value: Int }
impl Item {
    func replace(value: &Int) -> () [reshape self] { self = Item { value } }
}
func main() -> Int {
    let item = Item { value: 1 }
    update(item)
    item.value + 21
}
"#,
    )
    .unwrap();
    let project = foster::project::Project::load(&scratch.0).unwrap();
    let compilation = foster::check_project(&project).unwrap();
    check_compilation(
        "compiled-contract-reference-consumer",
        &compilation,
        Ok("42"),
    );
}

#[test]
fn compiled_owned_contract_results_preserve_private_storage_and_cleanup() {
    let source = r#"
pub interface Value { func number() -> Int [read self]
func increment() -> () [mut self] }
type Item implements Value { extra: String, number: Int }
impl Item { func number() -> Int { self.number }
func increment() -> () { self.number = self.number + 1 }
func deinit() -> () { assert(self.extra == "original") } }
pub func make() -> Value { Item { extra: "original", number: 40 } }
func main() -> Int { 42 }
"#;
    let mut package =
        foster::package::Package::from_program_with_core("main", foster::parse(source).unwrap())
            .unwrap();
    package
        .symbol_modules
        .insert("main".into(), ("contracts".into(), "main".into()));
    let producer = foster::compiler::check(package).unwrap();
    let bytes = foster::library::encode(&foster::library::build(&producer).unwrap()).unwrap();
    let scratch = Scratch::new("compiled-owned-contract-results");
    std::fs::create_dir_all(scratch.0.join("src")).unwrap();
    std::fs::write(scratch.0.join("contracts.flib"), bytes).unwrap();
    std::fs::write(scratch.0.join("foster.toml"), "[package]\nname = 'owned_consumer'\n[dependencies]\ncontracts = { path = 'contracts.flib' }\n").unwrap();
    std::fs::write(
        scratch.0.join("src/main.fos"),
        r#"
import static contracts.make
func main() -> Int {
    let item = make()
    item.increment()
    item.increment()
    item.number()
}
"#,
    )
    .unwrap();
    let compilation =
        foster::check_project(&foster::project::Project::load(&scratch.0).unwrap()).unwrap();
    check_compilation(
        "compiled-owned-contract-result-consumer",
        &compilation,
        Ok("42"),
    );
}

#[test]
fn collections_transfer_noncopyable_elements_in_both_backends() {
    check(
        "collection-transfer",
        include_str!("../fixtures/programs/collection_transfer.fos"),
        Ok("42"),
    );
}

#[test]
fn consuming_iteration_destroys_each_noncopyable_element_once() {
    check_stdout(
        "collection-iterator-cleanup",
        r#"
import core.drop.Drop
import core.option.Option
type Item implements Drop { id: Int }
impl Item { func deinit() -> () { println(self.id) } }
func main() -> Int {
    :iteration {
        let values = [Item { id: 1 }, Item { id: 2 }, Item { id: 3 }]
        let cursor = (move values).into_iterator()
        branch cursor.next() {
            Option.Some(item) -> { assert(item.id == 1) }
            Option.None -> panic("missing element")
        }
        ()
    }
    42
}
"#,
        "1\n2\n3\n42",
    );
}

#[test]
fn copied_iteration_owns_independent_elements_after_source_clear() {
    check_stdout(
        "collection-copy-iterator-cleanup",
        r#"
import core.drop.Drop
import core.copy.Copy
import core.option.Option
type Item implements Drop, Copy { id: Int }
impl Item {
    func deinit() -> () { println(self.id) }
    func copy() -> Self { Item { id: self.id + 10 } }
}
func main() -> Int {
    :iteration {
        let values = [Item { id: 1 }, Item { id: 2 }]
        let cursor = values.copy_iterator()
        values.clear()
        branch cursor.next() {
            Option.Some(item) -> { assert(item.id == 11) }
            Option.None -> panic("missing copied element")
        }
        ()
    }
    42
}
"#,
        "1\n2\n11\n12\n42",
    );
}

#[test]
fn reshaping_methods_forward_the_callers_binding_to_helpers() {
    check(
        "nested-reshape-receiver",
        r#"
pub type Holder { values: List<Int>
    func reset() -> () [reshape self]
}
func replace(holder: &Holder) -> () [reshape holder] { holder.reset() }
impl Holder {
    pub func reset() -> () [reshape self] { self = Holder { values: [42] } }
    func update() -> () [reshape self] { replace(self) }
}
func main() -> Int {
    let holder = Holder { values: [0] }
    holder.update()
    holder.values[0]
}
"#,
        Ok("42"),
    );
}

#[test]
fn moved_reference_elements_preserve_their_original_storage() {
    check(
        "collection-reference-transfer",
        r#"
import core.option.Option
type Item { value: Int }
func main() -> Int {
    let owner = Item { value: 0 }
    let values = [(& owner)]
    branch values.pop() {
        Option.Some(item) -> { item.value = 42 }
        Option.None -> panic("missing reference")
    }
    owner.value
}
"#,
        Ok("42"),
    );
}

#[test]
fn owned_and_ampersand_parameter_contracts_on_both_backends() {
    check(
        "owned-and-borrowed-parameter-types",
        r#"
type Item { value: Int }
func inspect(item: &Item) -> Int { item.value }
func copied(value: &Int) -> Int { move value }
func take(item: Item) -> Item { move item }
func transfer(action: &func(Item) -> Item, item: Item) -> Item { action(move item) }
func main() -> Int {
    let item = Item { value: 42 }
    let scalar = 21
    assert(copied(scalar) + scalar == 42)
    assert(inspect(item) == 42)
    transfer(take, move item).value
}
"#,
        Ok("42"),
    );
}

#[test]
fn ampersand_results_and_captures_on_both_backends() {
    check(
        "ampersand-results-and-captures",
        r#"
type Item { value: Int }
func view(item: &Item) -> &[item] Item { &item }
func main() -> Int {
    let item = Item { value: 40 }
    let reference = view(item)
    let action = [&reference] () -> reference.value
    assert(action() == 40)
    item.value = 42
    reference.value
}
"#,
        Ok("42"),
    );
}

#[test]
fn explicit_default_selection_agrees_in_both_backends() {
    check(
        "explicit-default-selection",
        include_str!("../fixtures/programs/explicit_default_selection.fos"),
        Ok("42"),
    );
}
#[test]
fn ordinary_iterator_algorithms_preserve_borrowed_storage_and_callbacks() {
    check(
        "interface-iterator-algorithms",
        include_str!("../fixtures/programs/interface_iterator_algorithms.fos"),
        Ok("42"),
    );
}
