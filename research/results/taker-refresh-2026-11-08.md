# Native Foster versus Java Taker: fresh comparison and diagnostics

Measured 2026-11-08 on Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor.
Current Foster revision: `e1036ac697ab23145d51b529bbc7df0ce3aa9680`, following the
CallPlan and shared graph-publication refactors. The release compiler and matching
library were rebuilt from this revision. Rust 1.98.1, LLVM 22.1.8, Cranelift 0.134.3.
Java is pinned to Oracle HotSpot 21+35-LTS-2513, matching the previous comparisons;
these results describe that JVM rather than the separately installed JDK 26.

## Runtime comparison

Median microseconds per parse, lower is better. “Native/Java” is the time ratio;
the last column is the range of seven native process medians.

| Workload | Native Foster, µs | Java, µs | Native/Java | Native process range, µs |
| --- | ---: | ---: | ---: | ---: |
| Literal, 16 characters | 12.107 | 0.02351 | 514.9× | 11.953–12.305 |
| Integer, 9 digits | 18.777 | 0.05102 | 368.0× | 18.110–19.037 |
| Scan, 256 characters | 925.638 | 0.57756 | 1602.7× | 899.715–965.987 |
| Trimmed integer | 31.389 | 0.10807 | 290.5× | 30.512–32.848 |

Seven fresh sequential processes per backend each run five measured batches per
workload. Backend order reverses between process pairs. The reported statistic is
the median of process medians. Java receives two seconds of JIT warmup per workload
and uses `-Xms256m -Xmx256m`; both implementations calibrate batches to at least
100 ms, and Foster runs two additional warmup batches. All **280 measured batches**
passed exact expected checksums. Compilation, startup, parser construction,
validation, and output are outside the measured batches; parsing and checksum
accumulation are inside. Builds, tests, and profilers were inactive during timing.

The fixed inputs are ASCII, complete input consumption is required, scan predicates
match, and the Foster string-result checksum uses constant-time `byte_length()` to
match Java's constant-time result length. This is the established corrected workload,
not a benchmark of arbitrary Unicode or malformed input.

Compared with the previous inactive-cancellation report, literal time is essentially
unchanged (+0.1%), integer time is +1.2%, scan time is 15.6% lower, and trimmed integer
time is 17.9% lower. Those are **historical, unpaired observations**, not speedups
attributable to the recent refactors. Java timings also changed between sessions.

## Native diagnostics

Seven separately profiled native processes yielded **2,076 main-thread instruction-
pointer self samples**, with zero context-read failures. All 140 emitted profile
batches passed checksum validation. The 118 generated body IDs exactly match the
source-name mapping prepared using the matching release Foster library.

| Native sample group | Samples | Self share |
| --- | ---: | ---: |
| Execution control | 540 | 26.0% |
| Named heap machinery | 511 | 24.6% |
| StringCursor bodies | 241 | 11.6% |
| Grapheme segmentation | 73 | 3.5% |
| Checked reference loads | 28 | 1.3% |
| Other Foster bodies | 263 | 12.7% |
| Other named runtime | 121 | 5.8% |
| Unresolved | 299 | 14.4% |

The largest individual named symbol remains `foster_rt_v5_cancellation_point_in`
(21.1%), followed by `RtlFreeHeap` (9.8%), cached failure reads (4.5%), and
`RtlSizeHeap` (4.1%). `grapheme_end` accounts for 3.5%; `StringCursor.next_scalar`
and `StringCursor.next` contribute 2.5% and 2.4%. The out-of-line full
`FosterContext::poll` body has zero samples: the inactive fast path remains in use.
The cached helper's self share includes its guard/status work.

Generated Foster `.text` is **349,721 bytes**, the same size as the retained
inactive-cancellation object. Runtime-helper relocation counts also match:
855 cached cancellation polls, 1,023 cached failure reads, 170 context getter
references, 190 allocation references, 550 deallocation references, and 374 checked
reference-load references. These are static relocation counts, not dynamic call or
allocation counts. The objects have different text hashes; identical size and helper
counts do not establish identical machine code. All three runtime source hashes and
all 51 application input hashes match the preceding comparison.

Source inspection still identifies repeated cursor work in
[`chars.fos`](../../../taker_foster/src/chars.fos): `scan` calls `matching_prefix`,
computes `text.length` for the minimum check, computes it again for `skip`, and then
`skip` traverses the prefix again. `matching_prefix` already has an advanced cursor
and checkpoint. [`reader`, `current_char`, and `skip`](../../../taker_foster/src/taker.fos)
also reconstruct readers. This makes reusing cursor/checkpoint progress a concrete
library experiment. Any change must retain character/grapheme count and origin
contracts; replacing those counts with byte counts indiscriminately would change
semantics. No library or runtime optimization was made in this investigation.

These profiles aggregate setup, warmup, and all four adaptive workloads. They are
self samples, not inclusive call costs or per-workload attribution. The requested
1 ms sampling interval delivers roughly 64 Hz on this machine. Linker-map ranges
resolve generated bodies; DbgHelp resolves available external symbols. Generated
code lacks Windows unwind metadata, so no deeper native stacks are inferred. The
14.4% unresolved share remains unassigned. Sample shares and instrumented process
CPU times are not throughput comparisons.

## Java diagnostics

Separate Java runs captured JFR/GC evidence and JIT compilation/inlining logs using
the same classes and heap configuration. JFR recorded **562 main-thread execution
samples**, 2,630 allocation-sample events across threads, and 112 G1 collections.
The recorded GC pauses total **81.17 ms**, with a maximum of **3.50 ms**. These
statistics include warmup and belong to the instrumented run, not the timing run.

JFR attributes 49.8% of main-thread execution samples to `String.charAt`, 23.5% to
`Numeric.lambda$longDigits$3`, 9.4% to `String.length`, and 7.3% to
`Lexical.skipCharacterWhitespace`. JIT inlining is directly visible for
`Taker.apply`, `Taker.parse`, `Inputs.of`, input `current`/`next`/`skip`/`isEof`,
`Match` constructors and `matches`, and lexical parser bodies. Java's sample frames
include inlined methods; its percentages use a different sampling and attribution
mechanism from native instruction-pointer sampling.

Allocation samples include `PlainCharSequenceInput`, `Match`, boxed `Long`, byte
arrays, and numeric parser lambdas. The JSON retains sampled byte weights by class;
these are statistical estimates over adaptive workloads, not exact allocation
counts or bytes per parse. The inlining evidence supports investigating how much
call/temporary-object work Foster retains, without assuming Java has eliminated all
allocations. Heap traffic and cursor traversal remain substantial native targets
alongside execution-control overhead; the captures do not measure the speedup of
any proposed change.

## Artifacts and reproduction

The standalone `../taker_foster/target/taker-native.exe` was rebuilt with the current
compiler and printed `[12, -3, 45]` followed by its zero result. Existing changes in
Foster Taker's `src/main.fos` and `src/taker.fos` were preserved. Foster Taker revision
is `cdf6b9682b2d39eef1453e2a933068408267a966`; Java Taker is clean at
`f83dc3c349303bacad9edf5d19254c4424623e69`.

[Supporting JSON](taker-refresh-2026-11-08.json) retains every uninstrumented timing
batch, process spread, source/runtime/compiler/executable hashes, object helper
references, compiler phase reports, native symbol mapping and self counts, and
summaries and hashes of Java diagnostics. Compiler phase reports came from a
separate instrumented diagnostic build and are not compiler-performance A/B data.
Compiler SHA-256: `251a58729a6cc26ac1b23d391a7e2f508cdd5884bfb918047c034dd0bfd350f9`.

Frozen compiler, raw process logs, native executable/object/linker map, seven IP
captures, Java JFR recording, GC log, event export, JIT inlining log, and local
analysis/symbol-mapping tools are retained under ignored
`target/research/taker-refresh-2026-11-08/`. Bulk profiler exports and binaries are
not checked into research results.

```powershell
cargo build --release --bin foster --lib
$env:PATH = 'C:/Program Files/Java/jdk-21/bin;' + $env:PATH
$env:FOSTER_NATIVE_CACHE_DIR = 'C:/Users/jason/git/foster/target/research/taker-frame-context/runtime-cache'
node benchmarks/harnesses/taker_runtime.cjs --native-only --forks 7 --compiler target/release/foster.exe --output target/research/taker-refresh-2026-11-08-reproduction/run
```

Use the [Windows profiling instructions](../../tools/profiling/README.md) to build
the separate mapped executable and matching symbol mapper. After timing, run the
native sampler seven times. Java diagnostics were captured in separate processes:

```text
java -Xms256m -Xmx256m -XX:StartFlightRecording=filename=java.jfr,settings=profile,dumponexit=true -Xlog:gc*:file=java-gc.log -cp CLASSES TakerSpeed
jfr summary java.jfr
jfr print --json --events jdk.ExecutionSample,jdk.ObjectAllocationSample,jdk.GarbageCollection,jdk.GCPhasePause java.jfr
java -Xms256m -Xmx256m -XX:+UnlockDiagnosticVMOptions -XX:+PrintCompilation -XX:+PrintInlining -cp CLASSES TakerSpeed
```
