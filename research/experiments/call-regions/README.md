# Managed call regions: Taker experiment

This experiment compares the optimized working-tree compiler with the frozen
compiler from `target/research/taker-latest-fixes/compiler.exe`. It keeps the
benchmark, both sibling Taker implementations, and the production allocator
unchanged. The native regression suite and documentation tests build the current
compiler in Cargo's optimized test profile; copy `target/debug/foster.exe` into
`target/research/taker-call-regions-2026-11-10/compiler.exe` after they finish.

Use the capture wrapper from `../actor-regression/rustc_capture.rs` as `RUSTC`,
with `FOSTER_RESEARCH_RUSTC` pointing to the real Rust compiler and
`FOSTER_RESEARCH_ACTOR=0`. Set a workspace-local `FOSTER_NATIVE_CACHE_DIR`, and
put Java 21 on PATH. The wrapper retains the native object, entry source, and
runtime archive path independently for each compiler.

```powershell
node research/experiments/callable-specialization/benchmark.cjs --native-only --build-only --compiler target/research/taker-call-regions-2026-11-10/compiler.exe --before-compiler target/research/taker-latest-fixes/compiler.exe --output target/research/taker-call-regions-2026-11-10 --forks 9
node research/experiments/call-regions/profile.cjs relink target/research/taker-call-regions-2026-11-10
node research/experiments/callable-specialization/benchmark.cjs --native-only --skip-build --compiler target/research/taker-call-regions-2026-11-10/compiler.exe --before-compiler target/research/taker-latest-fixes/compiler.exe --output target/research/taker-call-regions-2026-11-10 --forks 9
```

Complete all builds and correctness checks before timing. Run no profilers,
tests, or builds during timing. The harness verifies compiler, object,
executable, and source hashes against its build record. Nine forks rotate Java,
before-native, and after-native through all order positions, validating all 540
batch checksums. Each process reports five batches per workload; the summary is
the median of process medians. Java warms up for two seconds per workload.
Both implementations calibrate to at least 100 ms, and Foster runs two additional
warmup batches. Parser construction and output are outside the timed parse loop.

Compile `tools/profiling/native_symbols.rs` against the matching optimized Foster
library following `tools/profiling/README.md`, and save its consumer mapping as
`profile/symbols.tsv`. After timing, collect seven sequential captures with
`benchmarks/harnesses/native_sample.ps1` against `profile/benchmark.exe` and
`profile/native.map`, saving `profile/profile-0.json` through `profile/profile-6.json`.

```powershell
node research/experiments/call-regions/profile.cjs analyze target/research/taker-call-regions-2026-11-10
```

The relinker checks exact `.text` identity with the timed executable. The analyzer
checks every body and regional-body source identity, target exits, context reads,
batch checksums, and symbol resolution. Sampling covers the whole main-thread
process, not inclusive stacks or individual workloads. Its timing is excluded
from the throughput comparison.

Run the separate instrumented allocation census with:

```powershell
$env:FOSTER_MANAGED_RESULT_CENSUS_DIR = "$PWD/target/research/parser-regions/final-allocations"
cargo test -p foster-compiler-native --lib call_region_taker_allocation_census -- --ignored --nocapture
```

The control disables only call regions in the same optimized prepared program.
Each variant performs 1,000 parses plus parser setup, validates its checksum,
checks complete reclamation, and records heap requests/bytes and selected sites.
This instrumentation is excluded from normal timings.

`preservation.fos` additionally exercises mixed Unicode scanning, rejected suffixes,
numeric overflow, literal failure, repeated invocation, and independent active
frame lists. Copy it into a temporary consumer package depending on the sibling
`taker_foster` package, then check/run it with the checkout compiler and build/run
its native executable. Both backends must return 42.
