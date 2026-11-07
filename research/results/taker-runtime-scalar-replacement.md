# Taker: current native Foster versus Java

Measured 2026-11-07 on AMD Ryzen 5 4500 6-Core Processor, Windows x64 10.0.26300.
The release Foster compiler was rebuilt from the current working tree, including
method inlining and scalar replacement across control flow. Java is Oracle HotSpot
21+35-LTS-2513, compiled with `javac --release 21` and run with `-Xms256m -Xmx256m`.

The standalone Foster Taker application was rebuilt to
`../taker_foster/target/taker-native.exe` and successfully printed `[12, -3, 45]`, followed
by its result `0`. The measurements below use separately compiled benchmark consumers.

## Parse latency

All values are microseconds per parse. Ratios use unrounded measurements.

| Workload | Java | Native before scalar replacement | Native current | Current native / Java |
| --- | ---: | ---: | ---: | ---: |
| Match a 16-character literal | 0.023536 | 198.409 | 194.655 | 8271x |
| Parse a 9-digit signed long | 0.049624 | 56.192 | 55.710 | 1123x |
| Scan 256 ASCII letters | 0.570128 | 8479.994 | 8499.688 | 14908x |
| Parse an integer with whitespace | 0.105363 | 86.699 | 86.757 | 823x |

Java remains much faster on these four fixed-input microbenchmarks. Current native
latency changes relative to the pre-scalar-replacement compiler are -1.89%, -0.86%,
+0.23%, and +0.07%, respectively. Every before/after native process range overlaps;
this run does not establish a meaningful Taker speedup from the two scalar-replacement
passes. Both native benchmark executables are 1,113,088 bytes.

| Workload | Java process-median range (us) | Native before range (us) | Native current range (us) |
| --- | ---: | ---: | ---: |
| Literal | 0.022965–0.023671 | 197.539–200.925 | 193.512–198.217 |
| Integer | 0.049496–0.078278 | 55.342–57.530 | 54.604–56.323 |
| Scan | 0.569922–0.580177 | 8374.563–8685.675 | 8402.850–8645.744 |
| Whitespace and integer | 0.102054–0.120545 | 86.163–88.518 | 85.044–90.579 |

These ranges are observed process medians, not confidence intervals. The Java integer
and whitespace workloads have noticeable process variation. This is a custom harness,
not JMH; JVM inlining, JIT compilation, and escape analysis remain enabled.

## What this says about the current optimization

The [temporary-record](record-scalar-replacement.md) and
[control-flow](record-cfg-scalar-replacement.md) microbenchmarks exercise complete,
non-generic records containing only primitive fields. Taker's central structures are
outside that scope: `Input` owns a `String` and `List<Frame>`, `Matched<A>` is generic,
and `ParseResult<A>` is an enum. The standard library's `StringCursor` owns `Bytes`.
Parsers also call through `Taker<A>` callable values and return results across calls.

Source inspection therefore gives a plausible explanation for the limited benefit:
these managed/generic records and parser-call boundaries are retained by the current
pass. The literal implementation also performs per-character string/byte conversions,
and scanning uses the managed UTF-8 cursor and text-span decoding. Timing alone does
not establish their individual costs. This run contains no allocation census or CPU
profile; those paths are candidates for subsequent profiling.

The [September native comparison](taker-runtime-native.md) used older compiler and
library sources. Its absolute timings differ substantially. Comparing that report
with this one cannot isolate a compiler regression or library change. The controlled
compiler comparison here recompiles the same current Taker sources with both frozen
compilers.

## Sources and validation

- Before compiler: `c4931b59cf25374662243518a256f95d9bfeac64`, already including
  borrowed-method inlining, before either scalar-replacement pass.
- Current compiler: base `b1c2a17f9abdbb5cbc4d31de310394ef51bb8211` plus the working-tree
  CFG escape-analysis/scalar-replacement changes; Rust 1.98.1 (48a229cea),
  x86_64-pc-windows-msvc, LLVM 22.1.8, Cranelift 0.134.3.
- Foster Taker: `cdf6b9682b2d39eef1453e2a933068408267a966` with the existing modified
  `src/main.fos` and `src/taker.fos`. Those files were preserved.
- Java Taker: clean checkout `f83dc3c349303bacad9edf5d19254c4424623e69`.
- Both libraries are compiled from source. The same current Foster dependency and
  benchmark input files are used for both native builds. All 51 recorded input-source
  hashes were checked again after measurement and remained unchanged.
- All 180 measured batch checksums passed: three processes, four workloads, five
  measured batches, and three backends. The current Foster consumer also passed
  source checking; the rebuilt standalone native application ran successfully.

Compiler SHA-256 values:

- Before: `4416a65988279f6fdc64e45629d1de6e0fb793378c2938458f3610326b3ddd2a`
- Current: `4c87d3332bf6b9315c79e9ba30778aff88039ddb750dcaba8fb6feb12097d277`

## Method and reproduction

Each backend runs in three fresh sequential processes, reversing backend order on
alternate repetitions. Each process contributes five batches per workload. Reported
values are the median of the three process medians. Java receives two seconds of
JIT warmup per workload; both implementations calibrate batches to at least 100 ms.
Foster performs two additional untimed batches after calibration.

The internal monotonic timings exclude startup, compiler work, parser construction,
output, and checksum validation. Parser instances and identical ASCII inputs are
reused, and every iteration requires full-input consumption through `parseAll` or
`parse_all`. The scan predicate is the same explicit `a`–`z` comparison. Workloads
cover successful fixed inputs, not changing inputs, backtracking failures, large
grammars, or application-wide throughput. All compiler and workload builds finished
before measurement; no builds or tests ran concurrently with the measured processes.

```text
cargo build --release --bin foster
node benchmarks/harnesses/taker_runtime.cjs --native-only --compiler target/release/foster.exe --before-compiler BEFORE_COMPILER --output target/research/taker-current/run
```

`--native-only` selects Java and native Foster, requiring native compilation to succeed.
`--before-compiler` adds the second native build; omit it for a current Java/native
comparison. `--compiler` and `--output` select the current compiler and output directory.
The default invocation still includes the VM and records native compilation failures.

Generated consumers, Java classes, compiler snapshots, build logs, runtime logs, and
executables remain under ignored `target/research/taker-current/`. The runtime cache
was `target/research/taker-current/runtime-cache`. The recorded build durations are
single observations with different cache warmth, not a controlled compilation-speed
comparison.

[Raw results](taker-runtime-scalar-replacement.json) include every sample, process
medians, source hashes, compiler and executable hashes, toolchain details, and library
revisions. The harness independently checks all emitted checksum rows.
