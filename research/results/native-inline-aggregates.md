# Local inline aggregate fields

Eligible nonescaping parent records and their scalar-only child records now share
one contiguous stack region. Each object is constructed directly at its final
address, at its original instruction site. Child construction can precede parent
initialization without copying or relocating the child. Scalar operands retain
their original evaluation order and snapshots.

Global layouts retain their normal field pointer slots, object headers, and
descriptors. The parent slot points into its own region, and proven owned child
loads can use that stable address directly. Read-only field-reference projections
continue pointing to the original parent slots. Escaping heap parents retain the
boxed representation. This is an allocation-local optimization, not a general
packed-field ABI or an interprocedural ownership change.

## Preservation boundary

The parent must be a complete, concrete, nongeneric record without custom
destruction. Its fields must be primitive scalars or freshly constructed concrete
children containing only primitive scalars, without custom destruction. Child
constructors must precede the parent in the same block, and children cannot be
shared with another parent construction. Deeper nesting and managed child
contents retain boxed storage.

All owner aliases and field projections must remain in that block. Only reads,
SSA move aliases, drops, and bounded read-only child projections are admitted.
Calls may use scalar field values; references or owners passed to calls reject
embedding. Mutation, replacement, consuming extraction, capture, equality,
return, outgoing CFG arguments, and escaping borrows also reject it. Associated
homes must exclude any other managed identity. Each region is bounded to 4 KiB,
with 16 KiB per function, separately from caller-provided result-storage slots.

Physical placement evidence is computed once from verified native IR, logical
types, and physical layouts. Shared semantic graphs and checked call plans remain
unchanged. Caller-provided result storage and inline aggregate storage share the
physical cleanup-elision mechanics while keeping their eligibility proofs
separate. Only the proven trivial owners' retains, releases, overwrite cleanup,
and failure cleanup are omitted. Other owners retain their cleanup order.

Reserved stack memory has no cleanup obligation before initialization. Children
have no managed contents or destructor, so an abandoned parent construction has
no hidden cleanup to run. The implementation preserves all modeled polls,
failure propagation, context passing, actor budgets, and runtime code.

## Correctness

The complete native suite passes **128 tests**, with one ignored manual profiler;
both agent-documentation tests also pass, for **130 passing Rust tests**.

Six new tests cover:

- One physical region with nonoverlapping, aligned parent/child addresses and
  no allocation import in optimized output.
- Multiple children containing mixed Bool, Float, and Int fields.
- Bounded child views, and fallback for escaping borrows, mutation, replacement,
  moves out, return, CFG crossings, deeper nesting, managed contents, and custom
  parent/child destruction.
- Field snapshots when a later initializer mutates a source scalar, alongside
  boxed records, a forwarded item, borrowed views, a partial move, a String field,
  and an unrelated destructor.
- An allocation census: seven parent/child pairs use **14 allocations without
  optimization and zero with optimization**, both ordinarily and in one actor.
- A sweep through 128 cancellation thresholds in both optimization modes.
  Helper calls run after child construction but before parent initialization,
  and again with the parent live. The census rejects leaks, invalid frees, and
  allocation-layout mismatches.

Existing callback, actor-isolation, cancellation responsiveness, fairness,
virtual-thread suspension, and shutdown checks pass unchanged. Both Foster
fixtures and the benchmark are checked and formatted with the checkout compiler;
fixture VM/native results agree, including destructor output.

## Benchmark method

Baseline: the preceding uncommitted compiler, including caller-provided result
storage, SHA-256
`821ab87bb95c03235406a0eb1ffd111d861cb2992a2cd012b2dbd9e40b36d9d8`.
Changed release compiler SHA-256:
`e4c838c4b60165e5b0c7ac06439acf23bcd3cce9d3ee7521c43006d742103471`.
The working tree is based on `995973d` plus the preceding uncommitted changes.

Each variant/workload has two independent builds with matching object hashes.
All variants link the exact same production runtime archive; Rust entry sources
match within each workload. Five fresh process forks per variant alternate
before/after execution. Each process calibrates to at least 100 ms, performs two
warmups and five measured batches. Summaries are medians of process medians.
All builds and tests finish before timing. All **550 measured checksums** pass.

The microbenchmark uses varying inputs, cycling through eight values. Calibration
starts at eight iterations and doubles; each group sums to 344, so the checksum
is 43 times the iteration count. The borrowed inspector contains a loop to
retain its call and exercise the boxed fallback. A scalar loop computes the same
checksum. Measurements exclude process startup and reporting.

Ordinary and actor Taker use unchanged library revision
`b41699487bc707fed75f981933de13b48f8d08d7`. Actor mode wraps the same scalar entry
in one coroutine on one worker, without a competing actor or installed
cancellation control/probe. Java is not remeasured. No allocator overrides or
allocation counters are injected into timing binaries.

Machine: AMD Ryzen 5 4500, Windows AMD64 10.0.26300, Rust 1.98.1,
Cranelift 0.134.4; production mimalloc 0.1.52 / bundled 3.3.2.

## Results

| Workload | Before ns/iteration | After | Time change |
| --- | ---: | ---: | ---: |
| micro / fresh | 84.00 | 7.50 | -91.07% |
| micro / borrowed | 93.30 | 93.43 | +0.14% |
| micro / scalar | 6.44 | 6.48 | +0.61% |
| taker / literal16 | 1113.18 | 1087.02 | -2.35% |
| taker / integer9 | 933.56 | 935.38 | +0.19% |
| taker / scan256 | 19971.11 | 20327.26 | +1.78% |
| taker / trimmed_integer | 5575.27 | 5564.60 | -0.19% |
| actor / literal16 | 1725.67 | 1718.44 | -0.42% |
| actor / integer9 | 1391.33 | 1396.75 | +0.39% |
| actor / scan256 | 38747.07 | 38967.94 | +0.57% |
| actor / trimmed_integer | 7227.07 | 7253.39 | +0.36% |

The eligible nested-record case is **11.20× faster**, with **91.07% less time**
and both heap allocations per iteration removed. The borrowed-consumer control
is 0.14% slower, and the scalar control is 0.61% slower. These are observations
on one machine, not confidence intervals or an application-wide speedup estimate.

The microbenchmark's native `.text` section shrinks from **62,871 to 62,503
bytes** (368 bytes). Taker's ordinary and actor native objects are byte-for-byte
identical before and after, retaining a 369,511-byte native `.text` section.
Its timing differences therefore do not demonstrate a compiler speedup or
regression from this optimization. This first slice does not close the Java gap.

The [JSON](native-inline-aggregates.json) retains all measured batches, process
medians, passing test names, machine details, and compiler/source/object/entry/
runtime hashes. See the [experiment instructions](../experiments/inline-aggregates/README.md)
for reproduction. Binaries, objects, IR, and logs remain under ignored
`target/research/inline-aggregates`.

Functional cancellation/fairness checks do not measure contended actor throughput
or tail latency. Escaping heap aggregates, managed nested payloads, generic and
deeper nesting, and cross-block lifetimes require stronger placement and cleanup
evidence and remain boxed.
