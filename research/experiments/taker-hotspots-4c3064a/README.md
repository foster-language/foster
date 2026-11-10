# Current Taker hotspots

The diagnostic uses the captured entry source, native object, and exact runtime
archive from `target/research/taker-java-4c3064a`, without rebuilding the runtime.
`relink.cjs` adds a linker map and verifies that the linked `.text` bytes, size,
and RVA exactly match the throughput executable. It writes diagnostic artifacts
under ignored `target/research/taker-hotspots-4c3064a`.

1. Run `node research/experiments/taker-hotspots-4c3064a/relink.cjs`.
2. Build `tools/profiling/native_symbols.rs` against the matching release
   `libfoster` and dependencies, following `tools/profiling/README.md`. Run it
   on `target/research/taker-java-4c3064a/consumer`, retaining its TSV output as
   `target/research/taker-hotspots-4c3064a/symbols.tsv`.
3. Run `benchmarks/harnesses/native_sample.ps1` seven times against the diagnostic
   `benchmark.exe` and `native.map`, producing `profile-0.json` through
   `profile-6.json`. Finish all builds before profiling.
4. Run `node research/experiments/taker-hotspots-4c3064a/analyze.cjs`.

The analyzer requires successful target exits, zero context-read failures,
140 passing profile batch checksums, an exact match between linker-map body IDs
and source symbols, identical diagnostic/timing machine code, and no unresolved
samples. It retains all instruction pointers and self-sample histograms.

Sampling covers the main thread throughout setup, calibration, warmup, and all
four workloads. Requested intervals are 1 ms; Windows delivers about 64 Hz here.
This is self sampling, not stack unwinding or per-workload/inclusive attribution.
Profiler wall/CPU times are excluded from throughput comparisons.
