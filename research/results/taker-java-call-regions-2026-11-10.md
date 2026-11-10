# Managed parser call regions and Taker versus Java

The native compiler now eliminates eligible managed parser intermediates' **heap
allocations across calls and nested records/enums**, using bounded caller-owned
storage. `Input`, `Matched`, and `ParseResult` can share that backing region while
retaining their individual identities, reference counts, and original cleanup
boundaries. This extension preserves their managed representations; it does not
scalar-replace every intermediate or remove its reference-count operations.

The application census removes **5–41 heap requests per parse**. The fresh
nine-process comparison measures **2.3% less literal time, 5.3% less integer
time, and 4.8% less trimmed-integer time**. Scanning is effectively unchanged.
Java remains substantially faster.

## Fresh paired comparison

Times are ns/parse; lower is better. Each entry is the median of nine processes'
five-batch medians. All **540 batch checksums pass**.

| Workload | Native before | Native after | Java 21 | Time reduction | After / Java |
| --- | ---: | ---: | ---: | ---: | ---: |
| literal16 | 1,045.56 | 1,022.01 | 22.41 | 2.3% | 45.6x |
| integer9 | 904.01 | 856.12 | 47.94 | 5.3% | 17.9x |
| scan256 | 12,759.24 | 12,719.27 | 565.42 | 0.3% | 22.5x |
| trimmed_integer | 5,079.36 | 4,834.49 | 100.33 | 4.8% | 48.2x |

The scanner's before/after process ranges overlap: 12,643.20–12,877.19 ns before
and 12,664.09–12,816.64 ns after. Its 0.3% median difference does not establish
a speedup. The other workloads' process ranges do not overlap in this run.
The [raw timing data](taker-java-call-regions-2026-11-10.json) retains all batches,
fork medians/ranges, source hashes, compiler identities, and allocation counts.

The control is the frozen compiler from the
[previous comparison](taker-java-latest-fixes-2026-11-09.md), including the
borrowed-effectful-callable crash fix. Workload and sibling Taker source hashes
are unchanged. Both variants use the same production allocator/runtime archive.
The measured change includes regional allocation and the regional call paths
needed to forward storage; this is not an allocator-only ablation.

## Heap allocation census

A separate instrumented control disables only call regions in the same optimized
prepared program. Other placement passes remain enabled in both variants; Taker
still has zero managed caller-result slot sites. Each row measures 1,000 parses
plus parser setup, checks its result, and verifies complete heap reclamation.

| Workload | Requests before | Requests after | Removed | Bytes before | Bytes after |
| --- | ---: | ---: | ---: | ---: | ---: |
| literal16 | 24,008 | 19,008 | 5,000 | 863,304 | 607,304 |
| integer9 | 20,005 | 15,005 | 5,000 | 742,177 | 486,177 |
| scan256 | 28,007 | 20,007 | 8,000 | 1,273,528 | 889,528 |
| trimmed_integer | 128,033 | 87,033 | 41,000 | 4,999,526 | 2,959,526 |

These are requests, not live object counts. Approximate per-parse heap request
reductions are 24→19, 20→15, 28→20, and 128→87, respectively. Setup is included,
so the rounded per-parse counts are approximations. Buffer data and unsupported
representations retain heap allocation; construction, sharing, and cleanup still
perform work even for region-backed records.

## Placement and cleanup proof

The caller establishes a local result storage group from verified shared places.
The complete graph of moved values, projected references, extraction results, and
failure-only owners must remain within the call's block. Reused physical homes
cannot hide another managed identity. Returning the graph, crossing a CFG edge,
publishing it through a store, or passing it to an unproved call keeps the heap path.

A fixed-point callee analysis permits local managed construction and scalar
effects, while rejecting managed publication through incoming storage. It follows
static calls, possible native closure targets, and Copy dispatch. Projections and
unknown results conservatively count as potentially external roots. Unknown
services, foreign calls, remote sends, and custom root constructors retain the
ordinary path. Existing ownership/effect checking remains authoritative.

Private regional bodies take an invocation-borrowed region argument. Known calls
forward it; regional callable dispatch considers at most 16 guarded targets and
retains the original indirect fallback. Reference adapters that do not match the
guarded ABI keep that fallback. Context-free/public entries and stored callable
ABIs do not change, and no region pointer is stored in an execution context or TLS.

Each region reserves 16 KiB plus a two-word cursor header in the caller frame;
at most two sites are selected per function. Eligible fixed-size record and enum
allocations are capped at 4 KiB. Allocation preserves zero initialization and
falls back to the heap on exhaustion. Existing caller-result slots and local
scope arenas keep their separate placement rules.

An internal header bit distinguishes region backing from heap backing. Reference
counts, descriptors, field initialization, ownership transfers, and recursive
destruction remain intact. Normal destruction runs at the original boundary and
skips only a marked object's final deallocation. Independently allocated children
retain normal heap cleanup. No destructor is delayed until the region ends, and
no original item is relocated. Region bytes can be reused on a later iteration
only because the caller proof excludes a surviving result graph.

## Remaining costs

Seven separate exact-code captures collect **3,226 main-thread self samples**.
All **140 profile batch checksums** pass. There are zero context-read failures
or unresolved symbols; all 117 ordinary and 86 regional bodies have verified
source identities.

| Function or nonoverlapping sample group | Samples | Self share |
| --- | ---: | ---: |
| Allocation/free wrappers and mimalloc | 548 | 17.0% |
| `matching_prefix_end` regional body | 531 | 16.5% |
| Memory copy/set | 250 | 7.7% |
| Generated cleanup | 242 | 7.5% |
| `at_checkpoint` regional body | 177 | 5.5% |
| Literal matcher regional closure | 168 | 5.2% |
| Checked-reference helpers | 146 | 4.5% |
| `signed_number` regional body | 137 | 4.2% |

Allocation/free, copying, and generated cleanup still account for **32.2%** of
samples. Reference-count work and inline checks inside generated bodies are not
separately attributed by this sampler. No samples land in the named out-of-line
context-lookup, polling-service, or failure-pending helpers.

The modest timing gain despite fewer heap requests is consistent with retaining
managed construction and cleanup work. The scanner's per-scalar loop remains
the largest individual body. Useful next steps are promoting proven local
reference homes to scalar SSA, carrying known predicate targets through the
whole scanner loop, and eliminating more wrapper construction/retains across
calls. This run does not measure those proposed changes or Java JIT internals.

The [raw profile](taker-call-regions-profile-2026-11-10.json) retains every sampled
instruction pointer, source mapping, symbol histogram, and profile-run checksum.
These are whole-process self samples across setup, calibration, warmup, and all
workloads, not inclusive stacks or per-workload attribution. Instrumented timing
is excluded from the throughput comparison.

## Validation and provenance

- Full native suite: **148 passed**, zero failures, three manual tests ignored.
  The call-region Taker census was run separately and passed.
- Documentation examples: **2 passed**. Taker package: **46 passed**.
- New regressions cover nested records/enums across calls, original custom-child
  destructor timing, failure after construction, recursive region exhaustion and
  heap fallback, publication/escape rejection, and balanced allocation ledgers.
  VM runs use both optimization modes; native runs include unoptimized, optimized
  control, and optimized regional builds.
- Ordinary and one-worker actor cancellation exercise 192 thresholds plus a
  successful completion. Poll counts match with regions enabled and disabled,
  and heap ledgers are empty after every invocation.
- The additional [Taker preservation source](../experiments/call-regions/preservation.fos)
  checks mixed Unicode, parse failures, overflow, repeated invocation, and active
  frame independence. VM and native executions both return 42.

The host is an AMD Ryzen 5 4500 on Windows 10.0.26300 x64. Java is JDK
21+35-LTS-2513, compiled with `--release 21` and run with `-Xms256m -Xmx256m`.
The Foster compilers use Cargo's optimized test profile; native programs use the
ordinary optimized Cranelift `speed` configuration and production mimalloc.
Builds, tests, allocation instrumentation, and profiling are outside normal timing.

The working tree is based on `4c3064af55deceb5b1c1bdb60dbf751af71b2360` with
the earlier optimizations and this extension. The raw data records dirty status,
a 539-file compiler/runtime/library snapshot, and the separately recorded manual
census source hash. Taker remains at `b41699487bc707fed75f981933de13b48f8d08d7`.

Before compiler SHA-256:
`dfd66e9a936941aad4f729b89a99e41a367b3d1067eb4ee1e0f0c4142ad69294`.
After compiler SHA-256:
`31eb1e13986c7b242dac942bc387266de1df4feb94fcf08434fd99a38785725c`.
After native object SHA-256:
`27be81db17815acb4c18772f2f29719938f29e806b3fee6ad7ae26e0213bde48`.

The diagnostic and timed `.text` match exactly:
`06862b5bc61305d7a4dc0195b8e32afb68fcde8ba0daadde25e8867acdc94e65`,
967,168 bytes at RVA 4,096. The before `.text` is 741,888 bytes; private regional
bodies increase code size by approximately 30%. Stack and code-size budgets are
tradeoffs of this first extension, alongside retaining the managed representation.

See the [experiment instructions](../experiments/call-regions/README.md) for the
split build/timing harness, capture wrapper, exact-code relinker, source mapper,
sampler, and census. Local executables, maps, and logs are retained under ignored
`target/research/taker-call-regions-2026-11-10`.
