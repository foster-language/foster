# Final compiler uniqueness comparison

Measured November 26, 2026 on Windows x64 (10.0.26300), AMD Ryzen 5 4500
6-Core Processor, Rust 1.98.1 and Node 24.18.0.
[Raw samples and source/compiler fingerprints](uniqueness-final-2026-11-26.json)
accompany this report. The final compiler includes the uniqueness optimization
and the subsequent [storage-hint and SSA availability fixes](uniqueness-validation-2026-11-26.md).

## Baseline and method

The preserved baseline driver is unchanged: its SHA-256 matches the
[original measurement](uniqueness-2026-11-26.json),
`a971e92637866f02fe312cd9cbaf39b4a203da81272e3a5639af4b360dca7ba8`.
It includes the working tree's preexisting native changes. The baseline source
archive and initial patch remain preserved under `target/research/uniqueness/`.
The new final driver has SHA-256
`3e5f648f9b0ea2459a98e73785938d4c27301c719bdb6c385968857696f1ad99`.
Both use the same unchanged driver source and optimized native-build API.

Built the final libraries with `cargo build --release -p foster-compiler`, then
linked `tools/profiling/uniqueness_compiler.rs` using `rustc --edition=2024 -O`.
After all Rust builds and tests stopped, ran the existing harness three times:

```text
node benchmarks/harnesses/uniqueness.cjs target/research/uniqueness/before.exe target/research/uniqueness/after-final.exe target/research/uniqueness/final-paired/run-N
```

Each batch alternates three build pairs and nine execution pairs, with untimed
build/cache warmup and two execution warmups per executable. Every result is
checked. The summary pools nine build and 27 execution samples per variant per
workload. Workloads use two million iterations and have the same source hashes
as the original comparison. Each batch builds every artifact before timing
execution; no builds or tests overlap runtime timing.

## Runtime

Times include process startup, execution, printing and cleanup. Negative time
changes mean less runtime. All values below are pooled medians.

| Workload | Baseline ms | Final ms | Runtime change | Speedup |
| --- | ---: | ---: | ---: | ---: |
| Fresh managed record | 205.221 | 195.659 | -4.66% | 1.049x |
| Returned managed record | 208.166 | 188.870 | -9.27% | 1.102x |
| Reused record control | 17.730 | 17.831 | +0.57% | 0.994x |
| Scalar control | 17.137 | 17.202 | +0.38% | 0.996x |

The positive workloads improved in all three batches. Fresh-record samples
ranged from 203.476–209.728 ms before and 194.225–198.614 ms after; returned-record
samples ranged from 206.430–211.512 ms before and 186.957–194.639 ms after.
Neither positive workload's ranges overlap. Both controls' ranges overlap.

## Compile-time impact

These are end-to-end Foster build timings with a warm native-runtime cache and
a fresh compiler process per sample. They include driver startup, checking,
optimization, native emission and linking. They exclude Rust compiler rebuilds,
CLI/project resolution and cold runtime-cache compilation.

| Workload | Baseline build ms | Final build ms | Time change | Executable bytes before → final |
| --- | ---: | ---: | ---: | ---: |
| Fresh managed record | 486.404 | 475.274 | -2.29% | 764416 → 762880 |
| Returned managed record | 478.570 | 477.557 | -0.21% | 764416 → 763904 |
| Reused record control | 480.522 | 482.343 | +0.38% | 761344 → 761344 |
| Scalar control | 486.640 | 482.095 | -0.93% | 761344 → 761344 |

All build-time ranges overlap. No material compile-time penalty was observed;
the small differences do not establish a general compiler-throughput improvement.
The measurements compare the complete final compiler with the preserved baseline,
so they do not isolate uniqueness analysis cost from the storage-hint and SSA fixes.

These are four microbenchmarks on one host, not an application-wide speedup.
The runtime results primarily exercise copy-on-write check elimination; they do
not independently measure the retain/release pair pass's contribution. No
allocation reduction is claimed. Earlier measurements are retained unchanged.
