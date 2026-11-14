# Foster effect derivation

Effects state what a function may do to an ownership group. Most functions omit an effect clause;
the compiler derives their contract from typed HIR and stores it on the function. Explicit clauses
are useful for callable contracts and for APIs that intentionally publish an upper bound.

```foster
func set(value: &Int, next: Int) -> Int [mut value] {
    value = next
    value
}
```

A callable type fragment can publish the same contract without a body:

```foster
func(&Event) -> () [mut application, suspend]
```

Effect clauses follow the result type or, for an anonymous closure, the arrow. They are bracketed
and comma-separated. Loose suffixes such as `-> Int mut value` are not valid Foster syntax.

## Effect model

Access permissions form an ordered family:

```text
read < mut < reshape
```

- `read group` observes values owned by the group.
- `mut group` permits in-place scalar writes while preserving borrowed storage.
- `reshape group` may change storage structure and invalidate projected references.
- `consume group-or-parameter` permits ownership extraction and is independent of the access
  ordering.
- `suspend` is a function property rather than an effect on one group.

The descendant-extraction permission of `mut owner` does not authorize replacing
ownership-bearing storage. Assigning a record, collection, or other non-copy value
to a field requires `reshape` on that field, because the previous value's storage
can be destroyed. Scalar assignment remains `mut`. Transferring ownership of the
complete owner still requires `consume owner`.

An owned built-in scalar parameter receives a value copy. Passing a scalar binding,
receiver, field, or indexed element to that parameter does not consume its caller's
storage. Evaluating the argument still reads that storage. Borrowed scalar parameters
retain their storage effects; writing through `&Int` still requires `mut`.

Effects use structured paths. A root permission covers its descendants, while a child permission
does not cover its parent or siblings.

Paths sharing a prefix can be grouped: `[mut list(item, size)]` expands to
`[mut list.item, mut list.size]`. This grants access only to the listed paths, not
the entire `list`. Grouping also works for `read`, `reshape`, and `consume`, and
members may mix symbolic regions and fields, such as `[read inventory($items.count, owner)]`.
Groups must be nonempty; a trailing comma is allowed. Dotted paths remain valid.

```text
mut inventory          covers mut inventory$items and mut inventory$items.count
mut inventory$items    does not cover mut inventory or mut inventory.owner
```

The parser represents a target as `GroupPath { root, children }`. Indexed list storage uses the
symbolic `$items` child, so an in-place `push` derives `reshape values$items`.

## Inferred and explicit contracts

Reading a parameter listed in the signature needs no extra `read` entry. An
explicit effect clause must still cover mutations to that parameter.

For a function without an explicit clause:

```text
effects(signature) = fixed_point(derived_effects(body))
```

Inference runs to a fixed point because recursion and mutually dependent calls can propagate
effects and suspension. Capture classification feeds back into the process so closure ownership
and callable parameter modes are stable before final checking.

For an explicit clause:

```text
derived effects(body) subset-of declared effects(signature)
```

A missing permission is a compile error. A stronger permission or `suspend` marker that the body
does not need produces a warning through the compiler diagnostic channel. Over-declaration remains
sound, but callers should see the narrowest useful contract. Public root bounds such as
`[mut self]` deliberately abstract over storage paths: a body that requires `mut self.state`
does not produce a path-narrowing warning for that public bound. Unused permissions and stronger
effect kinds still produce warnings, as do unnecessarily broad private helper bounds.

For a stable public API, state explicit bounds using the receiver and parameter groups rather
than private fields: `[read self]`, `[mut self]`, or `[reshape self]`. Keep detailed path effects
in private helpers and body inference. `List$items` is a documented logical projection of
element storage and remains available. A transfer from a private receiver field is exposed as
`[consume self]`, requiring `(move value).method(...)`; it must not be weakened to mutation.
Inference itself is unchanged. An unannotated public function still publishes its inferred
effects; explicit bounds are how an API chooses stability over that implementation precision.

Calls dispatched through a required method use that method's declared bound, including
group paths and suspension. A purer default implementation does not narrow the call's
effects: the original item may supply another conforming implementation. Mutation bounds
still require caller storage, and reshape bounds still invalidate overlapping borrows.

The entry-point `main` may await without publishing `suspend`, because Foster code never calls it.

## Group identity and ownership

References carry the group they borrow:

```foster
&[people] Person
```

The type checker tracks an owner group for each relevant local:

- a `&[g] T` parameter belongs to `g`;
- a local initialized from a reference retains that reference group;
- ordinary parameters expose their incoming storage under their parameter names, including `self`;
- owned locals belong to their lexical group; internal frame effects stay out of public contracts.

Frame-local effects are implementation details and are filtered from public contracts. This is why
ordinary mutation of a local record does not force a source annotation.

`self` is accepted as an effect root only for an instance method, whose receiver is
implicit. Do not declare `self` in the parameter list:

```foster
impl Counter {
    func increment(amount: &Int) -> Int [mut self] {
        self.value = self.value + amount
        self.value
    }
}
```

A non-method declaration containing `mut self` is rejected. Assigning a new value
to the whole borrowed receiver (`self = value`) derives `reshape self`, so an
explicit effect bound must permit reshaping. Field and indexed assignments derive
`mut` for built-in copy values and `reshape` for ownership-bearing or unconstrained
generic values. A broad `mut self` clause does not cover `reshape self.child`.

## Operations that derive effects

The effect walker covers every implemented HIR expression and statement. The important cases are:

| Operation | Derived capability |
| --- | --- |
| Read through a borrowed place | `read` on its structured group path |
| Assignment through a reference | `mut` for built-in copy values, otherwise `reshape`, on the reference group |
| Scalar field or indexed assignment | `mut` on the rooted place path |
| Ownership-bearing field or indexed replacement | `reshape` on the rooted place path |
| In-place list `push` | `reshape <group>$items` |
| `move place` | `consume` on the place path |
| `await expression` | `suspend` plus effects needed to produce the future |
| `try expression` | effects needed to consume its `Result` operand; the error edge returns from the enclosing function |
| Direct, method, or callable invocation | instantiated callee effects |
| Record/list/enum-case construction | effects of each supplied expression |
| `remote value` | effects needed to construct the transferred value; actor `self` effects are cut |

Functional `List.append` does not derive `reshape`; it returns a new list. The intrinsic policy is
centralized so future in-place operations must declare their effect instead of being recognized by
scattered name checks.

## Call delegation

Direct functions, instance methods, closures, erased callable values, and partial applications all
retain the same effect and suspension information.

At a call site, each incoming parameter group is independently substituted from the corresponding
argument. Child path components survive substitution. A method's
`self` effect is instantiated according to its receiver:

| Receiver | Meaning of the callee's `self` effect |
| --- | --- |
| Frame-owned local record | Internal frame group; filtered from the caller contract |
| Borrowed record from `&[g]` | Delegated to `g` |
| Owned `Remote<T>` | Cut at the actor boundary |
| `Remote<&[g] T>` | Only `read self` is permitted and maps back to `g` |

A remote method call enqueues work and returns a future; it does not itself suspend the caller.
Evaluating `await` derives suspension. Owned remote arguments cross as messages. Borrow-mode remote
arguments are call-scoped read-only loans whose read effects map back to the caller's group.

## Verification at abstraction boundaries

Permission checking and permission explanations share the same relation in
`types::permissions::PermissionExplanation`. The result identifies the required
effect, a covering grant (or the closest insufficient ancestor grant), and whether
the permission comes through a borrowed-capture capability. Interface conversion
checks implementation effects against the exposed method contract; callable
conversion checks effects after aligning parameter groups. Suspension and parameter
ownership modes are checked separately. `mut` and `reshape` permit the existing
descendant-extraction operation, but neither permits consuming that owner itself.

Callable result provenance is checked before argument origins collapse into a
caller group. This includes references nested in corresponding record/enum generic
arguments and sequence/future wrappers, as well as direct reference results.
Callback parameter contracts are checked contravariantly. Partial application keeps
the supplied operands' captured effects and dependencies; reborrowing keeps the
original storage group. A broader published upper bound remains valid, and calls
must respect that bound even when the selected implementation is purer.

For a missing permission, diagnostics explain both sides of the decision and, when
available, label the call whose substituted effect requires the access:

```text
This call requires `reshape` access to `owner`; the enclosing contract grants
`mut` access to `owner`. That grant does not cover the required operation.
```

This permission explanation is separate from a loan diagnostic. A call with
sufficient permission can still invalidate a live borrow; the loan diagnostic
continues to identify its origin, invalidation, and later use. Finalized call plans
retain callee effects and bound caller places, and ownership analysis resolves
those places through MIR provenance. Type abstraction does not replace that storage
or authorize discarding its dependencies.

## Closure effects

Lowered closures retain the storage origins of their captures. Capture seeding records the
provenance of captured `LocalId`s before walking the closure body. `[& value]` captures contribute
their external group; owned environment mutation remains frame-internal.

Anonymous closures may state a latent contract after the arrow:

```foster
let update = [& value] (next: &Int) -> [mut state] {
    value = next
}
```

The compiler combines capture-derived requirements with this explicit row and checks the body
against the result. Function types preserve effects, suspension, and positional consuming modes:

```foster
func(Job) -> () [mut queue, suspend]
```

Erasure and indirect calls therefore do not discard ownership behavior.

## Compiler implementation

The relevant implementation is split by responsibility:

- `compiler/src/typecheck/effects.rs` walks typed HIR, derives structured group paths, delegates calls, and
  records suspension.
- `compiler/src/typecheck/predicates.rs` defines effect subset/coverage and callable contract helpers.
- `compiler/src/hir/ownership.rs` validates parameter names used in group contracts and seeds reference-capture effects.
- `compiler/src/ownership/` validates positional consume modes, moves, initialization, and partial moves on
  control-flow basic blocks.
- `compiler/src/diagnostic.rs` carries over-declaration warnings and their source spans.

Compilation first infers effects, updates HIR, and repeats until no function contract changes. It
then performs a final checked type/effect pass before loan and ownership validation.

Contract-origin checks share one traversal of matching reference, collection,
remote, future, and nominal generic shells. Callable inputs reverse the checking
direction; results preserve it. The traversal never treats interface fields as
the original item's layout. Permission compatibility and writable-storage
invariance remain separate checks; sharing the traversal does not weaken either.

## Current limits

Provenance can become conservative:

- provenance through indirect or erased callable results is conservative;
- structural invalidation metadata currently covers the implemented list-storage model rather
  than a general user-defined collection protocol;
- path-disjoint reasoning beyond named fields and the initial `items` model is limited; and
- branch joins conservatively retain an invalidation even when richer path facts could prove one
  arm unreachable.

These are precision limits, not syntax placeholders. The current compiler enforces root and child
effects, multiple group substitutions, explicit closure rows, move-out consumption, suspension,
remote boundary cuts, and warnings for unnecessarily broad explicit contracts.
