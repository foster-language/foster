# Rust profiling examples

The Cargo examples here are registered explicitly in the root manifest. Standalone
diagnostics below link against matching built compiler libraries. Both are separate
from the reader-facing Foster programs in `examples/`.

```text
cargo run --release --example profile_compiler --features compiler-profile -- benchmarks/fibonacci.fos
cargo run --release --example measure_backends -- benchmarks/scalar_cse.fos target/cse.exe
```

Set `FOSTER_COMPILER_PROFILE=1` for phase reports from `profile_compiler`. Run
`measure_backends` alone on a quiet machine. See [benchmarking](../../documentation/benchmarking.md)
for the measured boundaries and [research](../../research/README.md) for saved findings.

For paired uniqueness measurements, build `cargo build --release -p foster-compiler`
on each source version and link `uniqueness_compiler.rs` against that build's
`libfoster_compiler-*.rlib` with `rustc --edition=2024 -O`, `--extern foster_compiler=...`
and `-L dependency=target/release/deps`. Freeze the first driver before rebuilding
the libraries for the second. These drivers use the ordinary optimized native-build
API without building the CLI's embedded tools. Run:

```text
node benchmarks/harnesses/uniqueness.cjs BEFORE_DRIVER AFTER_DRIVER OUTPUT_DIRECTORY
```

The harness checks every result, records source/compiler hashes and executable sizes,
and alternates build and execution samples. It covers fresh managed records, unknown
returned records that become unique after checked mutation, and reused-record/scalar
controls. Compilation and execution measurements must run without overlapping builds
or tests. Native timings include process startup, output and cleanup.

The same frozen compiler drivers support collection-shape measurements:

```text
node benchmarks/harnesses/collection_shape.cjs BEFORE_DRIVER AFTER_DRIVER OUTPUT_DIRECTORY
```

This harness covers direct element updates, aliased arguments, a length whose
lifetime should not be extended, reshape barriers, and a scalar control. Structural
native tests independently verify which positive and negative cases select the
private checked-index protocol. Preserve the baseline driver before rebuilding.

For uniqueness through control flow and owned calls, use the same driver pair:

```text
node benchmarks/harnesses/uniqueness_flow.cjs BEFORE_DRIVER AFTER_DRIVER OUTPUT_DIRECTORY
```

The cases cover a loop-carried record, branch joins, an owned forwarding call,
borrowed alias storage, and a scalar control. Every output is checked, with the
same alternating warmed build/run protocol as the other uniqueness harnesses.

`benchmarks/harnesses/unique_callees.cjs` uses the same driver arguments and
measurement protocol. It adds owned mutating callees with a loop-carried record
and with a fresh record per iteration, while retaining all six flow/control cases.
Freeze the current compiler before rebuilding the optimized version, and keep
correctness tests and compilation outside runtime measurement phases.
Set `FOSTER_UNIQUE_BENCH_ITERATIONS=20000000` and select the two
`record_unique_call` cases for longer runs; the other control counts stay fixed.

`benchmarks/harnesses/index_ranges.cjs` uses the same paired protocol, adding
constant, guarded and aliased index-range cases to the existing collection-shape
and scalar controls. `FOSTER_RANGE_BENCH_ITERATIONS=20000000` lengthens only the
three new range cases. Optional trailing case names select a subset. Preserve a
fresh current-compiler driver before editing compiler sources; do not reuse a
driver from an earlier optimization or trust artifacts from another checkout.

`benchmarks/harnesses/borrowed_callees.cjs` compares borrowed record reads across
branches and verified scalar calls, plus callback, uniqueness, index-range and
scalar controls. It uses the same release-library driver and alternating paired
protocol. New cases default to 20 million iterations; set
`FOSTER_BORROW_BENCH_ITERATIONS` to change only those cases. Freeze a fresh driver
from the current compiler before modifying it. All linking finishes before the
runtime phase, and every executable's result is checked.

## Windows native instruction-pointer sampling

`benchmarks/harnesses/native_sample.ps1` samples the main thread of an executable it
launches. Use 64-bit PowerShell on Windows AMD64. Sampling briefly suspends the target;
collect normal timing comparisons separately. The requested interval is a lower bound;
Windows timer resolution can result in about 64 samples per second.

Cranelift objects currently lack Windows unwind metadata. This tool reports instruction
pointers, rather than reconstructing deeper stacks. A linker map is required to identify
local Foster functions and private Rust runtime functions omitted from the PDB.
External modules use locally available DbgHelp symbols, without a symbol-server path.

Build the standalone `RUSTC` forwarding wrapper directly:

```powershell
rustc --edition=2024 -O tools/profiling/native_link_map.rs -o target/rustc-profile.exe
$profilePreviousRustc = $env:RUSTC
try {
    $env:RUSTC = (Resolve-Path target/rustc-profile.exe).Path
    target/release/foster.exe build benchmarks/taker --native -o target/research/taker-profile/benchmark.exe
} finally {
    $env:RUSTC = $profilePreviousRustc
}
pwsh -File benchmarks/harnesses/native_sample.ps1 -Executable target/research/taker-profile/benchmark.exe -MapFile target/research/taker-profile/native.map -Output target/research/taker-profile/samples.json
```

The wrapper forwards arguments directly to `rustc`, avoiding Windows batch command-length
limits. Set `FOSTER_PROFILE_RUSTC` to choose its underlying Rust compiler. For native entry
linking only, it requests `native.map` and saves `profile-program.obj` beside the executable.
Use a workspace-local `FOSTER_NATIVE_CACHE_DIR` when collecting diagnostic artifacts.
Keep traces and executables under ignored `target/research/` directories.

### Map generated bodies back to Foster functions

`native_symbols.rs` is a standalone diagnostic using the matching built Foster
library. It prepares the same consumer project with optimization enabled and emits
TSV rows containing generated function ID, source function ID, name, and specialization.
Compile it with `rustc --edition=2024 -O`, the matching `libfoster-*.rlib` as
`--extern foster=PATH`, and `-L dependency=target/release/deps`. Supply the same
native library search paths as that Cargo build; Windows also needs the matching
`windows_x86_64_msvc` crate's `lib` directory. Run the resulting executable with
the consumer project directory as its argument.

The generated IDs follow the current native specialization allocator, not a stable
public numbering scheme. Use matching compiler/library artifacts, source inputs,
and optimization mode, and verify that all IDs exactly match the `foster_body_*`
symbols in the diagnostic linker map. This lets self-sample reports name the
Foster methods rather than only reporting generated numeric symbols.

The sampler uses Microsoft's [GetThreadContext](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getthreadcontext)
and [SymFromAddr](https://learn.microsoft.com/en-us/windows/win32/api/dbghelp/nf-dbghelp-symfromaddr)
APIs. [Taker profiling results](../../research/results/taker-native-context-profile.md)
record the sampled hotspots and separate, uninstrumented timing comparison.

### Paired runtime and compiler-gap investigation

`benchmarks/harnesses/gap_fixes.py` compares a frozen Foster compiler-library
driver, an updated driver, Rust, and Swift on the unchanged cross-language kernels.
It accepts `--baseline`, `--foster`, `--rust`, `--swift`, `--source`, and `--work`;
use `--prepare-only` for checksum validation and `--measure-only` after other
builds and tests finish. Timed inputs, outputs, toolchains, and runtime caches
belong on the native Linux filesystem. Keep the baseline driver immutable.

`FOSTER_COMPILER_PROFILE=1` exposes `shared.optimization.scheduled` and
`shared.optimization.deferred` counts alongside inclusive shared-IR phase times.
Scheduling retains deferred bodies and their verified evidence. Software sampling
with a kernel-compatible `perf` can distinguish generated caller and private
callee costs; retain bulk captures under ignored `target/research/` directories.
