# Foster Language Design

This is the implemented syntax reference. For behavioral rules and known gaps,
see the [semantic specification](semantics.md); proposed work belongs in the
[roadmap](roadmap.md). Complete runnable examples are in [Writing Foster](writing-foster.md).

## Language snapshot

Foster is a statically typed, general-purpose language. Concrete types define storage and identity; interfaces define public function requirements.
Interface conformance is structural: compatible public methods satisfy an interface without a declaration.
Matching fields do not make unrelated concrete types interchangeable.
Its memory-safety model uses single ownership with group-parameterized references:
references describe the set of locations they may target, while mutation is expressed as a
function effect.

## Source files and modules

Filesystem structure determines module structure.

- A directory implicitly defines an empty module.
- A `.fos` file defines the body of its corresponding module.
- A same-named file and directory describe one module: the file contains its declarations and the
  directory contains its children.
- Module components must be portable identifiers and may not differ only by case.
- The package source root is implicit and is not itself a named module.

A project may select that source root with `package.source` in a `foster.toml` manifest. The path
is relative to the project directory and defaults to `src`. Without a manifest, a directory passed
directly to a Foster command remains the source root.

`package.entry` explicitly selects a `.fos` filename in that source root, defaulting to
`main.fos` when omitted. Libraries select `entry = "lib.fos"`; executable projects normally
select `entry = "main.fos"`. An explicit entry must exist and cannot contain directory components.
The entry's declarations form the package root: a dependency named `graphics` exposes its
entry through `import graphics`, never `import graphics.lib`. Other files remain submodules.
A different entry and an additional root-level `main.fos` conflict with the package root.
Imports expose public declarations and perform no initialization. `run` still requires a
`main` function in the entry.

Source libraries are packages with their own `foster.toml` and source directory:

```toml
[dependencies]
graphics = { path = "../graphics" }
```

To fetch source from a Git repository and compile it locally, use `uri` and a
full 40-character commit ID in `rev` instead of `path`:

```toml
[dependencies]
graphics = { uri = "https://example.com/team/graphics.git", rev = "0123456789abcdef0123456789abcdef01234567" }
```

Alternatively, select a Git tag with `tag = "v1.0.0"` instead of `rev`.
Exactly one of `rev` or `tag` is required for a URI dependency. Lightweight and
annotated tags are supported; tag names are case-sensitive and select only
the repository's tag namespace, even when a branch has the same name.

Git must be installed. Supported URI schemes are `https://`, `ssh://`, and
`file://`; the repository root must contain `foster.toml`. Branches are not
accepted as revisions. Checkouts are cached under `.foster/sources`
in the command's working directory and reused without network access.
Tags use the first successfully cached checkout; moving a remote tag does not
refresh that checkout. Remove its cache entry to fetch it again. Use `rev` when
an immutable commit identity is required.
Add `.foster/` to your application's ignore file. Transitive dependencies use
the same rules. The dependency key supplies the import alias; the library's
`package.name` supplies its package identity. These source dependencies also
work when building a compiled `.flib` library.

`[discovery] libraries = ["vendor"]` selects folders containing compiled `.flib` dependencies.
These paths are relative to the manifest and are separate from the source root; see
[compiled library discovery](compiled-libraries.md) for naming and conflict rules.

```text
json.fos          json, with declarations
json/
  parser.fos      json.parser
tools/               tools, implicit and empty
  text/              tools.text, implicit and empty
    trim.fos      tools.text.trim
```

Imports use canonical dotted names and may bind an alias:

```foster
import json.*
import json.parser.*
func decode(source: &String) {
    parser::parse(source)
}
```

A module wildcard import binds both the module namespace and its immediate public declarations;
`import json.parser.*` supports both `parser::parse(source)` and `parse(source)`.
A plain module import binds only a namespace for qualified access.
Local and imported values keep ordinary value lookup even when they share a wildcard
namespace's name: `name.member` accesses the value, while `name::item` selects the module.
The same `import` form selects public types, functions without `self`, and constants.
Named imports can use aliases; wildcards select public declarations together:

```foster
import core.result.Result

import std.fs.read_text
import std.fs.*
import shapes.Foo.Child
import shapes.Foo.*
import shapes.Foo.create
```

A wildcard selects only immediate declarations in the named module or type. It does not
recursively import child modules, enum cases, or instance methods. Named imports may use
`as`; wildcard imports cannot. Private members are excluded. Same-module declarations take
precedence over wildcard names. Ambiguous imported names must be qualified or imported with
an alias. Importing a type preserves its identity and makes its associated and instance methods
available through the type and values, respectively.

Child types are declared at module scope with a qualified name, for example
`pub type Foo.Child { pub value: Int }`, and methods use `impl Foo.Child { ... }`.
Child constants likewise use `pub const Foo.VALUE = 42`. The parent must be a declared type.
A child cannot be accessed from another module through a private parent.
Qualified child-type annotations use `Foo::Child`; child factories use `Foo.Child.create()`.

Module qualification uses `::`, while type accessors and runtime value access use `.`. Module
functions, qualified constants, and qualified type names therefore use `::`; associated functions,
enum cases, fields, and instance methods use `.`:

```foster
let decoded = parser::parse(source)
let outcome = Result.Ok(decoded)
let name = user.name
user.rename("Ada")
```

Library operations with one natural nominal receiver are instance methods, such as
`values.map(transform)`, `outcome.map(transform)`, and `document.get(key)`. Use ordinary module
functions for construction and shared algorithms that are not declared interface operations, such as
`toml::parse(source)`, `sequence::filter(move values, predicate)`, or `io::copy(reader, writer)`.

Canonical module identities in imports remain dotted, such as `import std.net.tcp`. This keeps
filesystem module paths visually distinct from selecting a declaration through a module.

Modules and declarations occupy one logical name system. Modules established by a `.fos` file,
a directory, or both are implicitly public and may always be addressed by canonical path. Every
declaration inside a module is private unless explicitly marked `pub`:

```foster
func helper() { }       // visible only within this module
pub func parse() { }    // visible through the module's canonical path
const LIMIT = 100        // module-private compile-time value
pub const VERSION = "1" // visible to importing modules
```

This default applies to module-level function and type declarations. A public declaration may not expose a
private declaration in its public signature.

## Interpolated strings

Ordinary `"text"` strings do not substitute names; `""` is empty text. Triple quotes
open and close an interpolated string, which may span multiple lines:

```foster
let name = "Ada"
let message = """
hello my dear %name%! it's
great to see you
"""
```

`%name%` calls that variable's visible `as_string()` method and inserts its String
result. Each occurrence runs once, from left to right, under ordinary borrowing and
effect rules. Import the module providing the conversion (for example `core.int`).
String itself provides `as_string()` without consuming its source. Use `%name%` for
a name and `%{expression}%` for an expression, such as `%{escape(text)}%` or
`%{price * quantity}%`. The expression runs once and its result is converted through
`as_string()`. Nested braces, comments, quoted strings, and nested interpolated strings
follow ordinary Foster syntax inside the expression. Its closing delimiter is `}%`.

`%%` produces one percent sign. Standard `\n`, `\r`, `\t`, `\"`, and `\\` escapes
apply. Single and double quote characters are ordinary text; an unescaped sequence
of three quotes ends the string. Use `\"\"\"` to insert three quotes.

An opening line containing only whitespace after the delimiter is omitted, as is
the newline and whitespace immediately before a closing delimiter on its own line.
All other whitespace and indentation are retained. Source CRLF line breaks become
LF; explicit `\r` escapes are preserved. Inline `"""hello %name%"""` is also valid.

## Functions and evaluation

`func` introduces a function. Type annotations may state parameter and result types; otherwise the
compiler infers them. Local values use inference. The final statement's value is the function
result: expressions provide their value, bindings and assignments provide the bound or assigned
value, and nested function declarations provide the declared function. Assertions and completed
loops provide `()`. Empty function, method, closure, and test bodies also produce `()`.
A guarded return that does not transfer control and has no following result produces `()`;
use `return ()` for an explicit early unit return. A function or method explicitly declared
`-> ()`, including a nested named function, evaluates and discards its implicit body result.
It does not need a trailing `()` after an assignment, binding, or value-producing expression.
This is equivalent to appending `()` to the body: evaluation, effects, moves, temporary cleanup,
and failure propagation still occur normally. Explicit `return value` statements must match
the declared result type. Inferred results, anonymous closures, test declarations, and functions
with other result annotations keep their ordinary result rules; there is no general conversion
from a value to unit.

Assignment evaluates its complete right-hand expression before evaluating the left-hand place.
The destination is then evaluated exactly once and replaced. For example,
`values[index()] = replacement()` calls `replacement` before `index`.

Other multi-operand expressions evaluate from left to right: callable before arguments, method
receiver before arguments, collection before index, and aggregate initializers in source order.
Failure or control transfer skips operands that have not yet begun.

Locals, declared stored fields rooted in places, and indexed elements rooted in places designate
storage. Compiler-provided computed members produce values even when their implementation shares
storage. They cannot be assigned to. Moving from a stored place invalidates that place; applying
`move` to an already-produced owned value only makes the transfer explicit. Foster currently uses
methods for user-defined computation rather than getter/setter declarations.

`copy` is an ordinary identifier. It denotes a capture mode only in a capture clause
such as `[copy value]`; functions, parameters, and locals may be named `copy`.

`test` introduces a private test declaration identified by a non-empty string. Tests take no
arguments and return `()`:

```foster
test "decoding preserves text" {
    let decoded = decode("Foster".bytes)
    println(decoded)
}
```

Tests use the ordinary function type, effect, ownership, bytecode, and runtime semantics, but do not
enter the module namespace and cannot be called or imported. `foster test` discovers them across a
source package. See [Testing Foster programs](testing.md).

```foster
func double(value: &Int) -> Int {
    value * 2
}
```

### Named scopes

`:name { ... }` evaluates a named lexical scope once. The opening brace follows the
symbol-shaped label on the same line:

```foster
let text = :prepare {
    let temporary = "ready"
    move temporary
}
```

The final expression supplies the result. An empty scope, or one ending with a
binding, assignment, or other non-expression statement, yields `()`, as a branch-arm
block does. Local declarations are visible only inside the scope. Remaining owners
are cleaned up in reverse binding order when it exits, including control transfers
and ordinary language failures. Moving a value out transfers its cleanup obligation;
references and captured borrows must not outlive their origins.

The label names a lexical storage group and an early-exit target. `break name` exits
the nearest enclosing scope with that label, including from nested loops or branches.
It may use a postfix guard: `break name if condition`. An exit produces `()`; a scope
containing a labelled exit must also produce `()` on normal completion. For example,
validation can skip the remaining work without returning from the function:

```foster
func process(valid: &Bool) -> Int {
    let result = 0
    :request {
        break request if !valid
        result = 42
    }
    result
}
```

Labels may repeat or nest; the nearest matching label wins. They do not declare
variables or runtime owners. Labels cannot be targeted from another function or
closure, or after their scope has ended. `return` still exits the function; bare
`break` and `continue` still target the nearest loop. A bare `:name` remains
a symbol value. In a `branch`, `while`, or `for` header, parenthesize a named scope
expression to distinguish its braces from the construct's body.

### Function and method overloads

Functions, associated functions, and instance methods may share a name when their parameter
signatures differ. Every parameter of an overloaded declaration must have an explicit type.
Resolution first filters by argument count and then by compatible parameter types:

```foster
func render(value: &Int) -> String { "integer" }
func render(value: &CodePoint) -> String { "code point" }
func render(left: &Int, right: &Int) -> String { "pair" }
```

An exact parameter match is preferred over a match requiring conversion, so `render('x')` selects
the `CodePoint` overload rather than widening the argument to `Int`. If equally specific candidates
remain, the call is ambiguous and compilation fails. Return types, ownership/effect declarations,
and suspension do not distinguish overloads; declarations that differ only in those properties are
duplicate parameter signatures. Referring to an overload set without calling it is also ambiguous.

Contract composition merges repeated method requirements with identical complete signatures.
A callback that already matches its parameter contract is preferred over adapting
an owned reference argument to a callback borrowing its pointee. Reborrowing an
existing reference preserves its original target rather than adding an indirection.

Requirements with the same name but different parameter signatures remain overloads. The call's
arguments select a signature statically, and contract dispatch invokes that signature on the
concrete receiver at runtime.

### Command entry arguments

An executable entry may remain `func main()`, or take exactly one command-argument record from
`std.process`:

```foster
import std.process.Arguments
import std.process.ProcessError
import std.process.ProcessOutput
import std.process.Process
import std.process.*

func main(arguments: &Arguments) -> String {
    return arguments.executable if arguments.values.empty?
    arguments.values[0]
}
```

The `executable: String` field of `Arguments` is the path or command used to invoke the program.
Its `values: List<String>` field contains the remaining values and does not repeat the executable.
`foster run` accepts these after an explicit `--`; a native executable receives its operating
system command line directly. A `main` with any other parameter list is rejected with `E0901`.
Command arguments must be valid Unicode because Foster `String` preserves valid UTF-8.

Explicit `return` performs an early return. Control transfers may have a postfix `if` guard:

```foster
func first(values: &List<String>) -> String {
    return "" if values.empty?
    values[0]
}
```

The value is evaluated and returned only when the guard is `true`; execution continues with the
next statement when it is `false`. The guard must have type `Bool`.

Conditional execution uses an `if` statement, with a same-line action or a block:

```foster
if spelling.empty? spelling = text(tree, node, "qualType")
if verbose {
    println(spelling)
    println("resolved type")
}
```

The condition is evaluated first. Only a true condition evaluates the action,
including its receiver, arguments, or assignment destination. Within an executed
assignment, the right side still evaluates before the destination. The condition
must be `Bool`. A completing `if` produces `()`, discarding any body result. The
body has its own local scope and can contain declarations, assertions, or control
transfers. A single action must start on the same line as the condition; braces
may start on the following line. Parenthesize direct record literals in conditions.
Use braces when a body's first token (such as `(` or `[`) could extend the condition.
This is statement syntax; use `branch` to select a value or express alternatives.
`if` has no `else` arm. Postfix guards remain limited to `return`, `break`, and `continue`.

`assert` requires a `Bool` condition and may include a `String` message:

```foster
assert(index < values.length)
assert(response.success?, "request should succeed")
```

When the condition is `true`, execution continues and the assertion contributes `()`. When it is
`false`, the current invocation stops immediately with a runtime assertion error. The error
propagates through ordinary calls; a remote invocation delivers it through its future, and a test
runner marks only the current test as failed before continuing with the remaining tests. Assertions
are statements rather than recoverable `Result` values and cannot be guarded with postfix `if`.

`panic(message)` is a non-returning expression requiring one `String` argument.
It reports the message and fails the current invocation using ordinary failure cleanup.
The CLI reports failure with a nonzero exit status. `try` and `try<Case>` do not catch it.

`Never` is an uninhabited type: no value can be constructed with this type. A function
annotated `-> Never` must not return normally. Calls to it and `panic(...)` can appear
where any result type is expected; they contribute no value to a branch join:

```foster
func require_positive(value: &Int) -> Int {
    branch {
        value > 0 -> value
        _ -> panic("expected a positive integer")
    }
}
```

Unguarded `return`, `break`, and `continue`, literal `assert(false, ...)`, and a `loop`
without a reachable break also end their current path. Their branch arms need no dummy
final value. A guarded transfer can continue and is not unconditionally non-returning.
Unreachable source remains subject to name and type checking.

Postfix `if` may only follow a control-transfer statement, so `write(value) if ready` and
`value = next() if ready` are invalid. Use `if ready write(value)` or `if ready value = next()`
for conditional actions, and `branch` when selecting a result value.

`while condition { ... }` checks a Boolean condition before each iteration. It is syntax sugar for:

```foster
loop {
    break if !condition
    // body
}
```

A false initial condition skips the body; `continue` returns to the condition check. The condition
is evaluated once per iteration, and the loop produces `()` when it exits.
Body declarations are local to the loop, for both `while` and `loop`; assignments to
existing outer bindings remain visible after the loop.
Record literals in a loop header may appear inside call arguments, parentheses, lists,
and index expressions. Parenthesize a record literal used directly as the header expression
to distinguish its braces from the loop body.

`for item in collection { ... }` iterates a collection through its `.iterator()` method:

```foster
for item in [1, 2, 3] {
    continue if item == 2
    println(item)
}
```

The collection expression and `.iterator()` call are each evaluated once. A scoped cursor calls
`.next()` before each iteration: `core.option.Option.Some(item)` runs the body and `Option.None`
ends the loop. Built-in collections need no explicit iteration import. Custom collections must
provide `.iterator()` returning a cursor whose `.next()` returns `Option<T>`; a bare iterator
without `.iterator()` is not an iterable.

The item binding exists only inside the body and may shadow an outer name; `_` discards the item.
Conceptually, the syntax expands to the following, with a compiler-generated cursor name and
an enclosing scope that keeps the cursor private:

```foster
let cursor = collection.iterator()
loop {
    branch cursor.next() {
        Option.None -> { break }
        Option.Some(item) -> {
            // body
            ()
        }
    }
}
```

`next()` is evaluated once per iteration. The `Some` pattern unwraps the yielded value, so
`item` has the element type rather than `Option<T>`. `None` exits before the body runs.
The generated patterns resolve to `core.option.Option` even if a user declares another `Option`.

The body value is discarded and the loop produces `()`. `break` exits the loop, `continue`
advances to the next item, and `return` leaves the enclosing function. Nested loops use the nearest
enclosing loop for `break` and `continue`.

`loop` repeats a statement block until control leaves it. `break` exits the nearest enclosing loop,
and `continue` starts its next iteration. Both transfers
may use the same postfix `if` guard as `return`:

```foster
loop {
    item = next()
    continue if item.ignored?
    process(item)
    break if item.last?
}
```

`break` and `continue` do not carry values. A loop that exits contributes `()`, keeping
value-producing selection in `branch`. Their guards must be `Bool`, and using either transfer
outside an enclosing loop is a compile error. Foster has no `throw` statement;
recoverable errors remain ordinary typed `Result` values.

Identifiers may end in `?`, conventionally marking Boolean observations such as `empty?` and
`whitespace?`. Commas separate arguments and generic parameters. Newlines separate statements.
Comma-separated lists allow spaces, comments, and newlines after the opening delimiter,
before and after commas, and before the closing delimiter. This applies to calls, parameters,
list literals, captures, record fields and patterns, enum payloads and patterns, generic lists,
function-type parameters, and effects. Commas remain required in lists that require them;
a newline alone does not replace one. Newlines inside a nested statement block still separate
its statements. This does not add trailing commas to list forms that do not already allow them.
A leading `.` on the next nonempty line continues the preceding expression, allowing field
access and method chains to span lines. A leading `(` or `[` does not continue an expression.

## Values

Module constants use `const`, are private by default, and must have compile-time initializers.
The implemented initializer forms are primitive literals, other module constants, unary-negative
numeric literals, and recursively constant homogeneous lists. Their types are inferred, and their
values are embedded directly into VM bytecode rather than allocated in mutable module storage.
Constants may be referenced before their declarations, but cycles are rejected. Function-local
values are introduced with `let name = value`; later `name = value` statements reassign an existing
local. `const` is deliberately module-level only.

```foster
const RETRY_LIMIT = 3
pub const HTTP_SUCCESS = [200, 201, 204]

func retries() -> Int {
    RETRY_LIMIT
}
```

Implemented built-in and runtime types include:

- `Bool`
- `Int`
- `Float` (IEEE-754 binary64)
- `String`
- `CodePoint`, with literals such as `'F'`, `'λ'`, and `'\n'`
- symbols such as `:json_error`
- homogeneous lists, enforced by the type checker
- `Sequence<T>`, implemented without conversion by `String` as `Sequence<String>`
  and by `Bytes` as `Sequence<Byte>`; stored lists use `Collection<T>`
- unit, written `()`

There is no universally nullable reference type. The core library represents absence with
`Option<T>`:

```foster
enum Option<T> = Some(T)
    | None
```

`Sequence<T>` is a compiler-supported read interface, not a storage representation. Passing a string or byte sequence to a sequence parameter retains the original runtime value and ownership. Its common members are `empty?`, `length`, `head`, and `rest`. For strings, `head` returns one extended grapheme cluster as a `String` and
`rest` remains a `String` when accessed directly; through a `Sequence<String>` parameter,
`rest` has sequence type. A code point has the primitive `.whitespace?` query. Importing
`core.code_point` adds the public `.as_string()` and `.as_int()` methods. `CodePoint` is a
bounded integer-like primitive: it widens losslessly where `Int` is expected, integer arithmetic
and comparisons promote its Unicode scalar value, and arithmetic produces `Int`. This permits
direct arguments and results such as `func ordinal(character: &Int) -> Int { character }` called as
`ordinal('A')`, as well as expressions such as `'9' - '0'` and `character < 32`. Conversion from an
arbitrary `Int` remains checked because surrogate values and values above `0x10FFFF` are not Unicode
scalar values. The `core.code_point` module attaches owner-qualified operations to the primitive,
making imported operations available through calls such as `character.as_int()` and
`character.as_string()`, with checked construction available through `CodePoint.from(value)`.
The bootstrap compiler supplies the `String` and `List<T>` conformances. Type and interface
declarations omit `=`. An `implements` clause lists interfaces separated by commas,
followed by `{ ... }` for the declaration body:

```foster
type Foo implements Sequence<String> {
    source: String
}
```

This is compile-time contract composition. The composed contract's accessible
members become part of `Foo`'s effective contract, but behavioral requirements do not become stored
fields. `Foo` therefore supplies compatible `empty?`, `length`, `head`, and `rest` instance
functions. Implemented interfaces can also supply reusable default bodies, as described under
[default methods and selection](#default-methods-and-selection). Methods always use call
syntax, including zero-argument methods such as `value.head()`.
This keeps method invocation distinct from stored-field access. `Foo` constructors only initialize
fields written in its effective stored-field contract.

Public function requirements are declared in an interface:

```foster
interface Identified {
    func id() -> Int [read self]
    func offset(amount: &Int) -> Int [read self]
}
```

A composing type implements these requirements with receiver functions inside its `impl` block. The
compiler checks parameter ownership modes, result types, effects, suspension, and visibility.
Function declarations inside a type or enum are public by default. Functions in
`impl` blocks are private by default; use `pub func` or `pub static func` for public
implementations. Implementing a public requirement on a public type still requires
a public implementation. Fields and module declarations retain their own visibility defaults.
Compatible public methods satisfy an interface automatically. Listing an interface explicitly checks that promise and makes its defaults available.

Method signatures may use `Self`, including inside a generic result such as
`Option<Self>` or `Option<T>`. It denotes the implementing value type;
adapting a value to a interface presents that result through the contract view.
Required methods use `Self` only for the receiver and result. Other parameters
must use a concrete type or type parameter; a interface can be implemented
by different concrete types, so it cannot promise that another contract value has
the receiver's concrete type. Implementation-only methods may use `Self` in other
parameter annotations because calls retain their concrete receiver type.

The declarations inside `interface` define what is required; the bodies inside `impl` define what is
implemented. An additional public function written only in `impl` is available on that concrete
type, but does not become a requirement when another type composes its contract. Associated
constructors likewise remain in `impl`. Composition carries requirements and eligible public
instance-method bodies under the [default selection rules](#default-methods-and-selection).

Required functions can introduce their own type parameters, independently of the enclosing type:

```foster
interface Transform<T> {
    func map<U>(transform: &func(&T) -> U) -> List<U>
}
```

An implementation must satisfy this requirement for every `U`; a function specialized to one
result type is insufficient. Each call instantiates method type parameters independently. Required
method type parameters must not shadow the enclosing type's parameters. Storage groups
are named by parameters, including `self`.

## Records

Records have nominal constructors and may have generic type parameters.
Their fields define storage and do not form interface requirements. Types and fields are private by default;
filesystem modules remain implicitly public:

```foster
pub type Person {
    pub name: String
    pub age: Int
    internal_id: Int
}

let person = Person { name age internal_id }
```

Construction names every field exactly once. `field: ??` explicitly defers a required field's
initialization; omitted fields are still errors. A constructor containing `??` must be assigned
directly to a local binding. Assign its deferred fields before reading them, borrowing or moving
the whole record, passing it to a call, capturing it, or storing it in another value. Initialization
must hold on every control-flow path reaching a use. Already initialized fields remain accessible.
`??` is only a record-field initializer, not an expression value, `None`, or a default value.
Generic fields retain their declared types and participate in normal inference.

Abandoning or replacing an incomplete record cleans up its initialized fields. Its own `deinit`
runs only if all fields have been initialized. This applies to failure and scope-exit cleanup too.
Deferred initialization does not extend reference lifetimes or introduce collective ownership.

A record with any private field can only be
constructed inside its defining module. Field mutation is controlled by ownership and group access,
not by a `var` marker on the field. Generic records such as `Parsed<T>` participate in ordinary
constraint inference.

Record destructuring selects stored fields by name:

```foster
let { value, input } = parsed
let { value: answer, input: rest } = parsed
let { position: { line, column } } = token
```

Omitted fields need no `..`. The source is evaluated once, and bindings follow
ordinary `let local = source.field` ownership rules: built-in copy fields copy,
managed fields move, and unselected fields remain usable. Moving a field from a
record with `deinit` is rejected. A computed source remains owned until the
containing scope exits; its unselected fields are cleaned up then. Field visibility
is checked normally. Duplicate fields or binding names are errors. The pattern
must select at least one field. Destructuring is available in local bindings and
branch patterns, not parameter declarations. `let` patterns must be irrefutable:
field bindings, `_`, or nested record patterns.

Methods and associated functions are declared inside `impl Type { ... }` blocks. The block
supplies the owning type; member names are unqualified. Every ordinary `func` member
has an implicit first receiver named `self`, with the implemented value type.
Do not declare `self` in the parameter list. Ordinary receivers borrow by default;
effects still describe reading, mutation, reshaping, and consumption of `self`.
`Self` denotes the implemented value type with its generic arguments. Borrowed
results use `&[self] T`. Lowercase `self` is a value and storage-group name,
never a type annotation. `Self` is reserved and cannot be declared as a type or
generic parameter. An associated function uses `static func`, has no receiver,
and is called through the type. It can return `Self`.
Ordinary methods can replace the caller's whole binding with `self = value`.
The receiver retains caller storage when replacement or a borrowed result requires
it. Replacement requires `reshape self` (inferred when effects are omitted) and
invalidates overlapping borrows. No receiver modifier is needed.

```foster
pub type Box<T> { value: T }

impl Box<T> {
    pub static func new(value: T) -> Box<T> { Box { value } }
    pub func get() -> T { self.value }
    pub func map<U>(transform: &func(&T) -> U) -> Box<U> {
        Box { value: transform(self.value) }
    }
}

func example() -> Int { Box.new(42).get() }
```

Block type parameters are available to every member and precede member-specific type parameters.
A member cannot redeclare a block parameter. Specialized targets put explicit generic bindings before the target:
`impl<T> Box<T> { func get() -> T { self.value } }`.
This also permits nested and concrete arguments, such as `impl<T> List<List<T>>`
and `impl<> List<String>`. The target supplies the implicit receiver type.

An implementation parameter may carry interface requirements: `impl Box<T & Copy>`
makes its members available when `T` declares an implementation of `Copy`.
`T` keeps its concrete type; this does not change the type declaration or store a
contract value. Bodies can use the required members. Combine requirements with `&`,
including parameterized contracts, as in `impl Map<K, V & Copy & Display>`.
Explicit interface implementation is required. Parameter types, ownership modes,
return types (including `Self`), effects, and suspension must match the requirements.
Constraints also apply to associated functions and function values. They do not
introduce specialization priority: otherwise identical signatures remain duplicates.
A conditional member cannot fulfill an unconditional requirement for all type arguments.
Conditional members are not inherited as unconditional composition defaults.

Runtime `is` queries whose required methods have conditional implementations are
currently rejected because the VM does not retain generic argument evidence.
Conditional `copy` and `deinit` methods are likewise rejected: their runtime hooks
are selected by nominal type. Use statically checked constrained calls and interface
parameters for conditional operations.

Multiple blocks may group different operations for the same type. They share the type's member
namespace and the ordinary overload and duplicate-declaration rules. Visibility and documentation
belong to individual members; a block does not change access; an explicit interface clause declares conformance. Blocks
contain function declarations only, including intrinsic bindings, and appear at module scope.
Ordinary module functions remain outside blocks. Qualified declarations such as `func Box.get`
are rejected.

Associated functions are declared in the record's defining module, so they may construct records
whose representation contains private fields. Existing method ownership and import rules also
apply inside blocks. Calls retain their existing spelling: `Box.new(42)`, `value.get()`, or
`module::Box.new(42)`. Callable requirements remain in type declarations.

## Type aliases and enums

A `type` definition describes one type: a concrete record with optional implemented interfaces, or a
transparent alias. It cannot declare alternatives with `|`, `or`, or `||`.

```foster
type Text = String
type Items<T> = List<T>
```

Aliases preserve the target type's operations and runtime representation. Alternatives belong
to enums and require explicit case construction and matching. For example:

```foster
enum TextOrBytes = Text(String) | Binary(Bytes)

func length(value: &TextOrBytes) -> Int {
    branch value {
        TextOrBytes.Text(text) -> text.length
        TextOrBytes.Binary(bytes) -> bytes.length
    }
}
```

Tagged cases use a distinct `enum` declaration. Each case has a label and zero or more
positional payload types:

```foster
enum Result<T, E> = Ok(T)
    | Error(E)
```

The labels are scoped enum cases, not names of other types. `Ok(T)` declares a case named `Ok`
whose payload is a `T`; `None` declares a payloadless case. A declaration such as
`enum Event = Created(String, Int) | Finished` carries two values in `Created`.
Construct it with `Event.Created("report.txt", 42)` and extract its values with
`Event.Created(path, bytes)` in a subject branch. Each position accepts a binding,
wildcard, or nested pattern, and construction and matching require the declared arity.
Parameters are evaluated in source order and follow ordinary payload ownership rules.
Record payloads remain useful for named fields and reusable data. Enums synthesize explicit
constructors such as `Result.Ok(value)` and `Result.Error(error)`. Constructors insert a runtime
tag, and subject branches may match those tags exhaustively. Enum values are nominal, and generic
arguments are inferred from construction, calls, and branch patterns.

An enum may place shared contract clauses after its cases:

```foster
enum Foo = Bar(String)
    | What
    implements SomeContract
    {
        pub func describe() -> String
    }
```

The trailing intersection applies to the enum value itself, independent of which case constructed
it. Consequently, every `Foo` value satisfies `SomeContract` and provides `describe`. The defining
module implements a shared requirement with an
ordinary instance function whose receiver is the enum type, such as
`func describe() -> String` inside `impl Foo { ... }`. Its body may branch on `self` when cases need
different behavior. An enum can implement interfaces explicitly,
and calls through such a contract dispatch to the original enum value.

The shared `{ ... }` body declares callable requirements only. Stored fields are rejected because
each case owns only its declared payload; there is no additional record storage shared by every
case.

An enum case may be written without its enum qualifier when its label uniquely identifies a case
in the current module. This applies to both explicit construction and
patterns, allowing `Ok(value)` and `Error(error)` in code centered on one result type. If two enums
declare the same case label, Foster requires the qualified spelling.

## Branch expressions

`branch` is an expression. Use `else -> ...` or `_ -> ...` for a catch-all arm
in either a conditional branch or a subject branch. Both spellings select the
arm unconditionally when reached, in source order. `else` is an arm keyword,
not a nested pattern or an `if` alternative.
A subjectless conditional branch may omit its catch-all arm.
The omitted arm acts as `else -> ()`: when no condition matches,
the branch does nothing and produces unit. Its completing arms must therefore
produce `()`; arms that return, break, continue, or diverge are also allowed.
A conditional branch producing a non-unit value needs an explicit fallback.
Empty branches are invalid.

```foster
branch {
    value < 0 -> :negative
    value > 0 -> :positive
    else -> :zero
}
```

Supplying a subject changes the arms from conditions to patterns:

```foster
branch result {
    Result.Ok(value) -> value
    Result.Error(message) -> 0
}
```

The implemented patterns include enum-case patterns, record patterns, nested payload patterns,
bindings, `_`, and Bool, Int, Float, String, and Symbol literals. Coverage combines
all arms recursively: `true` and `false` cover Bool, and `Some(true)`, `Some(false)`,
and `None` cover an optional Bool. Nested enum alternatives and combinations of
record fields follow the same rule. Omitted record fields are unconstrained;
coverage must include every combination, not merely each field value separately.
A top-level binding, `_`, `else`, or irrefutable record pattern is a catch-all.
Incomplete matches report a missing pattern. Numeric, text, and other open literal
domains still need a covering binding, `_`, or `else`; structural type tests do not establish
exhaustiveness. Coverage does not assume a subject's current literal value or use
arbitrary condition expressions to prove a subjectless branch complete.
For example, `Match({ value, input: rest })` binds selected fields of an enum payload.
`{ value: 0 }` tests a field and needs a later covering arm. Record branch bindings
follow existing enum-pattern binding rules; testing the pattern does not consume
the subject.

An arm may use a statement block after `->`. The block's final expression supplies the arm value:

```foster
branch result {
    Result.Ok(value) -> {
        log("received a value")
        normalize(value)
    }
    Result.Error(message) -> {
        log(message)
        fallback
    }
}
```

The final statement may instead be an unconditional control transfer such as `return`, or `break`
and `continue` when the branch is inside a loop:

```foster
loop {
    branch next() {
        Item(value) -> {
            continue if !acceptable?(value)
            return value
        }
        End -> { break }
    }
}
```

`continue` always targets the nearest enclosing loop; branch arms never fall through to later arms.
An arm block that completes without a final value expression produces `()`. Unlike function bodies, branch-arm blocks do not
use a trailing binding or assignment as their result. An unconditional control transfer
leaves the arm instead of producing a result.

### Type patterns

In a subject branch, `is Type` checks whether the value satisfies that type's
identity or structural interface, without consuming it. A `_` arm is required.
Interfaces match declared implementations with compatible method signatures, receiver results,
and effect bounds. Unrelated concrete records do not match. Numeric conversion is not a type test.

When the subject is a local or parameter, the matching arm retains its original
type and gains evidence for the tested contract. Other arms retain the original type. Testing
a temporary evaluates it once; bind it to a name first to use its narrowed value.

`Copy` follows the same rule as every other interface, resolved through
normal type imports. Testing checks its implementation without invoking it.
Inside that arm, `value.copy()` is available even for an unconstrained generic
parameter and returns its original concrete type. A replacement or potentially
mutating call invalidates the capability evidence; test again before using it.
The operation still needs parentheses, and both arms need compatible results.

```foster
import core.copy.Copy
import core.copy.*
import core.result



enum CopyError = NotCopyable

func attempt<T>(value: &T) -> Result<T, CopyError> [read value] {
    branch value {
        is Copy -> Result.Ok(value.copy())
        _ -> Result.Error(CopyError.NotCopyable)
    }
}

func main() -> Int {
    branch attempt(42) {
        Result.Ok(value) -> value
        Result.Error(_) -> 0
    }
}
```

Supported targets are `()`, scalar types, `String`, `Symbol`, `Bytes`, `ByteBuffer`,
and nongeneric named records and enums, including interfaces.
Type arguments, aliases, intersections,
callable/reference targets, and nested type patterns are diagnosed rather than
silently approximated. Generic receiver declarations can match when their
contract holds for every instantiation; conformance depending on erased receiver
type arguments is not yet supported.
Narrowing grants neither ownership nor additional mutation permission.
Structural record refinements preserve the original place and its reference
groups. Scalar and builtin representation narrowing currently disallows writes,
explicit references, and mutating calls through the narrowed binding.

## Logical operators

`!value` and `not value` are equivalent prefix logical-negation expressions. Both accept a `Bool`
operand, return `Bool`, and bind more tightly than binary operators.

`&&` and `||` also accept `Bool` operands and return `Bool`. They evaluate from left to right and
short-circuit: `left && right` evaluates `right` only when `left` is `true`, while `left || right`
evaluates `right` only when `left` is `false`.

```foster
let valid = index >= 0 && index < values.length
let available = cached? || load_from_disk()
let unavailable = not available
```

`&&` binds more tightly than `||`, and both bind less tightly than equality, comparison, bitwise,
shift, and arithmetic operators. Parentheses can make a different grouping explicit.

## Futures and subprocesses

`Future<T>` names the interface in `core.future`: a public, consuming
`resolve() -> T [consume self, suspend]` method. Compose it using
`type Task implements Future<Int> { ... }`, accept `Future<Int>` as a parameter, or use
it as a generic constraint. `await task` consumes the receiver and calls its
`resolve()` implementation. An immediately ready implementation may omit `suspend`.

Remote requests and subprocess handles both satisfy this contract. `std.process`
provides `spawn(executable, arguments)` and `spawn_with(executable, arguments, options)`.
A successful launch returns an owned `Process`, exposing `pid()`, `poll()`, and
`terminate()`. Await returns `Result<ProcessOutput, ProcessError>` with exit status
and captured stdout/stderr bytes. See [processes](processes.md) for a complete example.

## Remote objects and virtual threads

The section below describes the current executable interface. Both runtimes implement the
[remote lifecycle contract](remote-semantics.md), including owner-scoped cancellation, terminal
failure containment, and typed error outcomes. Compile-time outstanding-request checks reject
unproven completion at owner destruction with `E0730`; the
[supported static proofs](remote-semantics.md#supported-static-proofs) describe their conservative limits.

`remote` transfers a record into an isolated virtual thread. An ordinary function in an `impl` block is an instance method with an implicit `self` receiver. Calling that method through a
`Remote<T>` handle sends a FIFO mailbox message and returns `RemoteFuture<Result<R, RemoteError>>`, satisfying `Future<Result<R, RemoteError>>`; `await` parks the current
virtual thread until the reply arrives. `Result.Ok` contains the method result, while
`Result.Error(RemoteError.Failed(message))` describes an execution failure. Import `core.result`
and `core.remote_error` to name these variants. Domain Result errors remain inside the outer Ok.

```foster
impl Counter {
    func increment(amount: &Int) -> Int {
        self.value = self.value + amount
        self.value
    }
}

let counter = remote Counter { value: 0 }
let updated = await counter.increment(1)
```

The remote object retains mutations to `self` between calls. Values crossing the mailbox boundary
must be owned message values; references, closures, and runtime remote-request handles cannot be transferred. Remote
handles can be transferred. Await consumes its future, so an owned binding may be awaited once.

`remote & value` creates a remote read-only loan instead of transferring ownership. The handle
retains a live view of the owner's record, so later owner mutations are visible to subsequent
remote reads. Read-only remote handles may call only methods whose `self` effects are `read`.
Multiple reads may coexist; owner mutation takes exclusive group access for the duration of the
method call, preventing a remote reader from observing a partially updated record.

```foster
let catalog = Catalog { entries: [] }
let reader = remote & catalog
catalog.add("Foster")
let found = await reader.contains("Foster")
```

The resulting type retains the borrowed group as `Remote<&[group] Catalog>`. Read-only describes
the handle's capability, not permanent immutability of the underlying value.

Borrow-mode remote method arguments use the same mechanism for a shorter lifetime. Because object
the `&Document` parameter borrows, `worker.inspect(document)` sends a live read-only capability;
`worker.submit(move document)` transfers ownership only when the parameter consumes it. The
temporary loan begins when the worker starts the invocation and ends when that invocation returns,
independently of when its future is awaited. Borrowed arguments cannot be mutated, consumed, stored
in actor state, or returned across the mailbox boundary.

## Static types

Foster is statically typed. Concrete types have nominal identity; interfaces describe public
functions and require declared implementation. Every expression has a checked type before execution.

The implemented type system includes nominally constructed records, explicit interfaces and
declared interface composition, transparent type aliases, tagged enums, explicit parametric generics using
`Type<Argument>`, function and intersection types, callable-member contracts, two lossless integer
widenings, and no implicit nullable conversions.

Types, interfaces, and functions may be qualified by modules. The HIR resolves every source-level name
to a local binding, function, module, builtin, or later a type-level definition before type checking.

The unit type is written `()`. The bootstrap compiler also resolves `Bool`, `Int`, `Float`, `CodePoint`,
`List<T>`, `Sequence<T>`, `Remote<T>`, `Future<T>`, callable types with internally inferred
representation erasure, records,
enums, type aliases, generics, and record intersections. Decimal and scientific-notation literals produce
`Float`; there are no implicit conversions between `Int` and `Float`.

Import `core.float` for backend-supported `value.sqrt()`, `angle.sin()`, `angle.cos()`,
and `y.atan2(x)`. Angles and the `atan2` result use radians. Square root preserves
signed zero and positive infinity; negative nonzero inputs return NaN. Sine and cosine
return NaN for infinity. All four propagate NaN without failing execution, and leave
their inputs usable. `atan2` handles all quadrants, signed-zero axes, and infinities;
its range is `[-pi, pi]`. See [scalar semantics](semantics.md#3-values-and-primitive-operations)
for the complete special-value table. Trigonometric precision depends on platform math;
use tolerance comparisons rather than requiring identical last bits across targets.

`Byte` and `CodePoint` widen to `Int` when an assignment, stored field, argument, branch arm, or
function result has an expected `Int` type. The compiler records the conversion in typed output and
produces an `Int` value; it does not merely reinterpret the source value. Widening is not reversed,
does not lift through containers, and does not change unconstrained generic inference. Converting an
`Int` to `Byte` or `CodePoint` remains explicit and checked because not every integer is valid.
`Int` is an always-available Foster type containing private signed 64-bit `RawInt` storage.
Its wrapper construction and storage reads lower directly to scalar values, with no wrapper
allocation. Integer literals, checked arithmetic, and the native 64-bit integer ABI are unchanged.
`String`, `Symbol`, `Bytes`, `ByteBuffer`, and `List<T>` are also always-available opaque Foster
types declared in their respective core modules. `String` contains private `Bytes`, `Symbol`
contains private `String`, `Bytes` contains private compact `RawBytes`, `List<T>` contains private
`RawList<T>`, and `ByteBuffer` contains a private `List<Byte>`. Literals and trusted constructors
lower to the nominal Foster types; raw storage types cannot be named by user modules.
`ByteBuffer` construction, mutation, snapshotting, and freezing are ordinary Foster functions over
that list. Capacity is only an allocation hint and is not observable: the list-backed implementation
may accept `with_capacity` and `reserve` without retaining spare capacity.
Representation-level operations such as `List.push` and functional `List.append` are declared as
owner-qualified intrinsics. Calls resolve their `List` owner before the stable intrinsic key selects
the VM operation, so unrelated types remain free to define `push` or `append`. Their registry
entries declare whether the receiver is read, mutated in place, or consumed, allowing projected
receivers such as `buffer.value.push(byte)` to update their original aggregate. Checked
`from_code_point(Int)` and `parse_float(String)` complete the narrow primitive boundary beneath the
Foster-written core library. Code points convert to integers through `as_int()` and also widen in
expected `Int` contexts.
It performs constraint inference across function calls and records a canonical type for every HIR
expression, local, and function signature. Explicit generic functions use
`func identity<T>(value: T) -> T`; their parameters are rigid while checking the body and freshly
instantiated at each call. It checks operators, calls, branch results,
returns, list construction, and the implemented standard members. An unconstrained type is an error
and asks for an annotation.

This is not Hindley–Milner generalization: an unannotated function receives one inferred type within
a compilation rather than becoming implicitly polymorphic. Polymorphism is always explicit.
Type parameters use angle brackets: `func map<T, U>(...)`. Duplicate type parameters
are invalid. Free functions can use the same interface bounds as implementations:
`func invoke<H & Handler>(handler: &H) -> Int { handler.event() }`. Bounds retain
the concrete argument type and are checked at each call. Method bounds belong on
implementation parameters; required methods cannot introduce additional bounds.
Storage groups need no separate declaration: each parameter name, including
`self`, is available in `&[name]` types and effect paths. Named lexical scopes
`:label { ... }` define groups for local storage; incoming parameter groups retain
the caller's storage origins.

## Standard library — explicit imports

Foster has no prelude. The compiler embeds Foster-written modules under two roots: `core` contains
foundational language types, while `std` contains general-purpose collections, I/O, filesystem,
path, environment, networking, and exact/civil/zoned time facilities. Tools can resolve both roots consistently, but no
declaration is injected into user scope. Programs import every module they use. The supported
surface and runtime boundary are documented in ``.

## Comments and documentation

`//` starts an ordinary line comment. `/* ... */` is a block comment and may be nested. Ordinary
comments do not enter the AST and have no effect on compilation.

`//!` is a module documentation comment and must appear before the module's declarations. Consecutive
module documentation comments are joined with newlines. `///` and `/** ... */` are declaration
documentation comments. Consecutive declaration documentation comments are joined
with newlines and attach to the function, record, type-alias, or enum declaration that immediately follows them:

```foster
/// A TCP connection owned by the runtime.
///
/// Obtain one with `connect` or `accept`.
pub type Connection {
    handle: Int
}
```

Documentation text is Markdown. The compiler retains it in AST and HIR, and the language server
includes it in hover information and completion items. A documentation comment that does not
precede a declaration is an error.

## Types, interfaces, composition, and intersections

`type` declares concrete storage and identity. `interface` declares public functions,
including parameter ownership, result types, effects, and suspension. Interfaces cannot
contain fields or be constructed. A concrete type annotation requires that exact type,
including its generic arguments; an unrelated record with identical fields is rejected.
Declarations use `type Name { ... }` or `type Name implements Interface { ... }`; interfaces
use the same declaration form. Reserve `=` for aliases, such as `type UserId = Int`.
Transparent aliases continue to name their target rather than creating another identity.
An interface annotation accepts any value with compatible public methods; no implementation
declaration is required. Explicit interface lists check a promise and can supply defaults.

```foster
interface Named { func name() -> String [read self] }
type User { name_text: String, email: String }
impl User {
    func name() -> String { self.name_text.copy() }
}
func display(value: &Named) -> Int { value.name().length }
```

Declaration-side `implements` names implemented interfaces, separated by commas.
Interfaces may extend other interfaces with the same `implements` list.
For example, `type User implements Named, Printable { name: String }` promises both
interfaces; `interface PrintableName implements Named, Printable {}` combines their requirements.
Types and enums must supply compatible implementations, even when never constructed or passed
through an interface. Public fields remain concrete storage; they are not interface requirements.
A concrete type cannot appear as an interface bound, composition, or intersection member.
`A & B` requires both interfaces; order does not affect dispatch identity. Generic names and
ownership modes retain their relationships across the whole signature.

An implementation block can assert an interface promise separately from the storage definition:

```foster
interface Counted { func count() -> Int [read self] }
type Items<T> { values: List<T> }
impl Items<T> implements Counted {
    func count() -> Int { self.values.length }
}
```

A constrained or specialized implementation clause applies only when its target and bounds
match. For example `impl Container<T & Copy> implements Snapshot<T>` promises `Snapshot<T>` only for
`Copy` elements. Method signatures, ownership modes, result guarantees, effects, and suspension
must satisfy every implemented interface. A concrete type's public inherent functions need no
separate interface when abstraction over multiple implementations is unnecessary.

Interface parameters and results preserve the original value, storage, nested containers, and
destructor. Borrowing an interface creates no copy; consuming one transfers the original owner.
An interface grants access to its functions rather than exposing the implementing type's fields.
`&[owner] T` records where a borrow originates; `T` independently identifies its type or interface.
`Sequence<T>` is a compiler-supported read interface with the same storage-preserving behavior.

### Default methods and selection

An `implements` list inherits public instance-method defaults. Its order never
chooses behavior. Structural matching alone does not install defaults on a concrete
type. Concrete types contribute no inherited storage or implementation bodies.

An unconditional local instance method for the complete owner overrides inherited
defaults of the same parameter signature.
Without a local method, a single inherited default is used. Reaching the same original
default with the same type arguments through a diamond counts once. Distinct defaults
for the same signature are ambiguous, including on unused types and interfaces.
Resolve them explicitly in an implementation block:

```foster
pub interface First {
    pub func value() -> Int
}
pub interface Second {
    pub func value() -> Int
}
impl First { pub func value() -> Int { 1 } }
impl Second { pub func value() -> Int { 42 } }
type Answer implements First, Second {}
impl Answer { use Second.value }
func main() -> Int { Answer {}.value() } // 42, with either interface-list order
```

`use Interface.method` selects that inherited interface's exported public default
for the named method. Qualified names use `use module::Interface.method`; imports
may alias the interface. Generic providers can be written as `use Interface<T>.method`.
Omitted provider arguments are inferred only when exactly one instantiation of that
interface is inherited. A provider may itself inherit the selected default.

A selection applies to that provider's available overloads and preserves unrelated
overloads. Overlapping selections, duplicate selections, a selection shadowed by a
local method, non-inherited providers, private methods, and requirements without a
default body are errors. Selection belongs to the complete nominal owner: constrained
or partially specialized implementation blocks cannot change it for individual
instantiations. Unconstrained generic implementation blocks can select defaults for
their complete owner, and enums follow the same rules.

There is one selected inherited instance method for each signature. Required
interface operations dispatch to that same concrete implementation. Every method in
an interface's `impl` must implement a declared public instance operation, including
inherited requirements. Default implementations belong to the interface's declaring
module. Shared algorithms are ordinary module functions taking interface parameters;
they are not inherited or overridable. Interfaces cannot define static factories or
private helper methods. Concrete types can define their own associated factories.
All result types, parameter ownership, effects, visibility, and suspension contracts
remain checked;
a selection cannot make incompatible contracts compatible. An additional required
method adds a contract without discarding an inherited body.

Default bodies keep their defining module's lexical scope for names and helpers. They are
specialized and checked with the resulting type as `self`, so calls to another method on
`self` observe the selected implementation. Required contract operations likewise dispatch to the
original concrete value's selected methods in both the VM and native backend. Composition
does not copy private representation fields or private method bodies; inherited code must
type-check against the resulting accessible structure. Associated factories are not defaults.

An `impl Type implements Interface` clause declares conformance separately from storage. Interface
requirements are checked against the original concrete implementation. Merely passing through
an interface does not inject method bodies or change the concrete layout.

## Standard library contracts

Iteration, binary storage, resources, streams, comparison, and hashing use ordinary
interfaces. The [library guide](../library/README.md) locates their
authoritative declarations, effects, and usage examples in `.fos` source.

`for` calls `iterator()` on its source and `next()` on the resulting cursor.
`next()` advances the cursor and returns `Option.None` after exhaustion. Stored
collections return a `BorrowIterator` whose advancement preserves source storage;
owned or generated values use `Iterator`. Stored collection iterator() borrows elements;
into_iterator() consumes the collection and transfers elements. copy_iterator() explicitly
copies elements and requires Copy. `iter::copy_from_sequence` explicitly copies from a
head/rest sequence and requires Copy. String items are generated grapheme-cluster strings.

`Iterator` and `BorrowIterator` declare `next` and `iterator` operations. The latter
has an identity default for loops: general cursors transfer ownership, while borrowing
cursors reborrow their existing position. Shared consumers are functions in `std.iter`, such
as `iter::collect(cursor)` and `iter::fold(cursor, initial, combine)`. Lazy adaptors
are functions in `std.iter.map`, `filter`, `skip`, and `take`; they consume their input
cursor. The `borrow_` functions preserve the stricter `mut` contract of borrowing
cursors and the provenance of yielded references. General consumers permit `reshape`.

Interface checking requires declared implementation and compatible function signatures and effects.
It does not establish behavioral promises such as total ordering, cryptographic
strength, stream progress, or resource authority. Those belong to the operation's
documented contract. See [hash collections](hash-collections.md),
[host providers](host-providers.md), and the
[contract inventory](library-contract-audit.md).

## Ownership and groups

Every value has one owner: a local, containing value, collection, allocation, or global. Moving a
value transfers ownership and leaves the source uninitialized until it is assigned again.

A reference is parameterized by a group describing its possible target locations:

```foster
&[people] Person
```

Parameters use `T` for ownership and `&T` for borrowing. A borrowing parameter
implicitly names its incoming group; `item: &T` and `item: &[item] T` describe the
same group. Keep explicit groups for
results, nested types, and cross-parameter relationships such as
`view: &[owner] T`.

The parameter annotation is a contract on the argument. For example,
`func update(item: &Replace)` accepts an argument satisfying `Replace`
while retaining a reference to that argument's original storage. Its body is
checked against the interface functions and effects. Concrete type annotations instead
require the same type and grant access to its accessible fields and methods. The call does not convert the item's layout to that of the
declaration. Compiler specialization retains the argument's storage layout;
different parameters may receive different layouts satisfying the same contract.

Return annotations require exact concrete identity or structural interface conformance. A returned
owned item retains its original representation, nested containers, and destructor;
returning it transfers ownership. A returned reference preserves the referenced
item's storage and layout. Both expose the declared result contract to the caller.
A result group describes its storage
origins, not an equality between the shapes of the input and output. Providing
a default implementation does not change a contract reference's representation
obligations.

Lexical scopes define groups for local storage. A function signature names incoming groups
using its parameter names. For example, a parameter `people: List<Person>` can supply a result
of type `Option<&[people] Person>`. There are no separate group-parameter declarations.

`self` is a method parameter and follows the same rule: `&[self] T`, including within
`Option`, borrows from the argument passed as `self`. The usual lifetime, invalidation, and
effect rules apply. Collection `borrow` methods use this contract; `remove` returns an owned
value instead.

Reference types do not contain mutability. Mutation is an effect performed by a function:

```foster
func rename(
    person: &Person,
    name: &String,
) -> () [reshape person.name] {
    person.name = name
}
```

References in the same group may alias, including during mutation. Safety comes from tracking which
places may be invalidated, rather than enforcing aliasing-xor-mutability on individual references.

Effect paths use `.field` for a declared field and `$region` for symbolic storage.
`values$items` denotes logical list-element storage; `value.items` denotes a field
actually named `items`. Symbolic components retain their identity through nested
paths such as `owner.values$items.name`. `$captures` is the symbolic root for a
callable's borrowed environment; it is not a parameter or a field. The supported
symbolic names are `$items` in child paths and `$captures` at a callable root.
These names are not declarations of arbitrary new regions.

Effect groups may be projected through stable fields and dynamic-container storage:

```foster
mut entities.rings
reshape entities.rings$items
```

The compiler distinguishes:

- value mutation, which preserves storage identity;
- structural mutation, which may move or destroy child-group members;
- consumption, which uninitializes a place;
- initialization, which makes a place usable again.

A parameter `T` takes ownership; `&T` borrows automatically at ordinary calls.
An existing ownership-bearing source place must be transferred explicitly:

```foster
func enqueue(job: Job) -> () [consume job] { /* ... */ }

enqueue(move pending_job)
```

Explicit user-defined copying is available through `core.copy.Copy`, whose method is
`func copy() -> Self`. The return type `Self` means the concrete receiver type. The separate
`core.drop.Drop` contract declares `func deinit() -> ()`, called automatically at ownership
end before child values are released. Copies create independent owners; moves transfer ownership
and its cleanup obligation. Neither protocol changes implicit scalar copy classification.

Copy values and fresh temporaries do not require `move`. Named `&[group] T` types are reserved
for borrows that participate in first-class references, escaping relationships, captures, or group
effects rather than routine parameter passing.

Function types carry the same contract by parameter position:

```foster
func(&Job) -> ()         // borrows its argument
func(Job) -> ()          // takes ownership of its argument
```

`core.functions` provides names for the three common one-operation callable shapes:

```foster
import core.functions
import core.functions.Predicate
import core.functions.Consumer
import core.functions.Supplier


Predicate<Job> // func(&Job) -> Bool
Consumer<Job>  // func(Job) -> ()
Supplier<Job>  // func() -> Job
```

These are transparent aliases, so they preserve callable parameter ownership and runtime
representation rather than introducing wrapper values. They currently describe pure callbacks;
effect-polymorphic aliases remain future work.

A callable type may explicitly permit mutation through its environment using
`[mut $captures]` or `[reshape $captures]`. These capabilities retain borrowed-capture
lifetime checks and do not grant additional access to explicit arguments, consumption
of captured owners, or suspension. Unannotated callable types still exclude mutation.
See [callback capture capabilities](closures.md#callback-capture-capabilities).

## Inferred and explicit effects

Ordinary functions infer `read`, `mut`, `reshape`, `consume`, and `suspend` from their bodies and
the functions they call. Inference runs to a fixed point for recursive functions. The inferred row
is stored in typed HIR and callable bytecode information, so later ownership checks, remote calls,
and VM lowering retain the contract without source-level suffixes:

```foster
impl Inventory {
    func restock(amount: &Int) -> Int {
        self.count = self.count + amount
        self.count
    }
}
```

When a contract must be written because there is no concrete body, it follows the return type in a
bracketed, comma-separated clause:

```foster
func transform(x: &List<Int>, y: Job, z: &Inventory) -> Int
    [reshape x, consume y, reshape z$items, suspend]
```

Explicit function contracts use the same form and act as checked upper bounds. Loose tokens after
the return type are not valid syntax.

Declaration names are normalized to these positional modes before a callable is stored or erased,
so indirect calls and partial applications do not lose ownership information.

In `callable(fixed, _)`, the callable and `fixed` are evaluated and captured when the partial is
created. Supplied operands are evaluated once from left to right; only placeholder operands are
provided by each later invocation. Their copy, move, or borrow therefore begins at creation rather
than at the first call.

Foster has no surface keyword for callable erasure. `func(&...) -> ...` always describes the
required callable contract. The compiler decides whether a particular value remains a direct
function, is specialized, or needs a representation-erased closure environment.

The compiler implements moves, copy/move/reference closure captures, borrowed-result escape checks,
projected-reference invalidation, group-effect derivation, and ownership-safe remote transfer. See
[Ownership and borrowing](ownership.md) for the source model, compiler passes, runtime backstops,
and implementation limits.

## Errors as values

Recoverable errors are ordinary typed values, conventionally represented with the
Foster-written `Result<T, E>` enum:

```foster
import core.result



func parse(input: &String) -> Result<Json, JsonError> {
    branch parse_value(input) {
        Result.Ok(value) -> Result.Ok(value)
        Result.Error(error) -> Result.Error(error)
    }
}
```

Option/Result status queries borrow their receiver. Transformations and extraction
(`map`, `map_error`, `and_then`, `unwrap_or`, `unwrap_or_else`, `or_else`, and `flatten`)
consume the wrapper and transfer its payload; callbacks receive owned values or errors.
An existing owned binding requires `(move outcome).map(...)`; fresh results can chain
these operations directly. `as_ref()` borrows the active payload into another wrapper,
so its operations preserve the original owner. Independent wrapper copies use
`copy_option()` and `copy_result()` and require Copy for every payload type.
See [the complete ownership example](writing-foster.md#option-and-result-ownership).

The prefix `try` expression propagates an error while yielding a successful value:

```foster
func load(input: &String) -> Result<Json, JsonError> {
    let value = try parse_value(input)
    Result.Ok(value)
}
```

`try operation()` requires `operation()` to have type `Result<T, E>` and the enclosing function
to return `Result<U, E>`. The success types `T` and `U` may differ, but the error type `E` must be
the same; `try` does not perform error conversion. The operation is evaluated exactly once. An
`Ok(value)` produces `value`, while an `Error(error)` immediately returns `Result.Error(error)`
from the enclosing function. Consequently, `try` is only valid inside a Result-returning function.

The VM host boundary follows the same rule for `std.fs`, `std.path`, `std.env`, `std.net.tcp`, the
wall and monotonic clocks in `std.time`, and operating-system entropy in `std.random`.
The language does not provide dedicated `throw` or typed error-effect syntax.
`try` is control-flow sugar over ordinary `Result` values, not an exception mechanism.

`try<Case> operation()` selects a case of the operand's enum explicitly. The case
name resolves against that enum, without importing its constructors. The selected
case yields its payload, or `()` when payload-free. Every other case returns from
the enclosing function: its return enum must declare a case with the same name
and matching payload types in order (including the absence of payloads). The selected
case must have zero or one parameter; use `branch` to extract multiple values.
Non-selected cases propagate all their payload values. Case order and
the two enums' selected/success payload types may differ. Propagation reconstructs
the destination case; it performs no error conversion. Every nonselected case is
checked, even when the operand is visibly constructed with the selected case.

Like plain `try`, this form evaluates and consumes its operand exactly once;
use `try<Case> move value` for an existing owned binding. Plain `try` retains its
`Result.Ok`/`Result.Error` contract. An inferred function/closure return type uses
the operand's enum with independently inferred type arguments; propagation to a
different enum requires a declared return type.

```foster
enum Outcome<T> = Match(T) | Failed(String)
func convert(input: Outcome<Int>) -> Outcome<Bool> [consume input] {
    let value = try<Match> move input
    Outcome.Match(value > 0)
}
```


## Module initialization

Module bodies contain declarations and compile-time constants, not arbitrary runtime startup code.
Resources are created by explicit functions. This avoids observable import order and runtime module
initialization cycles.

Because modules contain no runtime initialization, declarations in different modules may refer to
one another when name and signature resolution can settle the cycle.

## Runtime and implementation

Files, sockets, clocks, and operating-system entropy are exposed through Foster
library wrappers over host services. See [host providers](host-providers.md).
The [VM](vm.md) is the executable semantic reference; [native compilation](native.md)
describes backend support and layout handling. Package boundaries are documented
in the [workspace guide](workspace.md).

After type inference and overload selection, the compiler finalizes a call plan for
each checked call. The plan records the target, instantiated parameter contracts,
receiver and argument evaluation, callable views, generic arguments, effects bound
to caller storage, declaration-side result provenance, conservative result-loan
fallbacks, and failure propagation. Result-loan fallbacks distinguish closed builtin
values from contracts that can conceal borrowed fields, and retain argument and
receiver dependencies for unknown callable targets. Failure propagation distinguishes
ordinary calls, unhandled host failures, and failures contained in results or remote
futures. Ownership lowering consumes this evidence without reconstructing it from
callee syntax or intrinsic names. Ownership analysis and
shared code generation consume these decisions together. Plans are rebuilt after
cached body inference is restored, so expression identities and inferred effects
belong to the current compilation. Inferred interprocedural result dependencies
remain ownership-analysis evidence; physical layouts and ABI adapters remain
backend decisions. Both backends retain independent executable verification.

Shared SSA optimizations submit candidate graphs through one publication operation.
Replacing a function registers its invalidated evidence. Publication validates SSA,
source metadata, and write bindings; rebuilds flow, place, projection, and cleanup
evidence; and propagates result-schema refinements to dependent callers. Each pass
supplies its own preservation proof: scalar replacement can eliminate proven
non-escaping records, while method expansion retains the caller's storage identities
and the general optimizer tracks remapped values and blocks. A failed check discards
the candidate without changing the original shared program. Unaffected evidence is
reused when its graph and dependencies remain unchanged.


## Numeric conversions

Use `Float.from(integer)` for nearest, ties-to-even conversion and `Int.from(float)`
for checked truncation toward zero. The latter returns `Result<Int, IntConversionError>`;
use `try` to propagate failure. Choose rounding explicitly with Float's `floor()`,
`ceil()`, `round()` (nearest, ties to even), or `truncate()` before conversion.
These are ordinary associated functions and methods, not cast syntax.
