# Native compilation

The host-native AOT backend uses Cranelift; scalar, aggregate, concrete and erased
callable, list, string/bytes, erased-value, local-reference, closed-world interface,
local remote-actor, and stackful virtual-thread execution is supported. Filesystem, path, environment,
clock, entropy, and TCP host services are executable. Actors use the same May coroutine scheduler
as the VM.

`foster build --native` compiles the functions reachable from `main` into a native object and links
that object into a standalone executable with the installed Rust toolchain. `main` may take no
parameters or one `std.process.Arguments` value:

```powershell
foster build benchmarks/fibonacci.fos --native -o fibonacci.exe
./fibonacci.exe
```

Without `-o`, a source file produces a sibling executable with the source extension removed. A
directory package produces `main` (or `main.exe` on Windows) inside that directory. `--optimize`
is the default; `--no-optimize` disables shared SSA, Cranelift, and linker optimization.

Optimized native compilation removes redundant scalar copies and block parameters, threads
jump-only blocks, and reserves addressable stack storage for values used by reference.
Ownership operations, checked arithmetic, and cancellation behavior remain intact.
Generated functions probe stack pages inline before allocating large frames, in
both optimization modes. This lets Windows commit guard pages as addressable
homes and cleanup storage grow the stack.
Erased callable invocations have bounded fast paths for reachable closure targets with
matching native signatures. Code and environment-descriptor guards preserve the original
indirect ABI as a fallback, including reference adapters. Selected targets share the caller's
execution context. Small acyclic scalar closure bodies can be inlined with every original
poll retained; managed captures keep their original environment and per-invocation cleanup.
Callable storage exposed by a checked reference uses the uniform callable representation
before the reference is created. Verified storage identities select this representation;
stack-allocation hints do not. Borrowed effectful callable parameters therefore keep the
caller's binding and original capture environment, including mutation, reborrowing, and
replacement under the ordinary ownership and effect rules.
The [31-workload comparison](../research/results/native_cleanup.md) measured 30.4% less
runtime across 14 benchmark families, with native build times roughly unchanged.
VM bytecode remains unchanged.

The shared Rust runtime is compiled once per runtime source, Rust toolchain/host, and optimization
mode, then reused across native builds and compiler processes. Each executable still compiles its
own Foster object and a small startup shim containing its string constants and entry signature.
The runtime is linked statically, so the resulting executable does not need the cache to run.

The first runtime build uses Cargo with an embedded manifest and lockfile to build May and its
dependencies. These must be available in the Cargo cache or downloadable. May and its dependencies
are linked statically into the executable. Subsequent builds reuse the cached runtime and link
artifacts; deployed executables need neither Cargo nor the cache.

Stable runtime code lives in the ordinary Rust `runtime` workspace crate. The compiler embeds
those source files for distribution and appends ABI checks when building the cached archive.
Both backends share the `host` crate for host contexts, path resolution, clocks, and TCP services;
the compiler does not link the program-facing native ABI runtime. Workspace Cargo checks,
Clippy, and runtime unit tests cover the extracted source directly.


By default, runtime archives live in `%LOCALAPPDATA%/foster/native-runtime` on Windows and
`$XDG_CACHE_HOME/foster/native-runtime` (or `$HOME/.cache/foster/native-runtime`) elsewhere.
Set `FOSTER_NATIVE_CACHE_DIR` to select another directory, for example a CI cache or
`target/native-runtime-cache`. Removing that directory forces a rebuild on the next native build.
Concurrent builds share a lock for each runtime version; failed builds are retried rather than
published as usable cache entries. Allocation-instrumented runtime tests build their own runtime
and do not use this production cache.

Use `--emit native-ir` to print the deterministic, verified code-generation IR without linking:

```powershell
foster build benchmarks/fibonacci.fos --native --emit native-ir
```

## Shared executable type conversion

`codegen::types::{ExecutableType, Specialization}` defines the logical schemas shared by
specialization, SSA metadata, layout selection, and bytecode verification. Semantic `types::Type`
describes source requirements; `ExecutableType` retains executable shape and ownership modes;
legalized SSA types and physical layouts select representation, sizes, alignment, and offsets.
The shared definitions and substitution helpers have no VM dependency. Layout construction
consumes the neutral `ProgramMetadata` shared by both backends.

`Unknown` means unavailable analysis information: it is the verifier's top type and cannot
select erased native storage. `Erased` records a deliberate loss of static shape; runtime
descriptors still identify the original item, implementation, cleanup, and reference origin.
Neither marker proves source conformance. `Generic` names can remain during
intermediate specialization but must be resolved or explicitly handled for materialized layouts.
Specializations contain sorted, unique names; their values can still contain generic leaves.
Nominal IDs belong to the current compilation or relocated program rather than a global namespace.

`compiler/src/codegen/type_conversion.rs` owns the recursive conversion from semantic types to
`ExecutableType`, which both bytecode verification and native layout selection consume.
The `Bytecode` and `Native` policies explicitly preserve these backend differences:

| Decision | Bytecode | Native |
| --- | --- | --- |
| Intersections | Erase to `Erased` | Retain unordered requirements in `Intersection` |
| Alias argument metadata | Erase to `Erased` | Retain alias identity and positional arguments in `AliasArguments` |
| Record erasure | Erase interfaces without copy/deinit capabilities; retain concrete identities | Erase nested interface dispatch contracts; preserve root nominal identity |
| Borrowed interfaces | Apply bytecode record erasure to the pointee | Retain an interface view of the original concrete storage |
| Remote receiver | Apply ordinary type conversion | Apply ordinary type conversion |
| Nesting at depth 64 | Return `Unknown` | Report the native specialization nesting error |
| Builtin list arguments | Use the first argument, or `Unknown` if absent | Recognize the builtin only with exactly one argument |

Borrowed interface results keep the original storage address. Their native reference views
are distinct from owned erased-value boxes: copying or reborrowing the reference must not
box its handle or interpret its pointee as a newly allocated interface value.

`Alternatives` describes control-flow possibilities and uses any-member matching for expected
types. Native `Intersection` and `AliasArguments` retain metadata behind opaque representations
and never use that matching rule. Intersections are canonicalized as sets; alias arguments retain
their order and duplicates. Both native-only forms are rejected by bytecode validation and encoding.
Alternative and intersection payloads are distinct private containers with read-only member access.
Canonical constructors create them; a checked decoder constructor rejects malformed alternatives.
Native record classification
preserves private storage and distinguishes concrete implementations from inherited defaults.
Both policies mark sequence views and modules as `Erased`, and share scalar, container, callable, nominal,
and generic conversion. Native specialization supplies executable generic substitutions;
bytecode conversion retains generic names. Already-converted substitutions are copied as leaves.

These policies document existing behavior rather than requiring identical runtime layouts.
The shared converter's tests cover agreement, intentional differences, and the depth boundary.

## Supported subset

The internal native ABI uses target-independent scalar representations: `Bool`, `Byte`, and `()`
use `i8`; `CodePoint` uses `i32`; `Int` uses `i64`; `Float` uses `f64`; and runtime-backed values
use the target pointer type. It supports:

- `()`, `Bool`, `Int`, binary64 `Float`, `CodePoint`, and `Byte` parameters and results;
- String and Symbol literals, equality, concatenation, Unicode sequence views, UTF-8 conversion,
  command-argument strings, and text results;
- the `executable` and `values` fields of `Arguments`, plus read-only `List<String>` indexing, `empty?`,
  `length`, and `head` operations;
- primitive constants, moves, unary operations, arithmetic, bit operations, shifts, and comparisons;
- direct function and statically resolved method calls, plus descriptor-dispatched structural
  contract calls with arguments, multiple reachable implementations, and generic specialization;
- user-record construction and field reads, nested records, copy-on-write field assignment, and
  record values passed through borrowed function parameters;
- descriptor-backed generic list construction, indexing, copy-on-write indexed assignment,
  push/append, containment, and the `empty?`, `length`, `head`, and `rest` sequence views;
- descriptor-backed immutable bytes, including indexing and sequence views, plus compact
  list/UTF-8 bridges; byte algorithms and mutable `ByteBuffer` are implemented in Foster over
  those primitives;
- enum-case allocation, deterministic tags, aggregate payloads, and short-circuiting enum pattern
  tests/bindings, plus String and Symbol literal patterns;
- structural record, enum-payload, list, and byte equality using initialized descriptor fields,
  rather than object addresses or allocation padding;
- closed-world monomorphization of reachable generic functions, records, and tagged variants, with
  concrete signatures, layouts, destructors, and call targets cached per substitution;
- concrete closure construction and calls, capture-prefix ABIs, and specialized environment
  destructors; a uniform `(code thunk, environment, release thunk)` callable representation lets
  higher-order Foster functions accept and return independently shaped closure environments;
  forwarded callables, nested factories, and runtime-selected closure results use this same ABI;
- owned erased boxes for dynamic contract ABI boundaries, with scalar-or-pointer
  payloads and type-specific release thunks;
- receiver-dependent pop results for `Queue`, `Deque`, and `Stack`, including owned payloads
  and concrete remainders viewed through the corresponding interface. Native dispatch
  preserves the original returned record/enum containers. Contract views use their original
  descriptors for field and pattern access and cleanup, including containers with custom
  destructors or borrowed fields;
- whole, indexed, and field references lowered as typed addresses, including typed reference
  parameters, load/store, move-out, and mutation observed through a closure capture;
- reference results retain their verified storage layouts through forwarding and specialization;
  their source annotations validate contracts and provenance without selecting a replacement layout;
- descriptor-addressed allocation, strong retain/release, ownership transfer at calls and returns,
  and generated tag-aware recursive destructors;
- assertions, guarded returns, `loop`, guarded `break`/`continue`, jumps, conditional control
  flow, and recursion;
- filesystem byte/text access and mutation, path inspection and canonicalization, the process
  working directory, wall and monotonic clocks, and operating-system entropy through the versioned
  host ABI;
- handle-based TCP listen, connect, accept, byte/text reads and writes, timeouts, and explicit
  listener/connection close operations;
- owned and borrowed local remote actors, FIFO worker dispatch, specialized generic remote
  methods, ownership-correct scalar or aggregate messages/results, futures, and suspending `await`;
- `print` and `println` over scalar and descriptor-backed values; and
- printing scalar or aggregate results from `main`, followed by ownership-correct release of a
  managed aggregate result.

Generic `Sequence<T>` values retain erased storage across function calls and stored fields. Native
contract dispatch selects `empty?`, `length`, `head`, and `rest` from the concrete descriptor,
including strings, bytes, and user-defined implementations. Stored lists use the Collection
contract instead. Contract result
types survive specialization, so iterators with different element types can coexist in one
program. A custom `rest` implementation may return another conforming representation.
Stored collection `.iterator()` calls borrow elements from the source collection. The source
must remain alive and cannot be reshaped while yielded references remain live.
`into_iterator()` consumes the collection and transfers its elements; `copy_iterator()` is
available only with the required `Copy` bounds and explicitly copies elements. Both backends
preserve these ownership contracts. String and byte iteration generates values from immutable
storage. `iter::copy_from_sequence` explicitly copies values through the generic head/rest
adapter, whose cost depends on the source's `rest` implementation.

Only functions statically reachable from `main` are compiled. An unused function may therefore use
the complete VM language without preventing native compilation.

All declared runtime-backed categories have target-specific physical layouts, including bytes,
buffers, generic lists, places, callable handles, erased boxes, remote values, and futures. Core
list, string, byte, and byte-buffer algorithms using the supported primitives compile as ordinary
Foster functions. Platform-dependent filesystem, path, clock, entropy, TCP, actor-worker, and
future primitives lower through the stable native host ABI while their higher-level behavior
remains Foster code. Native remote objects are in-process actors running on May stackful virtual
threads, as in the VM. Many actors share scheduler OS threads; FIFO mailbox receives, borrowed dispatch waits,
and `await` suspend the current coroutine while preserving its native call stack. Futures are
still consumed exactly once. Generated cancellation safe points yield periodically so
CPU-bound actors share workers. Failure, cancellation, and cleanup state is coroutine-local.
Cancellation, cleanup, scheduling budget, and failure data share one boxed coroutine-local
execution context. Generated bodies receive a borrowed context through a hidden native argument
and forward it through statically resolved calls, reusing it across polls and status checks.
Main, actor requests, callbacks, and stored function-pointer adapters acquire their current
context at entry. The coroutine flag is captured when the context is created. The context remains stable
across suspension and coroutine-local map growth. No field borrow crosses an embedding
cancellation callback or scheduling yield.
Generated polls first account for the coroutine's scheduling budget. When no actor
cancellation control is installed and the current embedding probe is absent, they
skip the full cancellation body and read pending failure status directly. A presence
bit in the owning context is updated by the control-slot setter; read-only access
cannot leave it stale. Probe presence is read on every poll, so a handle acquired
before a nested embedding or callback scope still observes immediate activation.
Active controls/probes keep their existing per-poll checks. Cleanup suppression,
first-failure preservation, and the 1024-poll scheduling budget are unchanged,
including for coroutines without actor control.
Generated poll branches reuse the cancellation helper's returned failure status, avoiding
a second failure query while preserving the same live-value cleanup path.
Post-call failure checks only observe failures already raised by the call. Cancellation
is discovered at retained block-entry polls and while waiting for futures, where live values
have cleanup coverage; a successful owned return cannot be discarded by a racing
post-call cancellation check.
The process entry function runs on the main OS thread and can await actors there.

Filesystem and TCP operations use the shared blocking host API. Calls from actors temporarily
run on a host OS thread while the actor suspends; this avoids pinning a scheduler worker, but
large numbers of concurrent blocking host operations can still create many OS threads. Host
work owns copied inputs and completes before its actor resumes, including during cancellation.
Native actor scheduling does not require compiler-generated resumable state machines.

## Architecture

The frontend, type/effect/ownership checks, ownership MIR, layout legalization, and shared SSA
contract are common to the executable backends. HIR lowering temporarily constructs virtual
registers and jumps, seals them into typed basic blocks where instructions define immutable values,
and verifies definitions, dominance, types, call signatures, block arguments, and terminators.

The compiler exposes its first sealed, typed SSA graph as a reusable compilation artifact. Native
reachability and specialization consume that graph directly; they do not de-SSA it to bytecode or
reconstruct control flow from a register program. Scalar reads from borrowed storage are explicit;
copies of captured scalar values can remain SSA aliases,
ownership-bearing object copies become explicit retain operations, consuming calls transfer their
SSA value, and COW mutation is explicit before a field or index store. The bytecode backend remains
an independent de-SSA consumer of the same graph.

After native optimization, each prepared instruction has immutable `OwnershipEffects`.
These record retains, drops, call/storage transfers, copy-on-write owner replacement,
borrowed results, and frame failure releases with resolved layouts. Managed stores
through caller references acquire and install the new item, then release the previous
item. If that release fails, the replacement stays caller-owned while the callee
cleans its other locals. A loaded local snapshot
remains borrowed. Dispatch failure cleanup also distinguishes rejection before
a callee accepts its arguments from failure after the transfer.
Replacing a local storage home explicitly releases its previous owner after installing
the computed result; the post-result failure path protects the new owner if that
release fails. Pattern ownership is a tree keyed by binding position and contract
layout alternative, with explicit
retain/release/transfer CFGs for successful and failed matches. Buffer-append temporaries
and host responses have instruction-local resource identities and ownership CFGs too.
`NativeFunction::ownership()` exposes these operations alongside specialized SSA;
`NativeProgram::emit_ir()` renders both.

Ownership verification runs before Cranelift lowering. A dependency worklist follows
owners through SSA arguments, branches and loop back edges; null storage tokens and
borrowed snapshots carry no release obligation. It rejects unavailable owners,
duplicate releases, inconsistent joins, missing transfers/retains, and live owners at
normal or failure exits. Resource CFGs are checked on every path, including failure
paths inside helpers. Failure cleanup includes a prepared return value until the frame
successfully returns. A failure release can name a storage home, reloaded on the failure
edge because a failing call can replace the caller's binding. Its release layout comes
from the current owner rather than the first type stored in that stack slot.

`NativeProgram::physical_ir()` then expands the entire program into target-level
Cranelift SSA, without compiling machine code. This physical native IR includes
nested pattern operations, helper temporary cleanup, destructors and thunks. Lowering
binds verified ownership identities to physical operands; it does not track owned
Cranelift values or extend frame cleanup while expanding helpers. Failure tests branch
to explicit cleanup blocks
that reload replaced storage homes, release live owners and return the ABI
placeholder. Each complete function is separately checked by Cranelift before it enters
`PhysicalProgram`. Native ownership verification checks reference obligations; source
loan validity remains the frontend ownership checker's responsibility.
`PhysicalProgram::emit_ir()` renders these CFGs; `functions()` provides read-only
access. The artifact owns its declarations, data and functions and can outlive the
source compilation. Machine-code emission consumes it without ownership planning
or helper expansion. `NativeProgram::emit_ir()` retains the specialized SSA view.

SSA instructions carry their source spans, and captures carry their value/type pairs. Temporary
construction buffers enter through length-checked adapters. `SharedProgram` exposes immutable
access to its functions, metadata, and derived signatures; sealing validates both the construction
program and SSA. Backend transforms consume this boundary and validate their resulting IR.
Retaining shared SSA and lowering it to VM bytecode use one sealing routine, including construction
validation and whole-graph signature checks. VM lowering commits new bodies only after every
function succeeds; errors preserve the original bodies and constant pool.
Optimization is scheduled for source-defined functions and their explicit call,
closure, remote-call, and non-scalar dispatch dependencies. Imported bodies outside
that set retain their sealed graphs and evidence, so dynamic fallback and library
exports remain available. `SharedProgram::optimized()` still optimizes all bodies;
the checked-compilation facade uses dependency scheduling. Flow worklists merge
incoming evidence immediately and queue each instruction at most once until its
next transfer; later back-edge changes can schedule it again.
SSA value allocation uses `ir::ValueBuilder`, which assigns stable IDs and stores each type with
its optional construction storage home. Finished functions expose an immutable `ValueTable`;
native specialization resumes a builder to retype existing IDs and allocate temporaries.
Definition uniqueness, parameter/edge compatibility, and CFG relationships remain verifier-checked.

`codegen::metadata::ProgramMetadata` owns constants, symbolic identities, nominal record/variant
schemas, dispatch targets, core-type identities, and entry-point conventions. Logical record field
lookup also lives there; it has no VM values or physical offsets. `vm::Program` composes this data
with bytecode functions and the drop-insertion flag. The binary field order and format are unchanged.
`SharedProgram::metadata()` and `NativeProgram::metadata()` expose only the neutral data.
Nominal layout construction and native representation/ownership helpers accept neutral metadata.
Shared sealing discards construction bodies. Neutral declarations retain callable metadata, and
SSA bodies are authoritative for literals, layout discovery, reachability, and both backends.
Native logical flow and physical representation inference both consume the sealed SSA graph.
Record schemas store paired `RecordField` entries. Construction derives their immutable lookup
layout and rejects duplicate names; linking remaps field types without changing storage order.


`compiler/src/codegen/construction.rs` lowers HIR into the shared slot IR in `codegen::storage`.
Shared lifetime analysis and validation live under `bytecode/src/codegen/storage/`; `codegen::sealing`
builds the authoritative SSA graph. These production stages do not depend on the VM backend.
`compiler/src/codegen/vm/emission.rs` assigns VM registers and emits edge copies;
`compiler/src/codegen/vm/instructions.rs` maps SSA operations to slot instructions for serialization
and execution. The VM reuses the shared slot model and verifier. Native lowering consumes SSA
directly. Differential evidence checks compare slot-flow and SSA-flow facts at sealing.

`codegen::flow` owns logical flow analysis. A sealed program retains paired logical function
schemas, immutable per-function facts, and the exact SSA graphs those facts describe. A query at
a block/instruction site distinguishes unreachable code, an unavailable definition, and a known
logical type (which may itself be `Unknown`). Representation types never reconstruct this evidence.

Shared sealing and optimization preserve original item and element shapes across contract views,
including forwarded results and reference projections. Declarations keep their checked contracts;
analysis schemas retain a more specific result only when all reachable returns agree. Differing
return layouts remain distinct flow possibilities. References keep their original SSA operands
and storage identities. Native preparation consumes this shared evidence directly, selecting
storage, field offsets, and cleanup from the original item rather than its visible contract.

Cleanup-plan classification belongs to the logical layout, before native physical
lowering. Nominal allocations use the same metadata destructor lookup as the VM;
borrowed pointers own no target cleanup, and opaque views retain the original plan.

The shared boundary also publishes verified place facts: logical storage roots, incoming
reference targets, borrowed bindings, and pattern assignment targets. Reference writes must
retain their storage root; field and index projections retain their explicit SSA operands.
Inlining and scalar replacement share the retained-storage preservation check:
existing reference bindings and places keep their identities, and possible value
shapes may narrow but cannot expand. Only scalar replacement's explicitly eliminated
values are exempt from the retained-value check; pass-specific eligibility and
new-scalar checks still apply.

Optimization rebuilds these facts before publication. Native lowering queries them for
reborrows, replacement, closure capture, and reads through caller storage. Allocation hints
only select backend homes and cannot establish those relationships.

Field and index uses also publish one verified projection plan: the original base and
index operands, storage root, access mode, logical item type, and stored-field,
computed-property, or element meaning. Loads, stores, and borrows consume that plan;
computed properties cannot become borrowed fields by changing an instruction flag.
Generic plans specialize from logical type substitutions, and erased receivers retain
explicit dynamic descriptor access. Each backend still selects offsets, element storage,
and cleanup from the original item. Sealing and optimization rebuild projection evidence.

Native erasure uses explicit `BoxValue` and `UnboxValue` operations before physical lowering.
Verification rejects conversions with the wrong erased layout and moves that silently cross
that boundary. Reading an already-erased item through its original reference remains a reference
read. `ContractView` retains the original allocation; it cannot substitute for boxing or unboxing.
Physical field storage plans use `Erased`, and missing type information is rejected instead of
silently assigning a box layout. Uniform callable environments use explicit `WrapCallable` operations.

The flow engine entry module owns the worklist. Its `state` module owns availability and state
joins; `types` owns logical type rules; `transfer` and `calls` own operation and call transfer;
`operations` defines the existing logical operation vocabulary. Together they track pattern-binding
availability and excluded variant facts. The VM adapter analyzes consuming slots and still validates serialized bytecode.
The SSA adapter analyzes immutable identities, transfers block arguments in parallel, and remaps
pattern evidence on edges. Sealing preserves prior SSA bindings for writes that can assign through
a reference, including bindings that ordinary value liveness would discard. Consuming an owner does not erase the type of its immutable SSA aliases;
ownership permission remains separately checked. Sealing tests compare reachable use-site evidence
against the VM slot adapter; the source correspondence exists only in test builds.

Native contract arguments and remote receivers/arguments query these SSA sites. Remote call targets
are keyed by SSA result identity, and logical summaries no longer combine unrelated values that
reuse a storage home. Native physical representation inference propagates layouts from SSA
definitions through block arguments to a fixed point, including loop backedges. It does not read
construction registers or storage hints. Logical flow proves source-language facts; native inference
selects physical layouts and callable ABIs. They remain distinct analyses over the same graph.
Before exposing a callable binding through a reference, including an implicit borrowed
argument to an indirect call, inference normalizes its owning place to an erased wrapper.
Every SSA alias of that place uses the same representation, so replacement and cleanup
continue to refer to the original binding rather than a temporary wrapper.
Different closure environments join at a uniform callable ABI, and erased/concrete values join
at an erased ABI. Native edge legalization inserts conversions before parallel argument assignment
and releases the old owners on the affected edge. Storage hints remain ownership locations during
legalization, rather than identities for type inference.
`compiler/native/src/native/inference.rs` owns the fixed-point solver; its `instructions` and `representations`
modules contain result-layout rules and layout/ABI helpers. Empty storage tokens receive layouts
from their receiving blocks or callee ABIs, without constraining live producers backwards.

Logical flow snapshots share both their type chunks and pages of the chunk index.
Updating one value copies its affected leaf and index page, preserving independent
branch states without copying a large flat index at every instruction.
The cleanup verifier joins incoming arguments at each caller/target/result site.
Unknown recursive field paths fold only when the same projection site repeats in
their ancestry; separate roots and finite paths remain distinct. References retain
their destructor-owning ancestors through these projections. These analysis changes
do not alter the runtime release plan or native aliasing rules.

The portable, versioned bytecode remains the VM's execution and distribution format. The native
IR is a shared internal backend boundary rather than a replacement for bytecode, leaving room for
the VM and other native code generators without exposing Cranelift types to the frontend. Its
Foster scalar types map to Cranelift types during physical native IR lowering. All reachable
functions are declared before graph construction, allowing direct recursion and mutual recursion.
Every physical graph is completed and verified before machine-code emission begins.

`SharedProgram::optimized()` is the common semantic pipeline: bounded scalar leaf inlining,
constant propagation, branch pruning, unreachable-block removal, and dead scalar elimination.
Shared scalar CSE then reuses dominating expressions with identical SSA operands. Its initial
whitelist covers scalar constants, integer/byte/code-point comparisons, Boolean equality and
negation, and byte bitwise operations. Checked arithmetic, shifts, floating point, memory reads,
calls, and ownership-sensitive values are excluded. Reused results lose unobservable storage
hints so later writes cannot overwrite them during VM lowering. Cleanup runs again only after
CSE changes a graph; profiling records the pass as `shared.cse`.
Transforms invalidate graph-specific evidence, verify the resulting SSA, and rebuild logical flow
for affected functions. Shared rewrites also retain original value and block identities through
compaction. Before publication, preservation checks compare storage operations, reference operands,
branch transfers, storage roots, previous write bindings, and retained item shapes with the original
facts. Branch pruning may narrow possible results; it cannot substitute a contract for a known item
or remove cleanup from a retained path. Callers can gain more precise item types through verified
result-schema refinements, including fields and forwarded references; these refinements do not
apply to independently constructed items. Source contracts, descriptors, and cleanup implementations
remain frozen. Scalar-only inlining keeps its existing eligibility rules; new storage transformations
must supply preservation evidence. Native specialization, representation inference, and cleanup planning run
only after this boundary; no semantic transform runs over already planned cleanup sites.

`native::prepare` produces an immutable baseline `NativeProgram`. Rendering remains stable.
Requesting another optimization mode prepares and caches a separate variant from the retained
canonical SSA, including new specialization and cleanup evidence. Repeated object emission reuses
that variant. `native::prepare_with_options` and the convenience compilation/build functions
prepare the requested mode directly.

Baseline preparation shares the canonical SSA graph instead of cloning the complete shared
program. Optimized preparation copies the graph on mutation and shares immutable flow facts for
unchanged functions; changed functions receive fresh analysis evidence. Native preparation copies
the layout registry because specialization adds layouts. The retained canonical graph still allows
the other optimization mode to be prepared without reconstructing bytecode or repeating the frontend.
Optimized direct calls can use a private result-destination ABI for freshly constructed
owned records. The caller provides a distinct stack slot when the complete result contains
only primitive scalar fields, has no custom destructor, and all aliases remain in one block
with only value field reads, moves, and drops. Construction must directly supply the sole
return and be followed only by trivial scalar drops. Storage is bounded to 4 KiB per result
and 16 KiB per caller. This placement removes allocation and reference-count operations;
it does not reconstruct an incoming item or change a borrow's origin. Borrowed, escaping,
indirect, deferred, managed-field, and destructor-bearing results retain the ordinary ABI.
Cancellation before construction leaves no owned result to clean up; cancellation after
the call discards only trivial stack storage. Existing polls and context passing remain.

Optimized local nested records can also share one contiguous stack region. A complete,
nonescaping parent and its scalar-only child records are constructed directly at stable
addresses in that region, preserving evaluation order and field snapshots. Normal field
pointer slots remain; this does not change the global object ABI. All aliases and read-only
field projections must stay in one block, with no mutation, consuming extraction, escaping
borrow, call argument, or CFG transfer. Nontrivial cleanup, managed child contents, generic
records, and deeper nesting retain boxed storage. Placement is bounded to 4 KiB per region
and 16 KiB per function, separately from caller-provided result storage. Only the proven
trivial owners' physical retain/release actions are omitted; other cleanup and polls remain.

Optimized fixed-size local records can also use a bounded invocation-scope arena. One
stack-backed region packs eligible constructors at distinct, aligned offsets, bounded to
4 KiB per record and 16 KiB per invocation, separately from the placement budgets above.
Eligibility uses the sealed shared storage places, excludes incoming borrowed groups,
and follows owned moves separately from dependent field borrows. Every use, including
failure-only cleanup, must stay within one native block; returns, captures, call arguments,
whole-root borrows, mutation, CFG transfers, and ambiguous reused homes retain heap storage. Scalar reads
through local field borrows are permitted. Complete construction requires exact field
representations so no fallible ABI adaptation can leave partial arena contents.

Arena placement preserves reference counts, release order, failure/cancellation cleanup,
and destruction of owned fields. Its release functions omit only the root's backing
deallocation; independently allocated children retain their ordinary heap cleanup.
Records with custom root destructors or deferred fields retain heap storage. Arenas do
not embed owned children, merge language storage groups, or relocate escaping values.
Bytes remain reserved until the invocation exits; a constructor site can reuse its offset
on a subsequent loop iteration only because its storage group cannot cross a block edge.
The first version adds no runtime arena allocator, object pool, or VM representation change.

Optimized calls can also borrow a bounded caller-owned region when the complete
returned object graph stays in one caller block. Verified storage places establish
the local result group; moves, projected references, extraction calls, failure-only
owners, and physical home reuse are checked before selecting a site. Returned
graphs, cross-block owners, publishing stores, foreign services, and remote sends
retain heap storage. A fixed-point call summary rejects callees that can publish
managed values through incoming storage, including possible callable targets.

Private regional bodies forward the invocation-borrowed region through static
calls and bounded guarded callable dispatch. Fixed-size records and variants of
at most 4 KiB can use its 16 KiB backing storage; dynamic buffer data and custom
root destructors keep heap allocation. At most two region sites are selected per
function. Exhaustion falls back to the ordinary zeroed heap allocator. Existing
caller-result slots retain their independent placement and cleanup policy.

Objects retain their descriptors, reference counts, identity, and field cleanup.
An internal header bit marks region backing; ordinary recursive destruction still
runs at the original ownership boundary and skips only the marked object's final
deallocation. Independent heap children are released normally. The region itself
has no ownership or destructor obligation and is reused only after the proven-local
result graph is dead. Public native entries and erased callable ABIs are unchanged;
this optimization does not change language storage groups or the VM representation.

Cranelift performs machine-specific optimization after native representation and ABI lowering.
Optimized native lowering also proves physical uniqueness for fresh records
and successful owned copy-on-write results. Proven ownership transfers preserve that
fact; scalar field reads and writes do not publish the record. Subsequent copy-on-write
sites can forward the original pointer without loading its reference count or emitting
a detach path. Bounded forward must-analysis transports these facts through owned
block arguments and intersects them at reachable joins. The explicit entry edge
starts unknown, so a loop cannot establish its own incoming uniqueness. Retained
aliases, captures, borrows, managed field accesses and unclassified uses discard
the fact; address-taken or mutable-parameter homes remain excluded.
Direct-call summaries describe fresh results and results that preserve a unique
owned parameter. Conditional proofs require the caller's actual ownership-transfer
plan. Unknown and indirect calls never supply a result proof. Summary inference
starts unknown, including recursive components; ordinary entry polls, cleanup,
failure checks and public ABIs remain unchanged. Borrowed mutators are not given
an implicit exclusive ABI. Functions beyond 128 blocks or 2048 instructions use
block-local proofs; incomplete fixed points authorize no new optimization.

Verified owned identity functions can inline their transfer and entry poll at up to
four direct call sites per body. Verification requires a single consumed record
parameter, one block, and no observable work beyond its original cancellation
poll and ownership transfer. Cancellation releases the transferred argument before
caller-owned values. Polling, failure propagation, cleanup and public ABIs retain
their original behavior. Scalar record loads immediately following a matching
store can reuse the stored SSA value when both physical types match exactly and
neither instruction has ownership actions. This rule excludes managed fields,
contract views and addressable scalar homes, and never crosses another instruction
or a control-flow edge.

Direct calls can also select a private body for a caller-proven unique owned
record argument. A successful proof requires an actual ownership transfer and
exactly one occurrence of that argument in the call. Selection considers the
first four parameter positions, requires a consumed parameter, and only emits a
variant when its entry proof removes additional copy-on-write checks. Aliases,
captures, publication and addressable homes retain the ordinary proof barriers.
Unknown and indirect calls continue to use checked entry points.

Specialization is limited to one parameter per callee, 16 callees per native
module, and bodies with at most 16 blocks and 256 native-IR instructions. A
selected callee retains its checked bodies and gets a private context body plus
a matching regional body when regional allocation already applies. Variants are
appended after existing bodies and use the existing lowering and loop-optimization
pipeline. Entry polls, context passing, failure propagation, destruction and
public ABIs are unchanged. Ordinary uniqueness plans are shared between variant
selection and lowering; recursive call sites need their own proven transfer.
This is a physical ownership proof, not an inference from distinct source groups.

Copy/drop counter-pair elimination can cross at most 31 intervening reviewed scalar
instructions. Constants, scalar identity moves, Boolean negation and scalar comparisons
are eligible; memory accesses, checked arithmetic, calls, polls and drops are barriers.
The source must have only the copy and drop as explicit uses and neither binding may
be address-taken. The existing ownership and failure plans remain authoritative; the
elided drop still observes failure at its original boundary. Final releases, user
destructors and cancellation points are not removed or moved.

Native primitive reference reads and writes lower to ordinary typed memory
operations against their original slots. They remain mutable accesses across
aliasing stores and calls; retains, replacement and cleanup stay explicit.
Collection header and binding loads carry separate shape facts. Verified primitive
element writes preserve those facts, including writes through an alias; element
values still reload. Pointer-element replacement, overlapping header writes,
reshape operations, unknown calls, and callbacks invalidate the affected proofs.
The analysis substitutes actual argument storage into bounded physical write
summaries; distinct parameter names alone never establish disjointness.

At proven-unique consuming call sites, bounded private owned bodies can be
inlined while retaining their original record identity. The proof permits one
owned concrete record, scalar other parameters, scalar field reads and writes,
scalar computation and eligible scalar leaf calls. Every return transfers the
same owner; each failure site has that owner's exact cleanup, followed by the
caller's remaining cleanup in its original order. Caller homes are still read
on the failure edge. Checked arithmetic, original polls, call-completion checks,
and elided-drop failure observations remain. Existing uniqueness proofs select
the skipped copy-on-write sites; inlining does not establish uniqueness itself.

Expansion is limited to acyclic bodies with at most 8 blocks and 32 instructions
and terminators in total, and 16 sites per caller. Captures, address-taken or
mutable parameter homes, callbacks, managed-field changes, publication, extra
owners and uncertain provenance keep the existing calls. Loops and larger
bodies keep their private unique variants. Ordinary context and callable entry
bodies retain their checked ownership ABI.

Fresh local owned records can keep scalar fields in physical SSA across loops
and eligible inlined owned updates. This requires two independent proofs:
reference-count uniqueness at the field access, and a nonescaping record lineage.
The lineage follows same-layout moves, copy-on-write operations, CFG arguments,
and validated identity-returning owned callees. Incoming owners, address-taken
homes, field borrows, captures, publication, managed-field access, layout changes,
and unknown owned calls reject the affected lineage, even if a later copy-on-write
operation reestablishes reference-count uniqueness.
Returning the owner ends the private region; it does not publish an alias during
the optimized accesses.

Only scalar field loads are replaced. Constructor and update stores remain
write-through, including initialization flags, so failures and destructors see
the value at its original publication point. Unrelated calls and scheduling
cannot reach these private records; passing any private record to a call keeps
the normal cache barrier, including outlined updaters and destruction. Ordinary
aliasing writes retain their existing barriers. No new reads or runtime checks
are introduced, and every original poll and failure path remains.

The lineage proof is bounded to 128 blocks, 2048 instructions and 256 record SSA
values. Per-site uniqueness snapshots contain at most 16 owners. The existing
physical cache's 128-merge budget and bounded fixed point limit register growth;
unsupported cases keep their memory reads and ordinary ownership behavior.

Physical SSA also recognizes an exact signed quotient reconstruction: after
`q = x / d` succeeds, `q * d` and `x - q * d` cannot overflow. The native backend
keeps the division and its zero/overflow failure edges, but replaces those two
checked operations with ordinary arithmetic. Operands must match by SSA identity;
different dividends, divisors, unsigned divisions, and unrelated arithmetic keep
their checks. No calls, polls, stores, or cleanup actions move across this rewrite.

Small direct leaf mutators returning unit can use a private native variant that
reports whether entry polling took its slow path. When no other operation can
destroy storage, reenter, or schedule, a clear token preserves a previously
successful check for the same collection. The later index may be the same SSA
value, a contained constant, or a value whose unsigned upper bound is proved by
dominating guards. Signed order requires a separately proved nonnegative lower
index. Only single-predecessor guard edges contribute facts; Boolean wrappers and
verified SSA forwarding are normalized, while reloaded mutable indices stay distinct.
The implicit caller edge into function entry never establishes a loop-backedge guard.
Range reasoning is bounded to 128 blocks, 4096 instructions, 64 relation edges,
and 16 candidate prior checks per site; incomplete proofs retain the check.

The old length must already remain live if its value is reused. When the later
length load serves only the bounds comparison and its private cold error block,
the clear path can bypass both without carrying a length or adding a length phi.
The cold error block must have a unique predecessor. A slow token executes the
original header load and
bounds check at their original site. Cancellation and failure checks remain in
place, and source unit results remain `()`. Public and callable ABIs are unchanged.
Selection is bounded to four call sites per caller and four small variants per
module. Calls with callbacks or reshape effects keep the ordinary path.

Borrowed primitive scalars keep their caller's storage when the function may
mutate or reshape any incoming group, including a callback's captures. A read-only
parameter can alias that group, so its later reads must observe those writes.
This also applies to primitive receivers and generic inputs that may specialize
to scalars, including symbols. Binding replacement through another incoming
group also preserves the caller's storage for managed values such as strings
and records. Immutable iterator factories explicitly copy the borrowed value
when creating their independent snapshot.
Functions with only read effects can still receive scalar snapshots.
Erased callable parameters use a consistent borrowing ABI, forwarding storage
addresses across read-only and effectful views. Pure concrete implementations
can load a snapshot in their entry adapter. Guarded callable specialization
performs the same loads and ownership transfers before invoking or inlining
these implementations, retaining the indirect fallback and failure boundary.
Owned scalar parameters use private snapshot addresses in this ABI too. This keeps
value and borrowed scalar callback views compatible through nested callable results
and aggregate fields without substituting a snapshot for an explicit reference.
When a scalar contract already permits a value snapshot, its ABI address uses
private temporary storage. This keeps the source binding and its loop-carried SSA
versions eligible for register allocation instead of making them memory-backed. Reference-typed
contracts still forward original storage; this does not infer nonaliasing from
physical stack slots or remove cleanup, failure boundaries, or cancellation polls.
Explicit native metadata carries these snapshot values into guarded calls.
By-value targets consume the SSA value directly. Fallback and reference-taking
targets use a small helper that initializes the temporary address and invokes the
original indirect ABI. Keeping address-taking in that helper prevents machine
loop optimizations from hoisting it into the caller and causing extra spills.
The helper owns only scalar temporaries; call completion and managed cleanup
stay in the caller. No memory access is marked invariant.
Bounded predicate-loop versioning dispatches once at function entry on both
callable code and environment descriptor. It currently accepts anonymous borrowed
CodePoint-to-Bool predicates whose concrete bodies satisfy scalar inlining.
SSA forwarding must prove that every use in the selected loop refers to the same
incoming callable. Address-taken or replaceable bindings and mixed CFG origins
exclude the optimization. At most two target versions are emitted; other targets
retain the generic body. Versions retain the original ownership plan, parameter
transfers, allocation region, UTF-8 fallback and logical cancellation polls.

Physical check cleanup proves integer bounds from constants and narrow integer
extensions, propagating their union through CFG inputs. It starts at unknown
bounds, so an unresolved induction back edge cannot create an assumed range.
Only comparisons with a proven result are folded. Successful failure checks
also establish an execution-local clear-state fact. Duplicate status loads can
be removed only while that fact holds on every incoming path; unknown calls and
stores invalidate it. Poll-flag loads and scheduling opportunities remain in
place, and no alias-sensitive memory read is declared immutable.
Explicit reference-load caching keeps available values in SSA and forwards
write-through scalar stores. Unknown calls and potentially aliasing writes invalidate
mutable-slot facts; uncertain CFG merges reload storage. Unconditional cross-call
header caching is limited to the private immutable Bytes ABI. Mutable list/builder
headers require the separately verified shape proofs described above. Immutable
facts never apply to polling state, record fields, or caller reference slots,
and no extra read is speculated.

Optimized physical preparation prunes proven unreachable control flow before
transitive effect and storage-write analysis. Range and local failure cleanup
can produce integer constants; bounded constant equality/inequality evaluation
folds their conditional branches while preserving the selected edge's complete
argument list. Fresh CFG and dominator analysis removes blocks unreachable from
entry, including dead cycles, and clears unused jump/exception tables. Memory
loads, source read annotations, branch frequency and unresolved phi values never
prove a condition. Surviving calls, stores, cleanup and poll instructions stay
at their original sites. Instruction, failure-context, poll-join and reference-cache
facts are filtered to surviving definitions before interprocedural analysis.
Unknown branches and their cleanup remain conservative. Summaries are still
computed before the rewrites they authorize; pruning does not use those summaries
to justify its own removal. Unoptimized compilation retains the original CFG.

Native lowering retains instruction-specific memory effects for private reference-count
updates, versioned failure/context observations, and verified value/home writes.
Counter updates and observations preserve available reference values; counter atomics
retain their original ordering. A possible final release still calls its destructor
at the original site, and that call initially invalidates the cache. Value writes preserve a
cached slot only when a common SSA base and nonoverlapping byte ranges prove it safe;
different incoming pointers are never assumed disjoint. These three effects cannot
change execution-local failure state. Unclassified writes, calls, synchronization,
scheduling, host calls and reentry keep conservative barriers. Effect facts do not
remove or cache cancellation polls, move writes, or change cleanup destinations.

Completed physical functions also carry transitive may-effect summaries for mutation,
destruction, reentry, failure and scheduling. Analysis includes generated release helpers,
implicit cleanup and concrete direct callees. A monotone worklist propagates the union
of effects through recursive call-graph components; unresolved indirect calls and unknown
imports carry all effects. Only reviewed versioned runtime primitives have narrower import
summaries. The same closed runtime contract supplies execution observations, transitive
summaries and value-storage write footprints. Execution-state writes and value-storage writes
remain distinct, and unrecognized names stay unknown in all three consumers.
A summary describes possibilities, not whether a runtime release is the last owner.
Local stores can conservatively count as mutation; source `read` contracts and different
group names never imply purity or disjointness.

Exact direct-call summaries feed reference caching and failure-check cleanup after all
function bodies are available. Failure, reentry or scheduling prevents reusing a clear
failure fact. Destruction alone does not: reviewed memory deallocation cannot change
execution failure state. A summary with destruction but no mutation, reentry, failure
or scheduling identifies memory-only reclamation. Across such a call, a verified primitive
borrow can retain its scalar value because its storage remains valid for the invocation.
Arbitrary references still reload: absence of user cleanup does not prove their storage
survives deallocation. Custom cleanup, runtime handles and opaque releases contribute
their actual transitive effects or remain unknown. No destructor or free is delayed.

Callable environment release dispatch has provenance separate from invocation effects.
Lowering records the release thunk installed in each callable's immutable release slot;
only surviving constructor stores contribute targets. In a closed module, a callable
layout's cleanup uses the union of these targets in the same recursive effect fixed point.
Owned captures therefore contribute their original nested cleanup, including user destructors,
while a mutating or failing callable body does not itself make capture cleanup effectful.
Imports that can introduce or replace callable-containing storage make this proof unavailable,
including nested buffers, records, variants, and erased payloads. The reviewed allocation and
deallocation primitives only supply or consume storage. Missing constructor evidence stays
unknown. The native entry ABI accepts process arguments rather than external callable objects;
ordinary callable invocation uses the code installed by those same constructors. Invocation
and opaque release dispatch retain their conservative effects. Release calls, ownership,
destruction order, failure cleanup, and lifetime barriers remain at their original sites.

A second pre-rewrite analysis records fixed byte ranges written relative to incoming
parameter addresses. Direct calls substitute actual arguments through the call graph,
including recursive components. Fixed pointer offsets and unanimous forwarded addresses
retain provenance; pointer-loaded targets, mixed origins, unknown calls and synchronization
remain unknown. Frame writes are treated as local only when their substituted ranges fit
inside the actual stack slot, both in summaries and at individual calls. Each summary is bounded
to 64 ranges and each origin query to 128 visits; overflow or budget exhaustion falls back
to conservative barriers. A mutating call without destruction, reentry or scheduling can
preserve a cached slot only when every substituted write is proven disjoint. Different
arguments and differently named groups may alias, so they never establish disjointness.
Scheduling remains live and includes possible embedding callbacks. Calls, polls, counter
atomics, writes and cleanup retain their original observable behavior.
The artifact exposes the conservative pre-rewrite summary through `PhysicalFunction.summary()`;
analysis never uses an optimization's own removals to justify that optimization.

Reference-cache SSA construction runs during lowering. After transitive effects are
available, refinement reuses the existing cache seeds to remove redundant reads,
without adding another set of cache phis or resumed-edge repair loads. Stronger
cleanup proofs can otherwise keep additional cold-path values live across a hot
loop and spill its scan state. This separates effect precision from the cost of
expanding register live ranges. Precise callable cleanup summaries and failure-check
elimination remain enabled; aliasing stores, reentry, scheduling, lifetime barriers,
published state and the original cleanup sites retain their existing rules.

Shared-context polls separate their clear fast path, successful resumed path and
failure cleanup before joining normal execution. Bounded SSA cache promotion carries
available scalar reference/home values through loop back edges and these joins. If
reentry invalidates a value, a mandatory nontrapping read in the join's straight-line
read/pure-operation prefix can instead reload on the successful resumed edge. Failure
edges never gain reads, and writes/calls/check branches end that prefix. Every original
store remains at its original position, publishing state before callbacks or scheduling;
the callback's writes are reloaded afterward. Live poll-word reads and cleanup order
remain unchanged. Unsupported joins and uncertain aliases keep normal reloads.

Function-local, word-sized explicit stack homes retain their layout and stores while
their available values can flow through SSA parameters. Stack addresses can be computed
at entry without reading storage. Distinct explicit stack slots, and callee-local slots
versus incoming parameter storage, are disjoint; arbitrary derived pointers still may
alias. A whole-function use audit marks a stack slot private only when every address,
including nonzero-offset addresses, is used solely as a load/store address. Such a home
cannot be mutated by callbacks and can retain its SSA value across ordinary calls. At
a scheduling poll, a successful-edge reload instead shortens the value lifetime across
the runtime call. Any address
passed, stored as data, forwarded or used in address arithmetic keeps conservative barriers.

Verified fixed-size primitive borrowed parameters retain valid storage for the invocation.
Their matching scalar slot reads, and initialized word-sized homes in the current frame,
may be repaired after any successful resumed poll,
including consecutive polls before the next source read. This proof comes from logical
parameter ownership and the borrowed reference layout, not from an arbitrary pointer's
representation. Other references retain the mandatory-read-prefix restriction. No read is
added to a failed poll's cleanup edge. Promotion is bounded to 128 slot merges per function
and 32 construction rounds.

Checked full-span Bytes slices retain the immutable backing object instead of
allocating and copying its data. Bounds are checked first; partial slices keep
their copying path. Public Bytes/String result bindings remain independent and
keep the backing alive after the source is replaced or dropped.

An adjacent same-type owned copy followed by the last drop of its source can
transfer the existing reference-count token. Elision requires exactly those two
source uses, unaddressed storage and no replacement/overwrite effects. Nothing
can call, write, poll or destroy an object between the sites; all later ownership
and cleanup actions retain their original timing. Other pairs keep normal counts.
Optimized native calls can also omit a borrowed concrete record snapshot's retain
and the matching releases inside a private read-only callee body. The caller must
keep an independent owner alive throughout the call, including failure unwinding.
The callee proof follows aliases through every incoming CFG edge and accepts
scalar field reads, branches, scalar computation and verified scalar-only direct
calls. Its views cannot escape, mutate storage, or enter callbacks. All original
polls and failure checks remain; private-body cleanup omits only those views, so
the caller's final release and destructor order stay in place. Ordinary bodies
keep their ownership ABI. Address-taken or mutable homes, placement-managed
objects, interface views, managed results, indirect calls and unknown effects
remain checked. Selection is bounded to 16 private bodies, with at most 16 blocks
and 256 instructions per read-only body. At admitted call sites, acyclic bodies
with at most 8 blocks and 32 instructions and terminators in total can be inlined
into the caller (at most 16 sites per caller). The same surviving-owner proof protects
the view; every original poll and call-completion or elided-release failure
boundary remains. Loops and larger bodies keep the private call. This proof does
not grant uniqueness to the borrowed argument or change the existing copy-on-write analysis.

Borrowed captured callables retain
their transitive environment effects when selecting scalar storage.
Optimized preparation removes unused infallible reference reads with one backward
liveness walk before ownership planning. SSA edge arguments are dependencies of
their destination block parameters rather than unconditional uses. This removes
dead transport cycles as well as their initial reads. Managed transport is removable
only when every origin is a borrowed ABI read and at least one such origin anchors
the cycle; owned and unknown inputs remain live. ABI parameters, captures, failure
owners, actual instruction operands and addressable homes remain roots. Removed
definitions retain stable SSA identities without storage hints. Managed record
representations and all stores, calls and cleanup actions remain unchanged.

Optimized native `core.list.List.copy_slice` specializations for built-in Int,
Float, Bool, Byte, CodePoint, and unit elements allocate the entire destination
backing store once. `copy_list` uses that same range-copy path. Logical element
types and pointer-free physical storage must both qualify; managed elements,
records, erased values, and user Copy implementations keep the library's ordered
element-copy algorithm. Bounds checks retain the library's assertion message.
Copies run in at most 64 KiB chunks with cancellation checks between chunks;
failure releases both the incoming native snapshot and any allocated destination.
The existing separate list header and data-allocation ABI is unchanged. Native
pointer-free buffer cloning, tails, and growth also use bulk byte copies; managed
buffer cloning retains its element ownership actions. VM copying remains the
reference library implementation, with no source or bytecode-format change.

Native preparation infers SSA representations and contract views first, then finalizes field
storage and physical layouts. ABI lowering and verification use that frozen registry;
native verification rejects contract-view conversions missing from the storage plan. Storage
entries identify record slots by index and variant payloads by alternative identity
and payload index. Erasure affects only that alternative. Missing layouts, fields,
alternatives and payload positions, or selectors for the wrong layout kind, are
planning errors. Display names such as `payload0` do not identify storage.
Reachable dispatch implementations are indexed by slot, receiver layout, and arity.
View discovery visits portable SSA once and propagates new relationships through a
dependency worklist; calls in each round observe the same completed relation.
Each prepared function retains its specialized logical signature and parameter ownership modes,
compact verified logical alternatives by original SSA value, and a per-value memory-management
classification. This preserves distinctions such as String versus Symbol after both become pointers.
Whole-place and field reborrows preserve the declared Symbol pointee identity across that
shared text ABI, including fields reached through an implicit parameter contract and generic
substitution. Aggregate reborrows continue to follow their actual storage layouts.
ABI-only temporaries have no source logical identity. Value summaries aggregate that identity
across paths; specialization queries the separate use-site facts. Mutable parameter homes and storage types are
also calculated during preparation rather than reconstructed during emission.

The backend separates program preparation (`native/program.rs`), object assembly
(`native/emission.rs`), allocation and retain/release/destructor policy (`native/ownership.rs`),
runtime-shim generation and linking (`native/runtime.rs`), and shared runtime caching
(`native/runtime_cache.rs`). Ownership-bearing SSA instructions
remain explicit; the management classification describes representation policy, not ownership of
every SSA alias. Raw host pointers are explicitly classified as unmanaged by the aggregate
retain/release protocol. Helper definitions are emitted in stable key order, so hash-map iteration
does not change repeated object emission.

The native entry module contains the public API and shared compilation contexts. Preparation
uses `specialization.rs` for reachability and shared flow-fact queries, `representation.rs` and
`inference.rs` for type conversion, `validation.rs` for native restrictions, and `legalize.rs`
for converting shared IR to native IR. Legalization is split into `legalize/function.rs` for
function preparation and cleanup, `legalize/instructions.rs` for instruction lowering, and
`legalize/conversions.rs` for return, argument, capture, callable, and erased-value conversions.
Machine emission uses `lowering.rs` for blocks and
patterns, `portable.rs` for portable instructions, `operations.rs` for arithmetic and control
flow, and `machine.rs` for signatures and scalar storage. Host calls, remote calls, buffers,
record fields, runtime handles, and callable thunks each have a separate module. These modules
share the immutable preparation/backend contexts; helper visibility stays within the backend.

The shared boundary also has a VM de-SSA emitter. It assigns registers to immutable definitions,
splits conditional edges when their block arguments differ, and resolves parallel-copy cycles with
one temporary register. Its output is ordinary versioned bytecode and passes through the existing
ownership-aware bytecode verifier and VM.

The complete VM instruction surface is represented at this boundary: aggregates, mutation,
references, move-out, closures and capture modes, pattern bindings, dynamic calls, remote calls,
suspension, and destruction. HIR construction uses temporary virtual registers only until the
function is sealed into SSA; that unsealed form is never optimized, serialized, or executed.

Before backend-specific emission, logical layout legalization reduces values to scalars or pointers
and builds deterministic descriptions for record field slots and declared types, enum alternative
tags and payloads, closure environments and capture ownership, reference place handles, and
runtime-backed structural values. Portable bytecode retains generic identities, nominal
parameters and arguments, and sorted substitutions at statically resolved calls and closure
construction. Native
reachability is keyed by function plus substitutions. Logical SSA facts are calculated once per
verified graph revision and reused by all specializations and layout/lowering passes. Built-in representation selection uses canonical record IDs.
Native preparation materializes concrete signatures and
record/enum/closure and runtime-backed generic layouts before target-specific physical layout
calculation. Generic lists, callable signatures, remote/future handles, and places are cached by
their concrete verifier type. Explicit opaque slots remain only for values whose representation is
genuinely dynamic.

Before layouts are frozen, preparation also materializes borrowed pointers to whole
original items, including fieldless records and erased values, as well as projections.
Contract-view planning includes call arguments alongside returns and control-flow
edges. Direct calls use their resolved specialization; function-value calls use
their callable ABI. A view retains the original allocation and descriptor, so field
access, method dispatch, and cleanup follow the actual item rather than rebuilding
the contract's shape. The [contract argument fixture](../tests/fixtures/programs/native_contract_arguments.fos)
checks borrowed, consuming, generic, method, and closure calls with wider layouts.

`codegen::types::Specialization` enforces sorted, unique substitution names at construction.
Compiler entry lists are canonicalized, serialized lists are checked without repair, and renaming
restores order while rejecting collisions atomically. Executable callable types and native logical
signatures use `types::Parameter<ExecutableType>` so ownership stays attached during specialization.

Function signatures preserve named generics for bytecode verification. Direct and method calls
substitute their concrete arguments before checking operands and results; remote calls infer
substitutions from verified receiver and argument types. Native remote-call selection retains
those logical types instead of reconstructing them from scalar/pointer representations, where
String and Symbol share an ABI.

`tests/runtime/backend_parity.rs` runs shared value, failure, ownership, and remote-call cases through the
VM and native executable with optimization both enabled and disabled. CI runs this suite in debug
and release Rust profiles on Windows and Linux. The broader Foster library
suite still runs on the VM; checking that a module declares tests is not native execution coverage.

After target selection, the physical layout calculator derives checked sizes, alignments, byte
offsets, and ownership-aware drop plans. Heap objects have a common descriptor-pointer, strong
reference-count, and flags header. Exact target layouts exist for records, tagged variants,
closures, place handles with structural-generation snapshots, bytes, mutable buffers, lists,
remote/future handles, callable handles, and erased boxes. Callable handles carry uniform call and
release thunks around a concrete closure environment. Erased boxes carry one scalar-or-pointer
payload plus its release thunk. Recursive aggregate members remain pointer-sized, so layout
calculation terminates without flattening recursive types.

A place handle stores its root storage pointer plus a pointer/count projection path. Each path
entry has a fixed target-aware layout containing a field-slot or collection-index operand and the
root/prefix generation snapshots needed for indexed-reference invalidation. This supports nested
field/index projections without limiting a handle to one generation snapshot.

Native object files contain a versioned, read-only `foster_layout_<id>` descriptor for every
materialized physical layout. Generic schemas retain stable internal IDs but receive no descriptor
or destructor until instantiated. Descriptor version 2 includes common-header offsets,
kind-specific offsets, record/variant/field names, scalar semantic tags, pointee identities,
mutability, capture ownership, and destruction metadata. Record, variant, buffer, generic
formatting, and interface dispatch address these symbols directly. Lowering initializes
the common header, emits typed field/tag loads and stores, and follows the descriptor-derived drop
plan. Copy-on-write is explicit in shared IR: unique record and buffer storage is reused, while
shared storage detaches before mutation. Native buffers reuse capacity and grow geometrically with
checked size arithmetic. Projected mutable fields use typed borrowed addresses; detaching their
contents updates the owning field rather than treating its address as an object.

The object exports a C-ABI `foster_native_entry` symbol and, when needed, a result-release thunk. A
generated, temporary Rust entry shim collects Unicode command arguments, imports them into managed
Foster `Arguments`, `List<String>`, and `String` storage, supplies typed platform imports,
calls that symbol, supplies raw zeroed
allocation/deallocation, formats its result, and supplies the platform startup, operating-system,
actor-worker, and future services to the system linker. Filesystem paths resolve relative to the
captured startup directory; TCP listeners and streams live behind typed integer handles owned by
the shim. Remote method callbacks enter specialized generated Cranelift thunks directly; the shim
only schedules their messages and completion values. Object semantics—layout, field access,
reference counts, copy-on-write, callable and erased-value ownership, and recursive destruction—
are generated Cranelift code. Structural equality uses a shared runtime helper that reads the same
descriptors and recursively compares initialized values, including IEEE floating-point equality.
The authoritative intrinsic registry also declares each builtin's native policy:
Foster replacement, inline scalar/representation primitive, typed runtime import, or unavailable.
Strings use the ordinary String record descriptor and owned Bytes storage. Generated boundary
adapters allocate and access this storage; Rust host responses copy text into it before releasing
their temporary buffers. Static literals are borrowed UTF-8 source data, not Rust String objects.
Direct String constructors use the same canonical native type as literals and declared results.
Call-region constructor checks resolve that type to its managed layout, retaining the ordinary
cleanup and nonpublication requirements. `String.copy()` constructs an independent wrapper in
Foster, exposing its allocation to existing result-storage and region analysis while sharing
immutable byte storage. These wrappers retain their normal headers and cleanup actions.
Argument field access and indexing use ordinary record/list instructions. `.bytes()` retains the
underlying immutable Bytes, and `String.from_utf8(move bytes)` validates and constructs a String
in Foster without a decoding intrinsic or native storage copy. Native text property helpers remain
registry-owned; Unicode classification and numeric text conversion still use runtime primitives.
Branch-edge cleanup releases owned values omitted from successor SSA arguments. Generated
retain/release operations use atomic reference counts, including text shared with remote workers.
Move-out and consumed-call homes carry empty values into later blocks, so cleanup cannot reclaim
their former owners twice. Writable move-out projections detach shared parents before selecting
child addresses; retaining a partially moved aggregate preserves its null slots.
Preparation also retains the live ownership set at each native instruction. Modeled failure paths
release that set before returning to the caller: transferred arguments belong to the callee, borrowed
addresses do not own their pointees, and ABI argument copies remain owned until transferred.
Cleanup uses the same generated release functions and recursive layout destructors as normal exits.
Unused managed ABI parameters are released at entry, even when SSA removes their storage homes.
Host response buffers and private collection copies created inside an instruction are released
before its frame cleanup.
Temporary object and shim files are removed after linking; the resulting executable does not
contain or invoke the Foster VM.

The platform boundary is a stable, explicitly versioned C ABI. Imported symbols use the
`foster_rt_v5_*` namespace, so an incompatible runtime fails at link time. Version 5
changes C bridge and callback packets from managed strings to managed `Bytes`. Checked integer
arithmetic, invalid shifts and conversions, division errors, and bounds failures call that ABI and
produce friendly diagnostics rather than machine traps.

`native/abi.rs` is the authoritative registry of runtime wire signatures and ownership contracts.
Runtime imports are checked against it and Cranelift signatures are built from its wire types.
Every linked Rust shim also contains compile-time function-pointer checks for all registered
exports, catching drift on either side of the ABI. Text-producing helpers return managed owned
values. Binary C bridge helpers use program-generated `Bytes` import and read adapters,
so the Rust runtime does not assume a Foster object layout. Callback packet arguments
transfer one owned reference into the generated entry point; returned packets are copied
and released using their `Bytes` cleanup thunk.
These checks establish signature compatibility; they do not by themselves prove runtime ownership
behavior; the cleanup guarantees and limits are described below.

## Optimization architecture review

The November 2026 scanning review keeps the frontend, shared SSA, specialized native
SSA and physical SSA boundaries. Each resolves a different contract: source loan
validity, backend-independent values, concrete storage and resource identities,
then actual helper and failure control flow. Collapsing these boundaries would
make ownership and effect reasoning depend on machine lowering details.

The implemented simplifications remove repeated dead-reference scans in favor of
dependency liveness, run poll placement after the authoritative ownership plan,
and share the closed runtime effect contract between its three consumers.
Reference setup prologues preserve the first real poll on each path while allowing
later bounded regions to coalesce. The experiment and complete measured length
sweep are in `research/experiments/compiler-architecture` and
`research/results/compiler-architecture-2026-11-11.json`.

On the measured Windows AMD64 host with Java 21, three rotating process forks
and five checked batches per workload produced these median full-text parse times.
The baseline is the frozen compiler from the preceding storage-proofs experiment;
both Foster compilers consume the same source tree.

| Input bytes | Foster before ns | Foster after ns | Time reduction | Java ns |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 1109.3 | 1113.7 | -0.4% | 16.6 |
| 16 | 1173.9 | 1154.7 | 1.6% | 42.5 |
| 256 | 2212.6 | 1928.1 | 12.9% | 563.7 |
| 4096 | 18595.1 | 14173.1 | 23.8% | 8697.8 |

The 20% elapsed-time target is exceeded for 4096 bytes but remains unmet for the
primary 256-byte case. Short-input fixed overhead remains substantial. The full
report includes parser component workloads, fork medians, checksums, code hashes,
allocation diagnostics and validation; these numbers do not establish a general
application or compilation speedup.

Proven unreachable physical paths are now removed before transitive analyses;
the follow-up experiment is in `research/experiments/physical-cfg`, with measured
results in `research/results/physical-cfg-2026-11-12.json`. It removes 225 physical
blocks and 43 call instructions in the scanner build. Effect summaries and the
scan loop's encoded instruction bytes before linking remain unchanged; the seven-fork sweep
shows no demonstrated scanning speedup. Allocation and copy counts match, and
both allocation ledgers balance. The remaining
structural candidates are shared CFG edge traversal and explicit analysis
preservation at mutation boundaries. These are follow-up proposals, not
implemented optimizations. Exact callable cleanup provenance could improve effect
precision, but unknown callbacks and destructors must remain barriers. Pruning
unreachable layout and literal emission targets build cost and size separately
from program runtime.

LLVM's [analysis preservation model](https://llvm.org/docs/NewPassManager.html)
supports making invalidation explicit. MLIR's
[effect resources](https://mlir.llvm.org/docs/Rationale/SideEffectsAndSpeculation/)
support separating resource domains; they do not replace byte-range alias proofs.
Rust's [MIR pass ordering](https://rustc-dev-guide.rust-lang.org/mir/passes.html)
and [dataflow framework](https://rustc-dev-guide.rust-lang.org/mir/dataflow.html)
provide useful comparisons for resolving resource work before low-level optimization
and using fixed-point worklists. Foster retains its own aliasing, cleanup and
scheduling contracts.

## Runtime cleanup guarantees and limits

Filesystem, clocks, TCP, and timed socket readiness share the injectable host-provider boundary
with the VM. See [host providers](host-providers.md) for embedding setup, Foster provider contracts,
and the current limits of per-operation readiness offloading.

The [remote lifecycle contract](remote-semantics.md) implements scoped cancellation and conservative
request-lifetime checks. Native workers contain language execution failures
and deliver `Result<T, RemoteError>` through futures. Failure is terminal for the worker, including
when the failing future is discarded. Queued and later calls receive the original failure without
invoking their methods; rejected messages release transferred arguments.

Generated calls check the current execution context's failure state before using their results and release live
managed values as they return through generated frames. Main-thread failures follow the same
cleanup path before the entry shim reports a diagnostic and exits. This avoids unwinding through
Cranelift frames or treating placeholder return values as owned results. Allocation-census tests
exercise successful exits and failures in both optimization modes, checking for leaks and duplicate
deallocation, including opaque host response buffers.

The private generated-body ABI appends one opaque execution-context pointer to the ordinary
parameters. Direct calls, selected contract/copy implementations, and concrete closure targets
forward this same pointer. A concrete closure's verified layout identifies its function and
specialization, allowing a direct body call. Logical Foster signatures and ownership metadata
exclude the borrowed pointer. Context-free entry adapters preserve the main, stored-function,
erased-callable, destructor, and callback ABIs; they acquire the active context and enter the
body. Remote request adapters acquire the receiving actor's context rather than adding the
caller's pointer to a request frame. Closure and callable objects store code/environment data,
never an execution-context pointer. Reentrant callbacks enter through their own adapter.

Forwarded handles and incoming parameters bypass local cache selection. Generated helper routines
without a shared handle still analyze the completed CFG: one reachable use selects direct lookup,
exclusive branches take a maximum count, and repeated uses share an acquisition in a common
dominator outside cycles. This is conservative about zero-trip loops and branch frequency.
The boxed context remains stable for the thread or coroutine's lifetime; the handle stays in
the native invocation and follows a coroutine's stack across suspension and worker changes.
This depends on the pinned May implementation retaining each boxed local until its owning
thread or coroutine exits; dependency upgrades must preserve that address and lifetime contract.
Each status read borrows the failure field only for that read; no field borrow is held across a call.
The handle cannot escape into Foster values or another execution context.
Callback and embedded-execution save/restore and cleanup continue to update the same context.
Cancellation polls continue to return their own failure status, avoiding a duplicate query.

Optimized native preparation plans ownership before coalescing redundant block-entry polls
across bounded control flow. It retains function-entry polls and every DFS back-edge target's poll, so every reachable cycle,
including an irreducible cycle, still polls. Between these points it uses the maximum distance
over all incoming paths, retaining another poll before a combined region would exceed 64 native
IR instructions including terminators. This is a bound on newly combined scalar regions, not on
machine instruction count, an existing large basic block, or arbitrary host-call latency.
Calls, allocation, actual normal-path ownership actions, addressable edge rebinding, dispatch,
host operations, and future waits are conservative barriers: their existing entry poll and the next
available block-entry poll remain. Verified inline reference reads and primitive stores, bounded
scalar computations and non-addressable SSA token transport can share a region when their
ownership plans contain no normal-path actions. Failure-only cleanup remains attached to its
original instruction. If reference legalization prepends an unpolled ABI setup block, every path
retains its first actual poll rather than disabling coalescing for that function.
Removed poll results become unused SSA seeds, and failure
cleanup indices move with their original instructions; retained polls use the same ownership
safe points. Unoptimized compilation retains the original block-entry polling.

Each retained actor poll still decrements the shared 1024-poll scheduling budget. Coalescing
can change the amount of work between yields, but bounded scalar regions, polling cycles, and
function-entry checks preserve cooperative progress and cancellation through generated code.
This does not establish a wall-clock cancellation guarantee for blocking host operations.

`deinit() -> ()` runs once at ownership end before child values are
released. Compiler-owned Copy/Drop dispatch slots select concrete implementations, and generated
layout destructors invoke the callback while the receiver is intact. A header flag transfers the
cleanup obligation across internal copy-on-write updates and prevents recursive invocation.
Cleanup saves and restores an existing language failure while running subsequent callbacks.
Host wrappers close external resources automatically only when they implement `deinit`; scoped
remote cancellation follows owner lifetimes, while process shutdown ordering remains open. Host-fatal events
such as allocation failure and invalid compiler/runtime metadata are
outside modeled language failure cleanup.

Optimized native code allocates stack homes only for values whose storage is taken by reference.
Other values remain in SSA form. A native-only cleanup propagates non-addressable scalar
copies, removes unused scalar block parameters, and threads blocks containing only a
cancellation poll and a jump. Poll-only cycles and addressable parameter rebinding are
preserved; calls, checked arithmetic, ownership operations, and remaining cancellation
points retain their failure cleanup. This cleanup does not modify VM bytecode or its
optimizer, and unoptimized native builds retain the original lowering.

Locals passed by reference retain addressable storage across control-flow edges. Native
instruction operands and branch arguments reload that storage after possible alias mutations,
including replacement of aggregate storage during copy-on-write. Nested indexed writes preserve
their projected destination and detach shared ancestors before taking child addresses.
Shared lowering captures scalar value reads before evaluating later operands or running
cleanup. Native legalization implements those captures with direct loads or scalar moves;
later storage reloads cannot change an already-captured operand. Borrowed arguments and
receivers continue to identify their original storage.
Conditional branches and assertions read borrowed Boolean pointees before testing
them; branch reads precede either edge's cleanup. Iterator element references keep
their original storage and are not interpreted as Boolean pointer values. C argument
packet construction likewise dereferences borrowed Bytes before reading its data
and length, preserving embedded zero bytes and independent reply snapshots.
Projected record and list receivers are borrowed during field, index, and read-only method
access. Reading a nested scalar therefore does not retain an intermediate record or
list snapshot that would force a later write to detach from existing aliases.
Immutable built-in wrappers keep their value accessors. Final owned reads and
independent iterator snapshots retain their value semantics.
Loaded reference parameters remain borrowed during cleanup. Failure cleanup reloads address-taken
owners after a failing call, releasing replacement storage rather than its pre-call pointer.

SSA sealing also preserves the drop planner's protection of weak-reference origins across joins,
while explicit ownership drops still clear their storage. Copying a reference into a value-typed
branch result loads the pointee before releasing its origin.

Native value-returning functions read indexed references before releasing local origins. For
example, `let selected = & items[0].left[0]` followed by `selected` as an `Int` function's
result returns the selected integer directly. Both explicit and implicit returns support this
conversion. Ownership checking still rejects escaping borrows of local managed storage (`E0402`).
