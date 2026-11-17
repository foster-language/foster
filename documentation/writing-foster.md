# Writing Foster: a guide for coding agents

For a first introduction to the language, read [Getting started](getting-started.md).
This guide is a reference for writing and reviewing source in the repository.

Use this guide when generating or editing `.fos` source. It teaches the common
forms; [language design](language-design.md) is the full syntax reference and
[semantics](semantics.md) defines behavior. Every `foster` code block below is a
complete program that returns `42`, checked by
[agent documentation tests](../tests/tooling/agent_documentation.rs).

Effect targets distinguish actual fields (`owner.field`) from symbolic storage
regions (`values$items`). Use `reshape values$items` for list element storage and
`reshape $captures` in a callback contract that permits reshaping its borrowed
environment. `$captures` does not name the callback's arguments. Borrowed capture
lists still name actual bindings, for example `[& log]`.

## Declarations and aliases

Declare storage with `type Name { ... }` and public function requirements with
`interface Name { ... }`. Use `type Name implements Interface { ... }` for an explicit interface promise.
List multiple interfaces with commas: `type Name implements First, Second { ... }`.
Interfaces and enums use the same `implements` list; an implementation block can
assert a promise with `impl Name implements Interface { ... }`.
Use `&` for interface intersections and generic bounds, such as `T & Copy`.
Use `=` only when a `type` declaration names an existing type, such as
`type UserId = Int`. The old `= { ... }` and `= & ...` declaration forms are rejected.

## Constrained implementation parameters

Implementation parameters name interfaces. Here `T` must satisfy
`Copy`; the copied result still has the original concrete type `T`.
Import the requirement's type, and join multiple requirements with `&`.

```foster
import core.copy.Copy

type Box<T> { value: T }

impl Box<T & Copy> {
    func copied() -> T [read self] { self.value.copy() }
}

func main() -> Int { Box { value: 42 }.copied() }
```

Generic functions can also declare interface bounds while retaining the concrete
argument type:

```foster
import core.copy.Copy

func duplicate<T & Copy>(value: &T) -> T [read value] { value.copy() }
func main() -> Int { duplicate(42) }
```

A borrowed parameter can name an interface directly. Its name already
defines its incoming storage group; write `item: &Replace` without repeating that
group in its parameter type. The argument must
provide compatible accessible methods; the body can use the public functions and effects it
guarantees. The reference still reaches the original argument's storage. Passing
it does not copy the item or change its layout to the contract's declaration.
The compiler retains the argument's layout when specializing the helper.

```foster
interface Replace { func replace(value: Int) -> () [reshape self] }
type Item { value: Int }
impl Item {
    func replace(value: Int) -> () [reshape self] { self = Item { value } }
}
func update(item: &Replace) -> () { item.replace(42) }
func main() -> Int {
    let item = Item { value: 1 }
    update(item)
    item.value
}
```

Use a named constrained parameter such as `T & Replace` when other parts of the
signature need to refer to the same argument type. Separate borrowed parameters
with the same contract may receive arguments with different layouts.
An interface exposes functions rather than stored fields. Replacing the entire item
requires an operation supplied by its contract, since the caller may have
additional fields that the helper cannot construct.

Function declarations inside a type, interface, or enum are public by default. Methods added
in an `impl` block are private by default; use `pub func` (or `pub static func`)
when implementing a public requirement on a public type or exposing an additional
method. Fields remain private unless declared `pub`.

A return annotation is also a contract: the returned item must satisfy its
declared identity or interface, including method effects. An owned result transfers the original item,
including its nested containers and destructor; a borrowed result keeps the original
item's storage and layout. Callers can use the declared return contract; extra
fields do not become accessible through that annotation. Its group describes
where the reference can originate, and does not require the input and output to
have the same shape. Default implementations do not change these obligations.

```foster
interface Value {
    func get() -> Int [read self]
    func set(value: Int) -> () [mut self]
}
type Item implements Value { extra: Int, value: Int }
impl Item {
    func get() -> Int { self.value }
    func set(value: Int) -> () { self.value = value }
}
func borrowed(item: &Value) -> &[item] Value { & item }
func main() -> Int {
    let item = Item { extra: 9, value: 40 }
    let result = borrowed(item)
    result.set(result.get() + 2)
    assert(item.extra == 9)
    item.value
}
```

## Capability interfaces and shared algorithms

Define a small interface for the operations an algorithm needs. Declare every
overridable operation in that interface; provide optional default bodies in its
`impl`. Put shared algorithms in ordinary module functions that accept the interface.
Matching public methods satisfy interface parameters without an `implements`
declaration. Keep concrete storage private unless fields are intentionally public.

```foster
import core.list.List

pub interface Accumulator {
    func add(amount: Int) -> () [mut self]
    func total() -> Int [read self]
}

pub func add_all(accumulator: &Accumulator, values: &List<Int>) -> () [mut accumulator] {
    for value in values { accumulator.add(value) }
}

pub type RunningTotal implements Accumulator { value: Int }
impl RunningTotal {
    pub func add(amount: Int) -> () { self.value = self.value + amount }
    pub func total() -> Int { self.value }
}

func read_total(value: &Accumulator) -> Int { value.total() }

func main() -> Int {
    let total = RunningTotal { value: 0 }
    add_all(total, [20, 22])
    read_total(total)
}
```

Use module functions for algorithms that combine independent capabilities, such as
`std.io.copy` taking a reader and a writer. A constrained generic such as `T & Copy`
is useful when the signature must preserve the concrete `T` in its result or containers.
Public interfaces declare intentional effect bounds; implementation helpers can infer
their effects.
For stored collections, compose `std.collections.Collection<T>` and implement
`length()`, `iterator()`, and `into_iterator()`. It inherits `empty?()` from `Sized`
and supplies defaults for `first`, `last`, `find`, `map`, and `fold` using borrowed
iteration. Override a declared operation when storage permits a better implementation.
 Read-only scalar inputs normally use `Int`, `Float`, or `Bool` by value.
Borrow ownership-bearing data for inspection, and use explicit reference groups for provenance.
The same value convention applies to `Byte`, `CodePoint`, and `Symbol`. Borrow a scalar
when the operation needs its storage, such as a mutable output parameter. Generic
callbacks keep the library's declared ownership mode: a `List<Int>` mapper still
receives `&Int`, while a scalar-specific callback such as `String.scalar_take_while`
receives `CodePoint` by value. `hashing::integer` borrows to match hash collections'
borrowed-key callback contract.
The complete [PCM sink example](../examples/interface_algorithms.fos) demonstrates a
generic error type, an ordinary shared algorithm, and private implementation state.

Iterator algorithms follow the same rule. Use the `borrow_` functions for a
collection's borrowing cursor; they preserve source storage and advance that cursor.
General functions such as `iter::fold` operate on owning or generated iterators.

```foster
import std.iter

func main() -> Int {
    let values = [20, 22]
    let cursor = values.iterator()
    let total = iter::borrow_fold(cursor, 0, (sum: Int, value: &Int) -> sum + value)
    assert(values.length() == 2)
    total
}
```

## Conflicting defaults

Interface-list order does not choose an implementation. A local method overrides
inherited defaults; otherwise distinct defaults require an explicit selection in
an `impl` block. The selected method is shared by concrete calls and required interface operations.
The same original default inherited through a diamond is not a conflict.

```foster
pub interface First { func value() -> Int }
pub interface Second { func value() -> Int }
impl First { pub func value() -> Int { 1 } }
impl Second { pub func value() -> Int { 42 } }
type Answer implements First, Second {}
impl Answer { use Second.value }
func read_value(value: &First) -> Int { value.value() }
func main() -> Int { read_value(Answer {}) }
```

`use Provider<T>.method` can select a generic provider. The provider must be inherited
and must expose a public default body. A selection covers that provider's overloads;
other overloads remain available. Duplicate or contradictory selections and selections
shadowed by a local method are errors. Selection never weakens ownership or effects.
See [default selection](language-design.md#default-methods-and-selection) and the
[complete example](../examples/default_selection.fos).

## Record destructuring

Select fields by name, use `field: local` to rename a binding, and omit fields you
do not need. Nested record patterns work in both `let` bindings and enum branches.
The source expression is evaluated once. A `let` destructuring binding follows
ordinary field-binding ownership: scalar fields copy and managed fields move;
omitted fields remain available. It does not call `copy()` implicitly.

```foster
type Parsed { value: Int, input: Int, ignored: Int }
enum Outcome = Match(Parsed) | Failed

func main() -> Int {
    let parsed = Parsed { value: 20, input: 22, ignored: 0 }
    let { value, input: rest } = parsed
    let result = Outcome.Match(Parsed { value, input: rest, ignored: 1 })
    branch result {
        Outcome.Match({ value: answer, input }) -> answer + input
        Outcome.Failed -> 0
    }
}
```

Binding patterns accept field bindings, `_`, and nested records. Literal and enum
case tests belong in `branch` patterns. Field privacy still applies; destructuring
selects stored fields, not methods or their results. Function parameters
continue to use ordinary named parameters.

## Find library declarations

Read the [library guide](../library/README.md) to choose a module. Search its `.fos`
source for the exact type, method, parameter order, and ownership contract. Names
borrowed from other languages are not evidence that an API exists in Foster.
The compiler embeds the library: use `cargo run --bin foster -- ...` from this
checkout when checking changes to library source or the language itself.

Source lives in `.fos` files. A project manifest can select its source directory
with `[package]`, `name`, and `source` (normally `src`). `package.entry` selects the
root filename: normally `main.fos` for an executable, explicitly `lib.fos` for a library.
A dependency's selected entry is imported using its dependency key, without a `.main`
or `.lib` suffix. The entry filename is relative to the source directory. Filesystem paths define
modules. `import std.net.tcp` imports that module; `tcp::connect(...)` calls a
module function. A plain module import binds only its namespace; `import module.*`
binds that namespace and its immediate public declarations together, so a separate
`import module` is unnecessary.
Use `import core.result.Result` for a named type or `import std.fs.read_text` for a
named function. `import module.*` selects all public immediate types, functions without
`self`, and constants. Named imports can use `as`.
Import the modules whose APIs you use; there is no general library prelude.

Types, functions, and constants use the same import syntax. Aliases change the local
name while keeping the original declaration's identity:

```foster
import std.path.Path as FilePath
import std.path.Path.from as path

func classify(value: &FilePath) -> Int {
    branch {
        value.as_string() == "answer" -> 42
        _ -> 0
    }
}

func main() -> Int { classify(path("answer")) }
```

A module wildcard brings its namespace, public types and functions into scope together:

```foster
import core.copy.*

func duplicate<T & Copy>(value: &T) -> T { copy(value) }
func main() -> Int {
    assert(copy::copy(42) == 42)
    duplicate(42)
}
```

## Multiline text and substitution

Triple-quoted strings substitute `%name%` using the variable's `as_string()` method.
Ordinary quoted strings do not substitute names. Use `%%` for a literal percent.
Delimiter-only boundary lines are omitted; interior indentation is preserved.
Substitutions borrow their inputs and obey the conversion method's effects.
Use `%{expression}%` for calls, arithmetic, or other expressions; evaluation is once,
left to right, followed by `as_string()` on each result.

```foster
import core.string
import core.string.String

import core.int
import core.int.Int
import core.int.IntConversionError


func main() -> Int {
    let name = "Ada"
    let answer = 42
    let message = """
Hello %name%!
The answer is %answer%.
"""
    assert(message == "Hello Ada!\nThe answer is 42.")
    assert(name == "Ada")
    assert("""Double: %{answer * 2}%""" == "Double: 84")
    answer
}
```

## Variables, records, methods, and control flow

Comma-separated lists can span lines. Newlines are whitespace at the list boundaries:
after the opening delimiter, around commas, and before the closing delimiter. The same
rule applies to parameter lists, list literals, generic lists, captures, and patterns.
Keep commas between items; newlines within statement blocks still separate statements.

```foster
func sum(
    left: Int,
    right: Int
) -> Int { left + right }

func main() -> Int {
    sum(
        20,
        22
    )
}
```

`let` introduces a mutable binding. Assign with `=` afterward; do not redeclare
the same binding to update it. Local types are inferred from expressions.
Newlines separate statements. A body's final expression supplies its result. Bindings,
assignments, and nested function declarations produce `()`. Result annotations check
that result: `-> ()` does not discard a final non-unit value. Follow such an expression
with `()` when you want to discard its result. Empty bodies, assertions, completed
loops, and completing `if` statements already produce unit. Use `return ()` for an
early unit return.

```foster
func increment(value: &Int) -> Int {
    value = value + 1
    value
}

func update(value: &Int) -> () {
    increment(value)
    ()
}

func main() -> Int {
    let answer = 41
    update(answer)
    answer
}
```

The assignment in `increment` produces unit; the separate `value` expression returns
the new number. `update` evaluates that call, then produces unit explicitly.

Records use `type Name { ... }`, construction uses `Name { field: value }`,
and implementations use `impl Name { ... }`. Use `pub` on declarations and fields
that other modules must access. Instance methods have an implicit `self`; do not
write it in the parameter list. Use `static func` for associated functions called
through the type. Put shared generic parameters on the `impl` header. `Self` denotes
the implemented value type and can also appear in associated-function returns and
nested results. Use `&[self] T` for a borrowed result; ordinary receivers already
borrow by default. Ordinary methods can replace the caller's whole binding with
`self = value`. Replacement requires `reshape self`, inferred when effects are
omitted, and invalidates overlapping borrows.
Specialized implementations declare their parameters before the
target, such as `impl<T> List<List<T>>` or `impl<> List<String>`.
Interfaces match structurally through their public methods and contracts; concrete type annotations require the same type identity.

Use field shorthand when a field and its source variable have the same name:
`Frame { rule, position }` means `Frame { rule: rule, position: position }`.
Keep explicit initializers for expressions and ownership markers such as `move`.

```foster
type Counter { value: Int }

impl Counter {
    static func new(value: Int) -> Self { Counter { value } }

    func increment() -> () [mut self] {
        self.value = self.value + 1
    }

    func reset(value: Int) -> () [reshape self] { self = Counter { value } }
}

func main() -> Int {
    let counter = Counter.new(1)
    counter.reset(0)
    let total = 0
    for item in [10, 20, 30] {
        continue if item == 20
        total = total + item
    }
    while counter.value < 2 {
        counter.increment()
    }
    branch {
        total == 40 -> total + counter.value
        else -> 0
    }
}
```

`branch` chooses a value or statement block. Its conditions are checked in order;
`else -> ...` is the fallback; `_ -> ...` is also valid. Both spellings work
with a subject or with conditions. Nested patterns still use `_` to ignore a value.
Result-producing arms must have compatible types. A `Bool`
subject match is exhaustive when it handles both `true` and `false`.
Coverage also combines nested enum and record patterns across arms.

A subjectless `branch { ... }` can omit the fallback when its completing arms produce
unit. No matching condition means do nothing and produce `()`, equivalent to
an implicit `_ -> ()`. Arms may also transfer control. A non-unit result still
needs a fallback; subject branches keep their exhaustiveness rules.

```foster
func main() -> Int {
    let answer = 40
    branch { answer == 40 -> { answer = answer + 2 } }
    branch { false -> { answer = 0 } }
    answer
}
```

`while condition { ... }` checks the condition before each iteration.
`loop { ... }` repeats until control leaves it. `for item in collection { ... }`
opens `.iterator()` once, then calls `.next()` until `Option.None`. Stored
collections yield borrowed elements. Use `for item in (move collection).into_iterator()`
to transfer elements, or `collection.copy_iterator()` for an independent copied snapshot.
Insertion consumes its element; removal transfers the element and preserves the collection. The yielded
item is unwrapped for the body. A bare iterator without `.iterator()` is not an
iterable. `break` and `continue` target the nearest enclosing loop; completed
loops produce `()`. Loop-body locals do not escape the loop.

Use `return value if condition`, `break if condition`, or `continue if condition`
for guarded transfers. Other statements use `if condition statement` on one line,
or `if condition { ... }` for a block. The condition must be `Bool` and runs first;
a false condition skips the body. A completing `if` produces `()`, discarding any
body result. Body-local declarations do not escape. Use `branch` to choose a value
or express alternatives; `if` has no `else` arm. In `if` and loop conditions,
parenthesize a direct record literal to distinguish its braces from the body.
Use a braced body when an action could be parsed as part of the condition, such
as an action starting with `(` or `[`.

```foster
func main() -> Int {
    let answer = 40
    if answer == 40 answer = answer + 2
    if false {
        answer = 0
        panic("unselected action")
    }
    answer
}
```

## Deferred record fields

Use `field: ??` to explicitly leave a required field uninitialized while constructing a record.
Bind that constructor directly to a local, then assign the field before reading it or using the
whole record. Omitted required fields are still errors. `??` is not a value or an `Option` case.
Initialization is checked on every control-flow path. Incomplete records cannot be passed to
ordinary functions, captured, moved, borrowed as a whole, or placed in containers.

```foster
type Answer { base: Int, extra: Int }

func main() -> Int {
    let answer = Answer { base: 40, extra: ?? }
    answer.extra = 2
    answer.base + answer.extra
}
```

Already initialized fields can be used before the remaining fields are assigned. If construction
is abandoned, initialized fields are cleaned up, but the incomplete record's own `deinit` is not
called. This is general field initialization; it does not create an owning group or permit cycles.

## Named ownership scopes

Use a symbol-shaped label followed by braces to make a resource lifetime visible.
The final expression supplies the result; an empty scope or a final non-expression
statement supplies `()`. Locals stay inside the scope, and remaining owners are
cleaned up on exit. Moving an owned result out transfers its cleanup obligation.
The label names the lexical storage group; it does not declare a variable.

```foster
func main() -> Int {
    let answer = :calculation {
        let base = 40
        :finish { base + 2 }
    }
    answer
}
```

Keep the label and opening brace on the same line. Parenthesize a named scope used
in a `branch`, `while`, or `for` header. References and borrowed closures cannot be
used after their originating scope-local owners are destroyed. `break name` exits
the nearest matching named scope with `()`. `return`, bare `break`, and `continue`
keep their ordinary function and loop targets.

## Optional results, errors, and generic functions

Enums use `enum Name = Case | Other(Payload)`. Cases can carry several positional
values: declare `Created(String, Int)`, construct `Event.Created("report.txt", 42)`,
and match `Event.Created(path, bytes)` in `branch value`. Patterns must supply one
pattern per parameter; use `_` for values you do not need. Use a record payload
when named fields or a reusable data type are preferable.

```foster
enum Event = Created(String, Int) | Finished

func size(event: &Event) -> Int {
    branch event {
        Event.Created(_, bytes) -> bytes
        Event.Finished -> 0
    }
}

func main() -> Int { size(Event.Created("report.txt", 42)) }
```

Use `Option.Some(value)` / `Option.None` for absence and `Result.Ok(value)` /
`Result.Error(error)` for recoverable failure. `null`, exceptions, and Rust-style
`?` propagation are not replacements for these forms.

```foster
import core.result
import core.result.Result


enum InputError = Negative

func identity<T>(value: T) -> T [consume value] {
    move value
}

func nonnegative(value: Int) -> Result<Int, InputError> {
    branch {
        value < 0 -> Result.Error(InputError.Negative)
        _ -> Result.Ok(value)
    }
}

func doubled(value: Int) -> Result<Int, InputError> {
    let checked = try nonnegative(value)
    Result.Ok(checked * 2)
}

func main() -> Int {
    branch doubled(identity(21)) {
        Result.Ok(value) -> value
        Result.Error(_) -> 0
    }
}
```

`try` unwraps success or returns the error from the enclosing function. The
enclosing function must return a compatible `Result` with the same error type.
Prefer it for direct error propagation. Keep `branch` for error conversion or
recovery, and for borrowed results: `try` consumes its operand.
`assert(condition, "message")` stops execution on failure; it does not produce a
recoverable error. Generics use `<T>`; storage groups are named by parameters or lexical scope labels.

## Propagating custom outcomes

Use `try<Case>` to unwrap a selected enum case and return any other case from the
function. The return enum must accept every other case by name with the same
payload types in the same order. A selected case without a payload yields `()`;
a selected case with one payload yields that value. Use `branch` to extract a
selected case with multiple parameters. Other cases may propagate multiple values.
The operand is consumed;
use `move` for an existing owned binding. Keep branches for recovery or adding
error context.

```foster
enum Outcome<T> = Match(T) | Failed(Int)

func doubled(input: Outcome<Int>) -> Outcome<Int> [consume input] {
    let value = try<Match> move input
    Outcome.Match(value * 2)
}

func main() -> Int {
    branch doubled(Outcome.Match(21)) {
        Outcome.Match(value) -> value
        Outcome.Failed(_) -> 0
    }
}
```

## Ownership, references, and closures

A parameter `item: T` takes ownership; `item: &T` borrows automatically at the call.
The body cannot turn a borrowing annotation into an ownership-taking parameter.
The same distinction applies to results: `T` transfers ownership and `&[owner] T`
returns borrowed storage. Use `&item` to create an explicit reference and `[&item]`
to capture a borrow. Ordinary method receivers continue borrowing unless their
contract consumes `self`. Pass an existing owned place to an owned parameter with
`move`; it cannot be used again unless reinitialized. Copy scalars such as `Int`
and fresh temporaries do not need that marker. Explicit `.copy()` preserves the
source when its type supports copying; do not assume every type supports it.

Callable types keep the same parameter ownership distinction. A borrowed function
parameter (`action: &BorrowLength`) borrows the callable itself, while the alias says
whether invoking it borrows or owns its string input:

```foster
import core.string.String

type BorrowLength = func(&String) -> Int
type OwnedLength = func(String) -> Int

func length(text: &String) -> Int { text.length() }
func take_length(text: String) -> Int { text.length() }
func read_with(action: &BorrowLength, text: &String) -> Int { action(text) }
func take_with(action: &OwnedLength, text: String) -> Int { action(move text) }

func main() -> Int {
    let text = "Foster"
    assert(read_with(length, text) == 6)
    take_with(take_length, move text) * 7
}
```

`take_length` owns its input even though its body only reads it. This ownership mode
is stable when the function is stored, forwarded, or called indirectly.

Effects describe permitted access: `read` observes, `mut` changes values, and
`reshape` permits structural changes that may invalidate references into storage.
Read the [ownership guide](ownership.md) before storing or returning references,
mutating a collection with live element references, or defining group contracts.
An ordinary mutable method call does not require manually constructing a reference.

```foster
import core.string
import core.string.String


type Counter { value: Int }

func bump(counter: &Counter) -> () [mut counter] {
    counter.value = counter.value + 1
}

func consume_length(text: String) -> Int [consume text] {
    text.length()
}

func main() -> Int {
    let text = "hello"
    let saved = text.copy()
    let size = consume_length(move text)
    assert(saved.length() == 5)
    let counter = Counter { value: 0 }
    bump(& counter)
    let factor = 7
    let scale = [copy factor] (value: Int) -> value * factor
    scale(size + counter.value)
}
```

`&[name] T` describes a reference associated with a parameter storage group; `& value`
borrows a place. This is not Rust's `&mut T` or lifetime syntax. Closure syntax is
`(argument: Type) -> expression` or `-> { statements }`; explicit captures include
`[copy name]`, `[move name]`, and `[& name]`. Captures and call arguments have
different ownership rules: read [closures](closures.md) before returning a closure
that captures local state. Remote objects and suspension have additional rules in
[remote semantics](remote-semantics.md); do not assume JavaScript async semantics.

## Option and Result ownership

Inspection borrows: `present?()`, `absent?()`, `success?()`, and `error?()` preserve
their receiver. Transformations and extraction consume it: `map`, `map_error`,
`and_then`, `unwrap_or`, `unwrap_or_else`, `or_else`, and `flatten` transfer payloads.
Callbacks receive owned payloads; Result recovery callbacks receive the owned error.
Use `(move value).method(...)` for an existing owned wrapper; fresh results chain directly.

Use `as_ref()` to create an Option or Result containing references into the original
wrapper, then use the same operations on that temporary. Consuming these references
does not consume their targets. They retain the original owner's lifetime and
invalidation rules. Use `copy_option()` or `copy_result()` for an independent wrapper;
every payload type must support `Copy`. No operation implicitly copies a payload.

```foster
import core.option.Option
import core.string.String

func main() -> Int {
    let name = Option.Some("Foster")
    let length = name.as_ref().map((text: &String) -> text.length()).unwrap_or(0)
    assert(name.present?())
    let saved = name.copy_option()
    let text = (move name).unwrap_or("")
    assert((move saved).unwrap_or("") == text)
    length * 7
}
```

## Type and capability branches

Use `is Copy` to test copyability in generic code. The test only reads the value;
the successful arm can invoke `.copy()` and the fallback must handle failure.

```foster
import core.copy.Copy
import core.result
import core.result.Result


enum CopyError = NotCopyable

func attempt<T>(value: &T) -> Result<T, CopyError> [read value] {
    branch value {
        is Copy -> Result.Ok(value.copy())
        else -> Result.Error(CopyError.NotCopyable)
    }
}

func main() -> Int {
    branch attempt(42) {
        Result.Ok(value) -> value
        Result.Error(_) -> 0
    }
}
```

`is Type` checks whether the value satisfies that type, including user-defined
interfaces. The matching arm keeps its original type and gains access
to the established contract. `Copy` uses the same rule; it is not a separate
pattern operation. An `else` or `_` fallback is required. Parameterized test targets are not
yet supported.
See [type patterns](language-design.md#type-patterns) for the bounds.

## Common translation mistakes

| Tempting assumption | Foster rule |
| --- | --- |
| `let` means immutable | Ordinary locals and stored fields are mutable, subject to ownership and effects |
| `if/else` or a ternary chooses a value | Use `branch` |
| `module.function()` calls a module function | Use `module::function()`; `.` is for types and values |
| A zero-argument method is a property | Call `.method()` for every computation; stored fields use `.field` |
| A public record exposes every field | Field visibility is independent |
| Strings count bytes or scalars with `.length()` | `String.length()` counts grapheme clusters; see [Unicode](unicode.md) |
| Any element can be copied out of a list | Copying methods include `copy` in the name and require `Copy` at compile time |
| All collection methods preserve the collection | Some consume it; inspect source effects before reusing it |
| Familiar numeric edge cases are handled automatically | Read bounds, overflow, and division preconditions in the method comments |
| Generated signatures are ready-to-paste source | They include resolved reference notation; copy source declarations instead |

## Floating-point mathematics

Import `core.float` for `sqrt()`, `sin()`, `cos()`, and `atan2(x)`. Angles use radians;
`y.atan2(x)` returns the angle of `(x, y)`, with the y coordinate as receiver. Domain
errors such as a negative square root return NaN. Trigonometric precision can vary
across targets, so compare approximate results using a tolerance.

```foster
import core.float



func main() -> Int {
    let x = 3.0
    let y = 4.0
    assert((x * x + y * y).sqrt() == 5.0)
    let angle = y.atan2(x)
    assert((angle.sin() - 0.8).absolute() < 1e-14)
    assert((angle.cos() - 0.6).absolute() < 1e-14)
    42
}
```

## Byte encoding

Core values expose their default encoding through the read-only `.bytes()` method.
Numeric defaults use little-endian; text uses UTF-8. Choose numeric byte order with
`to_le_bytes()` or `to_be_bytes()`. A Float's default is binary64; use the explicit
binary32 methods for GPU data. These operations preserve their receiver.

```foster
import core.int
import core.int.Int
import core.int.IntConversionError

import core.float


import core.bytes



func main() -> Int {
    let value = 42
    assert(value.bytes().hex() == "2a00000000000000")
    assert(value.to_be_bytes().hex() == "000000000000002a")
    assert(1.0.to_f32_le_bytes().hex() == "0000803f")
    value
}
```

## Check the program before delivering it

From the repository root:

```powershell
cargo run --bin foster -- check path/to/program.fos
cargo run --bin foster -- run path/to/program.fos
cargo run --bin foster -- fmt path/to/program.fos --check
cargo test --test agent_documentation
```

Use `foster test <package>` for `test "description" { ... }` declarations. Keep
core library files in their package context. Use targeted Rust tests when changing
the compiler; check both VM and native behavior when a change affects execution.
Do not change the language just to make an unfamiliar generated program compile.
Resolve errors by checking declarations and the relevant specification first.

Write public API comments in `.fos` source, including ownership, units, bounds,
and failure behavior where applicable. Follow the [documentation standard](../library/DOCUMENTATION.md).
Check the [roadmap](roadmap.md) only to identify proposals, not available features.

## Non-returning paths

Use `panic(message)` for an unrecoverable failure. It has type `Never`, reports a String
message, and performs ordinary failure cleanup. Neither `try` nor `try<Case>` catches it.
A `-> Never` function cannot return a value; a branch arm that panics or transfers control
needs no dummy result.

```foster
func fail(message: &String) -> Never { panic(message) }

func positive(value: Int) -> Int {
    branch {
        value > 0 -> value
        _ -> fail("expected a positive integer")
    }
}

func main() -> Int { positive(42) }
```

## Parameter storage groups

Every parameter name is available in `&[name]`; `self` follows the same rule.
Use explicit groups in returns, nested types, and relationships to another
parameter, such as `view: &[owner] T`. Repeating a parameter's own group on its
outer type is rejected.
A returned borrow can name an ordinary argument without a separate group declaration.
Named blocks define lexical groups for local storage. Incoming parameters retain dependencies
on caller storage; their borrows cannot outlive its owner. An inner block does not
change an outer borrow's origin.

```foster
type Item { value: Int }

func borrow(item: &Item) -> &[item] Item { & item }

func main() -> Int {
    let item = Item { value: 42 }
    let borrowed = :request { :inspect { borrow(item) } }
    borrowed.value
}
```

## Numeric conversions

Conversions preserve their inputs. `Float.from` can round large integers;
`Int.from` truncates toward zero and rejects nonfinite or out-of-range values.
Rounding methods return Float, so choose rounding before converting when needed.

```foster
import core.float


import core.int
import core.int.Int
import core.int.IntConversionError

import core.result
import core.result.Result


func whole(value: Float) -> Result<Int, IntConversionError> {
    let integer = try Int.from(value.floor())
    Result.Ok(integer)
}

func main() -> Int {
    assert(Float.from(42) == 42.0)
    assert(2.5.round() == 2.0)
    branch whole(42.9) {
        Result.Ok(value) -> value
        Result.Error(_) -> 0
    }
}
```

## Leave a named scope early

Use `break name` to skip the rest of `:name { ... }`, including from a nested loop.
The nearest matching enclosing label wins. A labelled exit yields `()`; normal
completion of that scope must also yield `()`. Bare `break` still exits a loop.

```foster
func main() -> Int {
    let answer = 0
    :search {
        loop {
            answer = 42
            break search
        }
    }
    answer
}
```
