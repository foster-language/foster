# Native Taker: reuse the context across polls

Measured 2026-11-07 on Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor.
Release Foster compilers use Rust 1.98.1 (48a229cea), LLVM 22.1.8 and Cranelift
0.134.3. Java is Oracle HotSpot 21+35-LTS-2513, compiled with `javac --release 21`
and run with `-Xms256m -Xmx256m`.

## Change

The [previous optimization](taker-native-context-profile.md) consolidated execution
state into one boxed context, but each cancellation poll still resolved that context
through May. Generated native functions now borrow the context once per invocation
and reuse it across cancellation polls and post-call failure checks.

The completed machine control-flow graph determines whether any reachable path can
use the context more than once. Exclusive branches do not add their counts together;
a repeated loop poll does justify caching. Acquisition moves to a common dominator
outside cycles, allowing an outer guard to skip it. A function with at most one use
keeps the direct helper, which resolves the context internally once. Functions with
no uses acquire nothing. The analysis conservatively includes possible zero-trip loops.

The opaque handle now refers to the whole context, and a new internal
`foster_rt_v5_cancellation_point_in` helper accepts it. Both cached failure reads and
polls use the same handle. No Foster signature changes. The context remains owned by
the invoking thread or coroutine, with a stable boxed address across local-map growth,
suspension, and worker migration. It never enters another actor, a Foster value, or
scheduler-worker TLS. No field borrow spans a yield or reentrant embedding callback.
Cancellation behavior, first-failure preservation, cleanup suppression, and the
1024-poll actor scheduling budget are unchanged.

## Uninstrumented comparison

Median microseconds per parse; lower is better. Both native variants compile the
same current application and library inputs with normal optimization enabled.

| Workload | Native before | Native after | Speedup | Time reduction | Java | After / Java |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Literal, 16 characters | 93.920 | 53.958 | 1.74× | 42.5% | 0.02310 | 2336× |
| Integer, 9 digits | 32.169 | 24.049 | 1.34× | 25.2% | 0.04846 | 496× |
| Scan, 256 characters | 3814.747 | 2073.667 | 1.84× | 45.6% | 0.57089 | 3632× |
| Trimmed integer | 50.446 | 39.293 | 1.28× | 22.1% | 0.11706 | 336× |

Three fresh processes per backend each run five measured batches per workload;
the table uses the median of process medians. Backend order reverses between forks.
Java gets two seconds of JIT warmup per workload. Both implementations calibrate
batches to at least 100 ms; Foster runs two additional warmup batches. Internal
monotonic timings exclude compilation, startup, parser construction, output, and
checksum validation. All 180 measured batches passed their expected checksums.
Every iteration requires complete input consumption; scanning uses matching ASCII
predicates. This measures these fixed successful parser workloads, not general
language performance. Java remains substantially faster.

All builds and correctness tests ended before timing: the profiling-hook validation
finished at 18:13:29 local time, and the timing harness began measurements after
its final build at 18:13:39. No builds, tests, or samplers ran during timing.
The separate sampling runs followed the timing comparison.

## Profile and generated-code checks

Three fresh, sequential processes per variant were sampled, alternating before and
after. Windows AMD64 main-thread instruction pointers are resolved using linker-map
function ranges and local DbgHelp symbols. No inferred stacks are used because the
generated Foster object lacks Windows unwind metadata. The requested 1 ms interval
produced roughly 64 samples/second. All six captures had zero context-read failures
and all 120 emitted batch checksums passed.

Execution-control/context-lookup code accounts for **619/963 self samples (64.3%)
before**, versus **399/899 (44.4%) after**. The classification includes cancellation
and failure helpers, `FosterContext`, and May/generator context discovery. These
aggregate proportions span all four workloads; they are not per-workload breakdowns
or throughput measurements. Adaptive calibration executes different iteration counts
on faster code. Frequent poll bodies and acquisition in frequently invoked functions
remain meaningful costs alongside generated parser code and heap activity.

Static `.text` relocation counts in separately linked diagnostic objects confirm
unchanged poll placement: 881 direct poll references before become 871 cached and
10 direct references after. Failure-status references remain 905 total: 826 cached
plus 79 direct before, 853 cached plus 52 direct after. Context-getter references
increase from 86 to 108 because functions can now share a context across a poll and
a failure check. Each selected getter executes at most once per invocation. These
are static call-site counts, not dynamic lookup counts. Allocation/deallocation
references remain 190/550.

## Validation and identities

- All 94 enabled native compiler/runtime tests pass. The loop regression verifies
  exactly one getter, zero direct polls, and at least 1,000 polls in both optimization
  modes. CFG tests cover sequential, exclusive, guarded, loop, irreducible, dead,
  and mixed poll/failure uses with the correct fallback helper.
- All 12 runtime and 51 bytecode tests pass. Runtime tests exercise cached polling
  across actor yields, cancellation during cleanup, isolated actor failures, and
  reentrant embedding probes; existing tests cover local-map growth.
- Both C callback and both agent-documentation tests pass. Rust formatting and
  whitespace checks pass. The ignored runtime profiler was also explicitly run:
  all nine workloads and three diagnostic variants passed; its timings are excluded
  from this comparison.
- The sibling Foster Taker native executable was rebuilt and printed `[12, -3, 45]`
  followed by `0`. Its existing modified sources were preserved.
- All 51 application-source hashes were checked again after timing and sampling.
  Foster Taker is based on `cdf6b9682b2d39eef1453e2a933068408267a966` with existing
  changes in `src/main.fos` and `src/taker.fos`; Java Taker is clean at
  `f83dc3c349303bacad9edf5d19254c4424623e69`.

Baseline compiler revision: `70cac84801775386c12522490ff3318c254b5994`, including
the earlier single-context-per-poll change. The after compiler adds this invocation
caching patch to that revision.

- Before compiler SHA-256: `5cb7c9b0231c10f296b4d61eefc5a66cd0490c9c0bd635843a5fd85ac8d7bafd`
- After compiler SHA-256: `3b9e6a610bde652fa6f02717b62cfc3788ec018bb252aeaa9aae7706abf1c95d`

[Timing samples and identities](taker-frame-context.json) retain every measured
batch, process median, source hash, and executable hash.
[Profile counts and object references](taker-frame-context-samples.json) retain
symbol counts, classification, capture metadata, and helper relocation counts.
Frozen compilers, raw captures, maps, objects, logs, and the local runtime cache stay
under ignored `target/research/taker-frame-context/`.

Reproduce timings with `node benchmarks/harnesses/taker_runtime.cjs --native-only
--compiler AFTER_COMPILER --before-compiler BEFORE_COMPILER --output DIRECTORY`.
See the [Windows sampler instructions](../../tools/profiling/README.md) for separate
diagnostic builds and profiling. Never run sampling concurrently with timing.
