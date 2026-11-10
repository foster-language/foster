# Managed caller-provided native result storage

## Result and scope

Native caller-provided storage now supports eligible freshly constructed records
with managed fields. The seven-call preservation fixture reduces backing
allocation requests from **14 to 7**, retaining the seven child allocations and
their original destructor obligations. It introduces no allocation-group owner,
extra shared counter, heap-object flags, or new branch in ordinary heap cleanup.

**This first extension does not reduce current Taker allocations.** The controlled
census finds no eligible managed caller slots in any of the four application
workloads. The before/after benchmark objects are byte-for-byte identical. Timing
differences between those images therefore cannot establish a compiler speedup.

## Eligibility and cleanup

The callee must return one fresh, fully initialized concrete record through a
single return. Its own custom destructor, forwarded original items, interface
result views, deferred initialization, fallible field adaptation, and arbitrary
post-construction operations retain the normal ABI. Address-taken result homes
and implicit ownership overwrites at the constructor also retain that ABI, so
callee cleanup cannot confuse fresh supplied storage with an earlier identity.
Managed child destructors
are supported. Field representations must match exactly at construction; all
potentially failing field computations happen before writing the supplied slot.

After construction, releases of exact field-source temporaries are permitted:
the result has retained those representations, so those releases cannot invoke
their final destructors. Unrelated managed cleanup after construction retains
the heap fallback. Failure before initialization cleans up the callee's owned
temporaries without treating the caller slot as initialized.

At each eligible static call, the result root and its field addresses must stay
inside the same native IR block. Moves and local nested-field reads are tracked.
Root/field addresses cannot escape through a call, capture, return, comparison,
store or CFG edge. Independent heap children can be read and passed onward under
the original ownership evidence. Whole-root borrowing, unknown callable results,
parent wrapping, root replacement and root copy-on-write retain the heap path.
An explicit field move that requires root copy-on-write likewise uses that path.

Each call site has its own aligned fixed stack slot; result size is capped at
4 KiB and the result-slot budget is 16 KiB per function. Loop iterations reuse a
slot only after the local result's ownership ends. Fresh identity is established
at its final address; existing items and escaping roots are never relocated.

Managed result roots keep their existing per-object retain/release counts and
ownership boundaries. Cleanup selects a private in-place destructor statically.
It uses the same field-cleanup builder as the ordinary heap destructor and omits
only the root's final deallocation. Child objects always use their ordinary
destructors. Both caller cleanup and the result-producing callee's failure
cleanup select this path for supplied storage. There is no runtime flag test.

This changes physical placement, not `CallPlan` ownership, effects, provenance,
logical layouts, the public native ABI, or borrowed-result contracts. The earlier
scalar placement path still elides trivial cleanup; managed cleanup is preserved.

## Application allocation census

The [raw census](managed-result-storage-allocations.json) measures 1,000 parses per
workload with identical parser setup. Both variants use the same optimized
prepared graph; the control disables only managed result slots. Allocation
tracking checks complete reclamation and invalid frees independently of timing.

| Workload | Requests before | Requests after | Requested bytes before and after | Managed placement sites |
| --- | ---: | ---: | ---: | ---: |
| literal16 | 24,008 | 24,008 | 863,304 | 0 |
| integer9 | 20,005 | 20,005 | 742,177 | 0 |
| scan256 | 39,007 | 39,007 | 1,872,528 | 0 |
| trimmed_integer | 128,033 | 128,033 | 4,999,526 | 0 |

Taker's `Input` results are passed to parser callables or stored in `Matched`;
`Matched` is then stored in a returned `ParseResult`. These boundaries do not
satisfy this local placement proof. The enum result itself is outside this
fresh-record extension. The next prerequisite for application savings is locality
evidence across those calls and enclosing result structures; this experiment
does not assume that evidence or weaken the existing escape checks.

## Benchmark method

The [experiment instructions](../experiments/managed-result-storage/README.md)
describe separate build and timing phases. The baseline is committed Foster
`4c3064af55deceb5b1c1bdb60dbf751af71b2360`; the updated compiler adds this
working-tree change. Taker stays at `b41699487bc707fed75f981933de13b48f8d08d7`.
Every input source hash is retained with the raw timing results.

The host is a Ryzen 5 4500 on Windows 10.0.26300 x64. Native compilation uses
Cranelift 0.134.4 at `speed` with the production mimalloc allocator. Runtime and
entry linking use rustc 1.98.1 / LLVM 22.1.8. Java is JDK 21+35-LTS-2513, compiled
with `javac --release 21` and run with `-Xms256m -Xmx256m`.

Java warms up for two seconds per workload. Both implementations calibrate to a
batch of at least 100 ms; native Foster then performs two extra warmup batches.
Each process reports five measured batches per workload. Nine forks rotate all
three backends through each position equally. Reported values are the median of
each process's median. Builds, tests, profilers and allocation instrumentation
are excluded from the timing phase. Inputs are ASCII, so byte, Unicode-scalar,
and Java UTF-16 lengths agree for these cases.

## Fresh Taker versus Java comparison

The [raw timing results](managed-result-storage.json) retain all 540 passing
batch checksums, input hashes, fork medians and ranges. Times are ns/parse.

| Workload | Native before | Native after | Java | After / Java |
| --- | ---: | ---: | ---: | ---: |
| literal16 | 1,110.26 | 1,103.95 | 23.57 | 46.8x |
| integer9 | 937.08 | 926.98 | 50.21 | 18.5x |
| scan256 | 20,123.05 | 19,813.10 | 574.71 | 34.5x |
| trimmed_integer | 5,614.80 | 5,598.57 | 107.45 | 52.1x |

**These before/after differences are measurement variation, not an optimization
effect.** The [artifact identity record](managed-result-storage-artifacts.json)
verifies identical native objects, entry source, cached runtime library, and
linked executable `.text` bytes, size, and RVA. The native object hash remains
`1fd10a6b09fb0dfcc8185553ca465c11563630ad28003aab5cac870b14ec2bc0`, matching
the committed compiler's previous Taker comparison. The linked `.text` hash is
`ce5e3d512135d0669bb916a193b2c8581529b1112a9fdbb929ea30f41f75381e`
for both images (737,792 bytes at RVA 4,096).

Before compiler SHA-256:
`e4c838c4b60165e5b0c7ac06439acf23bcd3cce9d3ee7521c43006d742103471`.
Timed after compiler SHA-256:
`61aeea19fe3881a780f147865ab1a16dc78b3eba0474bf38ba85505580bae573`.
The cached runtime library is identical:
`654ace023fdab48303b99bf12b1510e2cd8bd0a6e253d4973479118e27609c2e`.

Final review added the conservative address-taken-home and implicit-overwrite
eligibility guards. The final compiler SHA-256 is
`9dbf1786d4c9b32030a0ea231e158a7136515d31884609b2dbdf778d319e5522`.
Its [independent rebuild identity record](managed-result-storage-final-artifacts.json)
verifies that the final Taker object, entry source, runtime library and linked
`.text` are identical to the timed code. The runtime measurements are retained
under this exact-code identity check; the raw JSON records both compiler stages.

## Preservation validation

- Full final native suite: **135 passed**, two manual tests ignored. The ignored
  Taker census was run separately and passed.
- Documentation examples: **2 passed**. Taker package: **46 passed**.
- All three new Foster fixtures pass formatting checks; the allocation fixture
  is checked and executed in both optimized and unoptimized modes.
- The seven-iteration managed fixture allocates 14 objects before placement and
  seven afterward, in both ordinary and one-worker actor execution. It retains
  the child allocations and custom destructors. Cancellation thresholds include
  a fully initialized result live across an unrelated call, as well as failures
  before initialization; every execution checks full reclamation.
- Additional fixtures exercise direct String/List/variant contents, independent
  child storage, ownership moves, local reborrowing, replacement, callable
  boundaries, parent wrapping, and copy-on-write fallbacks.
- Failure tests cover callee failure before construction, caller-body failure
  after initialization, child-destructor failure, and preservation of the first
  error when cleanup also fails. A separate allocator-injected failure is
  observed by the callee after construction and proves that the callee releases
  contents without freeing the supplied stack slot. Its test asserts that the
  managed placement path is actually selected.

The full suite ran after the final callee-cleanup hardening and conservative
eligibility guards. The allocation and
cancellation test was repeated after strengthening its fixture with the unrelated
call, preserving the 14-to-7 counts. No Taker source or production runtime change
is part of this implementation.
