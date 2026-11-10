# Latest fixes: Taker versus Java

This refresh uses the unchanged four workloads and the existing split-build
harness in `../callable-specialization/benchmark.cjs`. The before compiler is
the retained compiler from the previous callable-specialization comparison.
The after compiler is the verified optimized test-profile build of the working tree, including the
borrowed-callable storage fix. No compiler source is changed for this experiment.

Refresh the compiler with `cargo test --test agent_documentation --no-run` and
copy `target/debug/foster.exe` to this experiment's `compiler.exe`. This uses
the same optimized compiler profile as the previous comparison; native codegen
still uses its ordinary optimized configuration. Build `rustc_capture.rs` from
`../actor-regression`. Set `RUSTC`
to that wrapper, `FOSTER_RESEARCH_RUSTC` to the real compiler, and
`FOSTER_RESEARCH_ACTOR=0`. Put Java 21 on PATH. The wrapper retains the native
object, entry source, and runtime archive separately for each variant.

```powershell
node research/experiments/callable-specialization/benchmark.cjs --native-only --build-only --compiler target/research/taker-latest-fixes/compiler.exe --before-compiler target/research/taker-callables-2026-11-09/compiler-after.exe --output target/research/taker-latest-fixes --forks 9
node research/experiments/taker-latest-fixes/profile.cjs relink target/research/taker-latest-fixes
node research/experiments/callable-specialization/benchmark.cjs --native-only --skip-build --compiler target/research/taker-latest-fixes/compiler.exe --before-compiler target/research/taker-callables-2026-11-09/compiler-after.exe --output target/research/taker-latest-fixes --forks 9
```

Complete all builds before timing, and run no tests or profilers during timing.
The harness checks input/compiler/object/executable hashes against the build
record, rotates three backends through nine fresh-process runs, and validates
all 540 batch checksums. Each Java workload warms up for two seconds. Both
implementations calibrate batches to at least 100 ms and report five batches.
Reported results use the median of process medians.

Compile `tools/profiling/native_symbols.rs` with the matching optimized Foster
library as described in `tools/profiling/README.md`. Run it on this experiment's
`consumer` directory, saving output as `profile/symbols.tsv`. Collect seven
sequential samples using `benchmarks/harnesses/native_sample.ps1` with
`profile/benchmark.exe`, `profile/native.map`, and outputs
`profile/profile-0.json` through `profile/profile-6.json`. Then run:

```powershell
node research/experiments/taker-latest-fixes/profile.cjs analyze target/research/taker-latest-fixes
```

The relinker verifies exact `.text` identity with the throughput executable.
The analyzer checks source/body IDs, target exits, context reads, all batch
checksums, and symbol resolution. These are whole-process main-thread self
samples, not inclusive stacks or per-workload attribution. Instrumented timings
are excluded from throughput results.

The separate ignored `managed_result_taker_allocation_census` native test records
allocation requests for 1,000 parses plus setup, checks complete reclamation, and
compares the same prepared graph with managed result slots enabled and disabled.
Set `FOSTER_MANAGED_RESULT_CENSUS_DIR` to a new directory before running it.
