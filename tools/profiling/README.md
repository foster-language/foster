# Rust profiling examples

These development tools are registered as explicit Cargo examples in the root
manifest. They are separate from the reader-facing Foster programs in `examples/`.

```text
cargo run --release --example profile_compiler --features compiler-profile -- benchmarks/fibonacci.fos
cargo run --release --example measure_backends -- benchmarks/scalar_cse.fos target/cse.exe
```

Set `FOSTER_COMPILER_PROFILE=1` for phase reports from `profile_compiler`. Run
`measure_backends` alone on a quiet machine. See [benchmarking](../../documentation/benchmarking.md)
for the measured boundaries and [research](../../research/README.md) for saved findings.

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
