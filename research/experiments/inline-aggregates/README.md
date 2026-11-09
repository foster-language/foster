# Local inline aggregate storage

`main.fos` compares a locally read parent/child record pair, a borrowed-consumer
fallback, and a scalar loop. Inputs vary over eight values; each eight-iteration
group sums to 344. Calibration starts at eight and doubles, so every checksum is
43 times the iteration count. Timing uses `ContinuousClock`, at least 100 ms of
calibration, two warmups, and five measured batches. The borrowed inspector has
a loop to retain its call and ensure that case exercises the boxed fallback.

Save the pre-change compiler as `target/research/inline-aggregates/before-compiler.exe`
and the changed release compiler as `compiler.exe` in that directory. Compile the
shared `../actor-regression/rustc_capture.rs` wrapper into
`target/research/inline-aggregates/rustc-capture.exe` with the installed Rust compiler.
It captures objects and Rust entry sources; actor mode wraps the scalar Taker
entry in one coroutine with one worker. No timing counters or allocator overrides
are injected.

From the repository root:

```powershell
node research/experiments/inline-aggregates/benchmark.cjs --build
# Finish all builds and correctness tests before timing.
node research/experiments/inline-aggregates/benchmark.cjs --run
node research/experiments/inline-aggregates/analyze.cjs
```

Each variant/workload is built twice independently; object hashes must match
within each variant. Runtime archives must match across all variants, and entry
sources must match within each workload. The first build is timed in five fresh
process forks per variant, alternating execution order. Summaries are medians of
process medians. All 550 measured batches validate their checksum. The unchanged
Taker library and ordinary/actor workloads are controls; Java is not remeasured.

Binaries, objects, build metadata, IR, and logs remain under ignored
`target/research/inline-aggregates`. The retained JSON records source/compiler/
object/entry/archive hashes, raw timings, machine details, and passing test names.
