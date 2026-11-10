# Managed caller-provided result storage

Run from the Foster root with the release compiler snapshots retained under
`target/research/managed-result-storage`. The timing harness builds the unchanged
Taker consumer against both compilers and Java 21, then rotates the three backends
through every order position. Use nine forks for three complete rotations.

Build all variants before measuring. Put Java 21 on `PATH`, set `RUSTC` to the
compiled wrapper from `research/experiments/actor-regression/rustc_capture.rs`,
set `FOSTER_RESEARCH_RUSTC` to the real Rust compiler, and set
`FOSTER_RESEARCH_ACTOR=0`. The wrapper captures the native object, entry source,
and runtime archive path independently in the `before` and `after` directories.

```powershell
node research/experiments/managed-result-storage/benchmark.cjs --native-only --build-only --compiler target/research/managed-result-storage/compiler.exe --before-compiler target/research/managed-result-storage/before-compiler.exe --output target/research/managed-result-storage/comparison --forks 9
node research/experiments/managed-result-storage/benchmark.cjs --native-only --skip-build --compiler target/research/managed-result-storage/compiler.exe --before-compiler target/research/managed-result-storage/before-compiler.exe --output target/research/managed-result-storage/comparison --forks 9
```

The second command verifies executable, compiler, object, and source hashes
against `build-results.json`. Stop builds, correctness tests and profilers before
timing. Each fresh process reports five checksum-checked batches per workload;
`results.json` retains all 540 batches and fork medians/ranges. Timing uses the
production mimalloc allocator and excludes allocation instrumentation.

`provenance.cjs <comparison-directory>` checks and records the captured object,
entry source, and runtime identities, and compares linked `.text` sections. This
particular application control expects identical objects because the census
selects no managed result slots for Taker.

The separate ignored census test takes the same optimized prepared program and
disables only managed result placement in its control. It counts backing requests
and requested bytes for 1,000 parses, including parser setup but excluding runtime
initialization and final printing. It also records eligible managed call sites
and checks allocation/free correctness and complete reclamation.

```powershell
$env:FOSTER_MANAGED_RESULT_CENSUS_DIR = "$PWD/target/research/managed-result-storage/census"
cargo test -p foster-compiler-native --lib managed_result_taker_allocation_census -- --ignored --nocapture
```

The native test suite separately proves allocation elimination in managed
fixtures and tests ownership moves, bounded field borrows, escaping children,
heap fallbacks, custom child destructors, strings/lists/variants, cancellation in
ordinary and actor execution, and failure before/after result initialization.
The allocator-injected failure specifically checks the callee's cleanup of an
already initialized caller slot, rather than merely the caller's cleanup.
