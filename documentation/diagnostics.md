# Foster diagnostics

Errors should explain what failed, why the relevant rule applies, and what the developer can do
next. When inference supplies the rule, expose the inferred contract and its cause rather than
requiring the developer to reconstruct it from another function's implementation.

Compiler diagnostics are semantic data rather than preformatted strings. A diagnostic can carry:

- a stable error or warning code;
- one primary source span;
- any number of labeled secondary spans;
- explanatory notes;
- actionable help text;
- the source module that owns its byte-offset spans.

The terminal renderer uses Ariadne. The language server consumes the same diagnostic object and
preserves its code, primary range, label explanations, notes, and help. Compiler phases should not
format source locations into their message text or discard spans by converting an error to a plain
runtime string.

Argument-count errors identify the called function, member, or named callable and underline the
failing call. The `in module.function` prefix identifies the enclosing function, not the callee.
For example, an error inside `integer_text?` for `unsigned.slice(2)` names member `slice` as the
operation expecting two arguments. Method argument counts exclude the receiver.

Equality type errors label both operands with their full types, including generic arguments such as
`Option<CodePoint>` and `Option<String>`. The language server publishes secondary labels as clickable
related locations as well as including their explanations in the diagnostic message.

Callable-contract errors identify incompatible parameter ownership modes, effects, suspension,
or callable representation. Effect failures show the callback's disallowed effects and the
permissions of the expected contract. Effects on borrowed captures refer to enclosing storage;
they are distinct from updates to state owned by the callback. An explicit function effect bound
also covers effects of calls made by its body. These explanations do not expand permissions.

Ownership diagnostics currently reserve these codes:

| Code | Meaning |
| --- | --- |
| `E0382` | A value is used after ownership moved, or before all paths initialize it. |
| `E0401` | A projected borrow is used after a `reshape` or `consume` invalidated it. |
| `E0402` | A returned value exposes a borrow that its result contract cannot carry. |
| `E0403` | A value borrowing an owner is stored back into that same owner. |
| `E0507` | A borrowed parameter is consumed instead of declaring ownership with `T`. |
| `E0728` | A loan required after suspension is not backed by storage in the parked invocation. |

These identifiers are defined once in `compiler/src/ownership/diagnostics.rs`. Their semantic categories are
stable within an ownership-model version; wording, labels, and help may improve without changing the
code. Reassigning a code to a different category requires an ownership-model version increment.

`E0382` distinguishes a known ownership transfer from storage that is not initialized on every
path, and labels the transfer when available. Borrow-escape errors explain which invocation owns
the storage and why a returned reference cannot extend its lifetime. Adding a result group cannot
keep a local or an owned parameter alive; return ownership or borrow caller-owned storage instead.

For example, `E0401` identifies three distinct events: the invalid use as the primary label, the
binding that retained the borrow, and the operation whose effect invalidated it. Help recommends
moving the use before the reshape or reacquiring the reference afterward.

Invalidation errors also explain why the operation ends the borrow. For effectful calls, notes
name the relevant inferred, declared, or published effect and the caller storage it affects.
Inferred effects are traced through checked call substitutions and ownership MIR to a declared
contract or a move/replacement in the body. Explanations follow affected paths rather than unrelated
mutations, terminate across recursive calls, and stop at explicit or indirect callable contracts.
Same-module call sites receive secondary labels; cross-module causes retain qualified names in
notes without attaching foreign source offsets. Traces are bounded for readability and report when
a deeper implementation cause cannot be shown. These explanations do not change borrow validity.

Ranges are UTF-8 byte offsets internally. Terminal rendering resolves them against module source;
the LSP boundary converts them to UTF-16 line and column positions. Tests cover both structured
fields and rendered output so changing prose or losing a label is intentional and reviewable.

The language server uses the same checked frontend phases as the CLI `check` command, with
interactive recovery enabled. When a semantic error is confined to a function body, tooling keeps
the declaration and signature, collects independent body errors in a batch, substitutes empty
bodies for that batch, and resumes checking so unrelated
functions receive current type information. The original error remains a published diagnostic;
strict compiler entry points still reject the source. Errors outside a recoverable input function
fall back to the last-good semantic snapshot. The LSP does not require executable lowering for
hover, navigation, or diagnostics, so library and incomplete editor packages do not need a `main`.
Shared-SSA sealing, final bytecode verification, and native supported-subset errors are reported by
build/run commands. LSP tests keep source-builtin names and parameter metadata synchronized with the
authoritative intrinsic registry; intrinsic-backed library functions otherwise use their ordinary
Foster declarations for tooling.

Within a recovered body, method navigation on a parameter can use its retained declared type.
This fallback only selects a method when the receiver identifies one unambiguous implementation;
it does not infer missing local-variable types or choose between overloads.

The LSP reuses eligible unchanged body results and cancels obsolete analysis. See
[interactive checking](incremental-checking.md) for invalidation rules, recovery boundaries,
and the analyses that still run across the package.

The remaining compiler phases should migrate incrementally to this representation. Parser errors
already retain line and column positions and are adapted into a primary label; type, group, effect,
package, and VM-verifier errors still contain cases that need richer phase-specific spans and
codes.

`foster check <path> --dump-ownership` prints deterministic ownership MIR, loan ancestry, result
provenance, and inferred region point sets. The dump begins with language and ownership-model
versions and is suitable for golden tests and bug reports.
