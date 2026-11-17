# Working in the Foster repository

Foster is its own language. Do not translate Rust, Python, JavaScript, or other
language syntax by resemblance. The compiler is implemented in Rust; programs
and the standard library are written in `.fos` files.

## Before writing Foster

1. Read [Writing Foster](documentation/writing-foster.md). Its complete examples are checked
   by `tests/tooling/agent_documentation.rs`.
2. Find a nearby `.fos` example and read the declarations of the library methods
   you plan to use. Search `library/` for the exact method and its effects.
3. Consult [language design](documentation/language-design.md) for syntax and
   [semantics](documentation/semantics.md) for the behavioral contract. For moves, references,
   or mutation, also consult [ownership](documentation/ownership.md).

## Rules that are easy to get wrong

- Use `type Name { ... }` for concrete storage and identity, and `interface Name { ... }`
  for public function requirements. Composition is `type Name implements Interface { ... }`;
  reserve `=` for aliases such as `type Id = Int`.
  Compatible public methods satisfy interfaces automatically. An `implements` list or `impl Type implements Interface`
  checks an explicit promise; concrete fields do not form structural contracts.
  Interface-list order never chooses defaults. Resolve distinct inherited defaults with
  `use Interface.method` inside an `impl` block, or define a local method. The same
  inherited default reached through a diamond counts once; selections preserve all contracts.
  Every interface implementation must supply a declared public instance operation.
  Define defaults in the interface's declaring module. Put shared algorithms in ordinary
  functions taking interface parameters; put factories on concrete storage types.
- Use `func`, mutable `let`, newline-separated statements, and `()` for unit.
  Bindings and assignments produce `()`. Result annotations check the body's result;
  a `-> ()` body ending with a non-unit expression needs a final `()`.
- Use `branch` to select a value. Use `if condition statement` or
  `if condition { ... }` for conditional execution; a completing `if` produces
  `()`. Postfix `if` only guards `return`, `break`, or `continue`. `if` has no `else`.
  Branch fallback arms accept `else -> ...` or `_ -> ...`; nested wildcard patterns use `_`.
- Use dotted imports, `module::function()`, `Type.factory()`, `Enum.Case(...)`,
  `value.field`, and `value.method()`. Zero-argument methods still require `()`.
- Imports expose public declarations; a public type does not make its fields public.
  Modules, types, functions without `self`, and constants use the same `import` form.
  `import module.*` binds the module namespace and selects immediate public declarations
  together; a separate `import module` is unnecessary. Use `as` for named aliases.
- Methods and required methods have implicit `self`; omit it from parameter lists.
  Function declarations in types and enums are public by default; `impl` functions
  are private by default and need `pub` for public implementations.
  Use `static func` inside an `impl` for associated functions without a receiver.
  `Self` is the implemented value type; `self` is the value and storage group.
  Borrowed results use `&[self] T`; ordinary receivers borrow by default.
  Use `item: &Replace` to borrow; `item: Replace` takes ownership. A borrowed parameter names its storage group
  implicitly and keeps the argument's layout. Explicit groups remain for
  relationships such as `view: &[owner] T` and borrowed results.
  Return annotations are contracts too: owned results transfer the original item;
  borrowed results keep their original storage. Groups describe provenance rather
  than shape. Nested containers and destructors retain their original identity.
  Ordinary methods can replace the caller's whole binding with `self = value`;
  replacement requires `reshape self` (inferred when effects are omitted) and
  invalidates overlapping borrows.
  Specialized targets use `impl<T> List<List<T>>` or `impl<> List<String>`.
- Parameters of type `T` take ownership; `&T` borrows automatically at calls. Owned parameters take an existing
  owned binding with `move`. Explicit reference types use groups, not Rust lifetimes.
- Effect paths use `.field` for actual fields, `$items` for logical list-element
  storage, and `$captures` for a callable's borrowed environment. These are distinct.
- Read the actual API before choosing a collection operation: consuming a collection,
  borrowing it, and copying elements have different contracts.
- Generated API signatures show resolved reference notation. Use `.fos` source and
  the writing guide for syntax to copy.

## Validate the work

From the repository root, use the checkout's compiler:

```powershell
cargo run --bin foster -- check path/to/program.fos
cargo run --bin foster -- run path/to/program.fos
cargo run --bin foster -- fmt path/to/program.fos --check
cargo test --test agent_documentation
```

Run the relevant Foster tests with `cargo run --bin foster -- test <package>` and
targeted Rust tests for compiler changes. Test foundational library modules in
their `library` package context; compiling `core/int.fos` alone changes its module
identity. Check `--help` before guessing command options.

Keep code, examples, tests, and documentation consistent. Follow the
[development policy](documentation/development-policy.md): maintain the current contract,
without compatibility shims for obsolete pre-release behavior. For library API
comments follow [the documentation standard](library/DOCUMENTATION.md); update
both required-method and implementation comments when both exist.

Prefer implemented documentation and tested source over roadmap proposals. If
they disagree, reproduce the discrepancy and report it; do not invent syntax or
weaken ownership checks to make an example compile. Preserve unrelated changes.
