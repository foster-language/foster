# Native Taker: bounded cancellation-poll coalescing

Measured 2026-11-07 on Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor.
Release Foster compilers use Rust 1.98.1 (48a229cea), LLVM 22.1.8, and Cranelift
0.134.3. Java is Oracle HotSpot 21+35-LTS-2513, compiled with `javac --release 21`
and run with `-Xms256m -Xmx256m`.

## Change and progress guarantees

Optimized native preparation now analyzes the legalized control-flow graph after
existing native cleanup. It retains function-entry polls and every DFS back-edge
target's poll, including irreducible loop targets. Cutting incoming dependencies at
these retained polls yields an acyclic graph for maximum-distance analysis. The
pass removes another block-entry poll only if every incoming route remains within
64 native IR scalar instructions, including terminators. Exclusive incoming paths
take their maximum distance; they are neither added together nor replaced by the
shortest path. Long acyclic routes receive intermediate polls.

The whitelist covers scalar constants, moves, arithmetic, and comparisons. Calls,
allocations, ownership operations, managed operands and edge rebinding, dispatch,
host operations, and future waits remain conservative barriers. Their original
entry poll and the next available poll are retained. Existing large basic blocks
are not subdivided. The 64-step limit bounds newly combined scalar regions, not
machine instructions or arbitrary host-operation latency. This deliberately
avoids assuming that a callee will poll or that a managed operation has bounded cost.

Every retained poll uses its original ownership safe point. Removed results become
unused SSA seeds; source spans remain with their instructions, and failure-cleanup
indices are shifted with them. Runtime polling and the shared 1024-poll actor
scheduling budget are unchanged. Fewer polls can change the work between yields,
but entry checks, polling cycles, and bounded scalar regions retain cooperative
progress. Unoptimized compilation keeps the original polling. There is no new
runtime ABI, cancellation bypass, or wall-clock guarantee for host calls.

## Results

Median microseconds per parse; lower is better.

| Workload | Native before | Native after | Time reduction | Java |
| --- | ---: | ---: | ---: | ---: |
| Literal, 16 characters | 55.320 | 54.067 | 2.3% | 0.02332 |
| Integer, 9 digits | 24.670 | 24.180 | 2.0% | 0.05052 |
| Scan, 256 characters | 2114.197 | 2097.950 | 0.8% | 0.57406 |
| Trimmed integer | 39.535 | 38.318 | 3.1% | 0.10759 |

The measured differences are modest relative to process variation. They do not
establish a decisive throughput improvement, and Java remains substantially faster.
For transparency, native process-median ranges in microseconds were:

| Workload | Before range | After range |
| --- | ---: | ---: |
| Literal | 54.489–70.815 | 53.290–58.272 |
| Integer | 24.386–34.557 | 23.711–26.070 |
| Scan | 2077.177–2235.545 | 2060.056–2111.591 |
| Trimmed integer | 39.138–42.828 | 37.885–40.377 |

The primary comparison uses seven fresh processes per backend and five measured
batches per workload in each process, reporting medians of process medians. A first
attempt overlapping documentation tests was discarded. A clean three-process run
showed only roughly 1–3% differences with overlapping ranges, motivating the longer
run. Its summaries are also retained in the supporting JSON. No builds, tests, or
samplers ran during the primary timing run.
All 420 primary measured batches passed their expected checksums.

Java receives two seconds of JIT warmup per workload. Both implementations calibrate
batches to at least 100 ms; Foster runs two extra warmup batches. Backend order
reverses between process repetitions. Internal monotonic clocks exclude compilation,
startup, parser construction, output, and checksum validation. Inputs require full
consumption; scanning uses matching explicit ASCII predicates. Both native compilers
use normal optimization and the same current application and library sources.

## Generated-code evidence

The same Taker workload has **881 poll call sites before and 855 after**, a 2.95%
static reduction. Cached/direct poll references change from 871/10 to 842/13.
Context-getter references drop from 108 to 105 because three functions now have only
one context use and select the direct helper. Failure-status references remain
853 cached plus 52 direct. Allocation/deallocation references remain 190/550.
These are `.text` relocation counts in separate diagnostic objects, not dynamic
polling or allocation censuses. The before object is retained from the preceding
context-reuse investigation; compiler identity and all application hashes match.

This pass is intentionally narrow. It can substantially reduce polling through
scalar branch regions while leaving most of Taker's managed parser operations and
function-entry checks intact. Static site counts alone cannot predict throughput.

## Validation and identities

- The full native suite passes: 103 enabled tests, one existing profiling test
  ignored. All nine poll-analysis tests also pass, including two added after that
  full run, for 105 distinct enabled native tests checked.
- Unit cases cover diamonds, maximum-distance joins, long paths, large existing
  blocks, self loops, nested loops, irreducible cycles, unreachable code, missing
  header polls, managed comparisons, edge rebinding, and cleanup/span alignment.
  Independent path enumeration on all 343 three-block graph shapes checks bounded
  reachable routes and the absence of poll-free reachable cycles.
- A generated branch-heavy infinite loop runs beside a newly awakened actor on
  one scheduler worker. Both optimization modes prove a scheduling-budget yield,
  peer completion, shutdown error delivery, and actual generated-loop return
  within a two-second post-publication deadline. The strengthened physical-return
  assertion was rerun separately and passes in both modes. A 20-second watchdog
  bounds deadlock failures.
- A generated finite branch loop matches its VM result, retains at least one poll
  per iteration, and executes less than half the unoptimized poll count. Existing
  failure-injection tests still verify one status query per poll and live-owner
  reclamation on cancellation.
- Both agent-documentation tests, Rust formatting, JavaScript syntax, and whitespace
  checks pass. The seven-process benchmark exercises the harness's new `--forks N`
  option; the default remains three, and summary calculation uses the selected count.

Baseline revision: `2d8f8e4434f8a4f4253e7da8b60e986b8a3bcf21`, already including
invocation-local context reuse. The after compiler adds this CFG polling pass.

- Before compiler SHA-256: `3b9e6a610bde652fa6f02717b62cfc3788ec018bb252aeaa9aae7706abf1c95d`
- After compiler SHA-256: `b414389411a5d44cbc386b61a97460befefb942db4f785048af487d28e84cebe`

Foster Taker remains based on `cdf6b9682b2d39eef1453e2a933068408267a966`, with its
existing modifications to `src/main.fos` and `src/taker.fos` preserved. Java Taker is
clean at `f83dc3c349303bacad9edf5d19254c4424623e69`. All 51 application-source hashes
match the previous investigation and were checked again after measurement. Runtime
source hashes also match the baseline.

[Raw timing samples and object references](taker-poll-placement.json) retain source,
compiler, executable, and harness hashes, every primary timing batch, process medians,
and initial clean-run summaries. Frozen compilers, diagnostic objects/maps, logs, and
discarded or preliminary runs stay under ignored `target/research/taker-poll-placement/`.

Reproduce the primary comparison:

```text
node benchmarks/harnesses/taker_runtime.cjs --native-only --forks 7 --compiler AFTER_COMPILER --before-compiler BEFORE_COMPILER --output DIRECTORY
```

The runtime cache used for linking is workspace-local at
`target/research/taker-frame-context/runtime-cache`. Diagnostic builds use the
[Windows map wrapper](../../tools/profiling/README.md) separately from timed builds.
