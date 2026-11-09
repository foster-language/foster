# Caller-provided storage for fresh owned records

Native optimized direct calls can construct an eligible owned record directly in
caller stack storage. The caller reserves a distinct slot and passes its address
to a private placement body. Construction initializes that address rather than
allocating a heap object. The ordinary body and context-free entry ABI remain
available for other calls. No completed object is copied or reconstructed.

## Preservation boundary

The first implementation accepts concrete records containing only primitive
scalar fields, without a custom destructor. The sole normal return must directly
return a complete constructor, followed only by trivial scalar drops. Earlier
callee control flow, checked arithmetic, polls, and failures are retained.

At the caller, the direct result and all move aliases must remain in one block.
Only value field reads, moves, and drops are allowed. A borrow, argument,
capture, equality operation, aggregate store, return, or outgoing CFG argument
rejects placement. Every associated home must exclude other managed identities.
Slots are distinct per call site and reused only when that site executes again;
no result alias can cross its backedge. Limits are 4 KiB per result and 16 KiB
of result slots per caller.

Owned incoming items and borrowed returns are never reconstructed. Managed
fields, custom destructors, deferred construction, indirect calls, escaping
results, and mixed homes retain the existing representation and ABI. Some safe
patterns are intentionally excluded until there is a stronger preservation proof.

Placement evidence is computed once from verified native IR, frozen logical
signatures, and layouts. Physical lowering uses that evidence for the private
call ABI and omits only the placed records' trivial retain/release actions,
including failure paths and overwrites. Other ownership actions keep their
verified order. No semantic graph is rewritten, and the checked call's target,
arguments, effects, and result origins are unchanged.

Before construction, the caller has only raw stack storage. Scalar constructor
operands finish before initialization; no fallible operation follows construction
in an eligible callee. After return, cancellation discards trivial stack storage
and performs all remaining managed cleanup. Poll placement, execution-context
passing, actor budgets, runtime code, and the allocator are unchanged.

Placement variants are appended after the ordinary bodies. An initial version
interleaved these copies, perturbing unrelated code placement. That checkpoint's
complete timings are retained in the JSON. The borrowed and scalar controls had
identical function bytes at different addresses; code placement is a plausible
explanation for their earlier slowdown, rather than additional executed work.

## Correctness

The complete native suite passes **122 tests**, with one ignored manual profiler;
both agent-documentation tests also pass. New tests cover private destination
signatures and allocation-free bodies; escaping, borrowed, nested, forwarded,
deferred, replaced, and destructor-bearing exclusions; and VM/native execution
in both optimization modes. A mixed fixture retains borrowed views, ordinary
heap results, an indirect call, a nested managed record, a destructor, and an
eligible fresh result together.

An instrumented fixture performs seven constructions. It records **seven native
allocations without optimization and zero with optimization**, both ordinarily
and inside a one-worker coroutine. A sweep through 128 cancellation thresholds
per optimization mode covers cancellation before construction and with live
results. Allocation census checks reject leaks, invalid frees, and layout
mismatches. Existing callback, actor-isolation, scheduling, fairness, and shutdown
tests pass. The fixtures are checked, run, and formatted with the checkout compiler.

## Benchmark method

The baseline is the preceding uncommitted compiler based on `995973d`, including
the ordinary-Taker cleanup/layout fix: SHA-256
`976f4fabeb282ff111f58252f526ed281a60e52ce08398260f6519d5498b2918`.
The final compiler is SHA-256
`821ab87bb95c03235406a0eb1ffd111d861cb2992a2cd012b2dbd9e40b36d9d8`.
Both are release builds, with native optimization enabled and production mimalloc.

Two independent builds per variant and workload reproduce identical object
hashes. All variants use the exact same runtime archive; entry sources match
within each workload. Baseline binaries are reused for the final comparison.
The first build is timed in five fresh process forks, alternating before/after
order, after all builds and tests finish. Each process calibrates to at least
100 ms, warms up twice, and measures five batches. Summaries are medians of
process medians. All **550 measured checksums** pass.

The focused benchmark measures directly read results, a borrowed-consumer fallback,
and a scalar-loop control. Constructor and borrowing helpers contain loops so
their calls remain present. Measurements exclude process startup and reporting.
Taker is unchanged at `b41699487bc707fed75f981933de13b48f8d08d7`. Actor mode runs
the same scalar entry in one coroutine on one worker, without competing actors
or an installed cancellation control/probe. Java is not remeasured.

Machine: AMD Ryzen 5 4500, Windows AMD64 10.0.26300, Rust 1.98.1,
Cranelift 0.134.4; mimalloc 0.1.52 / bundled 3.3.2. Raw process and batch samples,
compiler/source/object/entry/archive hashes, test names, and the earlier checkpoint
are retained in the [JSON](native-result-storage.json). Binaries, IR, and logs
remain under ignored `target/research/result-storage`.

## Results

| Workload | Before ns/iteration | After | Time change |
| --- | ---: | ---: | ---: |
| micro / fresh | 44.66 | 6.19 | -86.15% |
| micro / borrowed | 51.71 | 52.32 | +1.18% |
| micro / scalar | 1.07 | 1.09 | +2.20% |
| taker / literal16 | 1089.45 | 1079.92 | -0.88% |
| taker / integer9 | 923.42 | 929.02 | +0.61% |
| taker / scan256 | 19685.82 | 19738.89 | +0.27% |
| taker / trimmed_integer | 5581.76 | 5449.37 | -2.37% |
| actor / literal16 | 1706.12 | 1739.34 | +1.95% |
| actor / integer9 | 1374.91 | 1371.95 | -0.22% |
| actor / scan256 | 38276.88 | 38379.15 | +0.27% |
| actor / trimmed_integer | 7152.92 | 7288.72 | +1.90% |

The eligible fresh-record case improves from **44.66 to 6.19 ns/iteration**:
**7.22× faster**, or **86.15% less time**, with its one heap allocation per
iteration eliminated. The borrowed-consumer fallback is 1.18% slower and the
scalar control is 2.20% slower; this is not a uniform improvement. The initial
interleaved checkpoint had a 22.71% scalar-control slowdown; appending placement
bodies reduced that observed regression without changing their instructions.

The focused native `.text` section grows from 61,303 to 61,527 bytes (+224
bytes, 0.37%) because the ordinary callable body remains available alongside
the placement body. A selected microbenchmark speedup is not an application-wide
estimate. Process medians and all checkpoint samples remain in the JSON.

Taker has no eligible placement call in this first implementation. Its native
object is byte-for-byte identical before and after, in ordinary and actor modes;
the native `.text` section remains 369,511 bytes. Timing differences for Taker
therefore do not demonstrate a compiler speedup or regression from this change.
The result is a narrowly targeted allocation improvement, not a measured closure
of the Java gap. Enums, managed result payloads, borrowed consumers,
and results crossing caller CFG edges need additional evidence and are excluded.

Five forks on one machine do not establish performance across applications or
architectures. Functional cancellation/fairness preservation does not measure
contended actor throughput or tail latency. See the
[experiment instructions](../experiments/result-storage/README.md) for reproduction.
