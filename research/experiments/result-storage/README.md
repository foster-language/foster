# Fresh owned result storage

`main.fos` compares a directly read fresh record, a borrowed-record fallback,
and a scalar loop. The constructor and borrowing helper contain loops to keep
their calls present. Timing uses `ContinuousClock`, calibration to at least
100 ms, two warmups, and five measured batches, with checksum 42 per iteration.

Save the pre-change compiler as `target/research/result-storage/before-compiler.exe`
and the changed compiler as `compiler.exe` in that directory. Compile the shared
capture wrapper from `../actor-regression/rustc_capture.rs` into
`target/research/result-storage/rustc-capture.exe` using the installed Rust compiler.
The wrapper captures objects and entry sources and optionally wraps Taker in one
coroutine with one worker; it does not inject allocation counters or change the allocator.

Run from the repository root:

```powershell
node research/experiments/result-storage/benchmark.cjs --build
# Finish all builds and correctness tests before this step.
node research/experiments/result-storage/benchmark.cjs --run
```

Builds include two independent objects per variant for the microbenchmark and
ordinary/actor Taker. Their hashes must agree within each variant/workload, and
all runtime archive hashes must match. Entry source hashes must match between
variants within each workload. The first build is timed in five fresh process
forks per variant, alternating order. Summaries use the median of process medians.
This produces 550 checked measured batches. The Taker source and sibling library
are unchanged. Java is not remeasured.

Objects, executables, logs, and build metadata remain under ignored
`target/research/result-storage`. The retained JSON includes raw measured batches,
process medians, compiler/source/archive hashes, and machine details. Build hashes
establish provenance; this is not a compile-time benchmark.
