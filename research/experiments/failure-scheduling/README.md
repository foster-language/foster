# Separate failure propagation and scheduling

The [report](../../results/taker-failure-scheduling.md) records the implementation,
correctness checks, timing boundary, and limits. This uses the existing Taker
harness and Windows main-thread sampler.

Retain the compiler from `995973d` as
`target/research/taker-failure-scheduling/before-compiler.exe`. Build the after compiler
with `cargo build --release --locked --bin foster --lib`, and freeze its executable
as `target/research/taker-failure-scheduling/compiler.exe`. With sibling Taker projects,
JDK 21 on PATH, and all builds/tests finished:

```powershell
$env:RUSTC = 'C:/Users/jason/.cargo/bin/rustc.exe'
$env:FOSTER_NATIVE_CACHE_DIR = 'C:/Users/jason/git/foster/target/research/taker-failure-scheduling/runtime-cache'
node benchmarks/harnesses/taker_runtime.cjs --native-only --compiler target/research/taker-failure-scheduling/compiler.exe --before-compiler target/research/taker-failure-scheduling/before-compiler.exe --output target/research/taker-failure-scheduling/run --forks 7
```

For profiles, build the same consumer with
`tools/profiling/native_link_map.rs` as a RUSTC forwarding wrapper, writing
`target/research/taker-failure-scheduling/diagnostic/benchmark.exe`. Compile
`tools/profiling/native_symbols.rs` against the matching release `libfoster.rlib`
and write its output to `target/research/taker-failure-scheduling/symbols.tsv`. Run
profiles only after timing has finished:

```powershell
pwsh -NoProfile -File research/experiments/failure-scheduling/profile.ps1
node research/experiments/failure-scheduling/analyze.cjs
```

Also retain the exploratory packed-bit prototype timings as `packed-results.json`
in the experiment root. They are evidence of the rejected prototype, not the
final implementation. The excluded run with editor interference remains locally
as `interfered-v2-results.json`. The analyzer requires seven complete captures,
verifies exit status, context
failures, body-ID mapping, and checksums, and saves samples beside the report.
It validates the V2 test logs and records unique passing test names; rerun the
corresponding tests when reproducing code changes.

Targeted test commands used:

```powershell
cargo test -p foster-native-runtime --lib
cargo test -p foster-compiler-native --lib failure_cache
cargo test -p foster-compiler-native --lib inline_poll
cargo test -p foster-compiler-native --lib native::runtime -- --test-threads=2
cargo test -p foster-compiler-native --lib boundary_tests
cargo test -p foster-compiler-native --lib polling::tests
cargo test -p foster-bytecode --lib native::abi
```

The two agent-documentation tests were compiled directly with `rustc --test`
from `tests/tooling/agent_documentation.rs`, linking the fresh release `foster`
and `walkdir` rlibs with `-L dependency=target/release/deps`. The native search
path was the Cargo registry's `windows_x86_64_msvc-0.52.6/lib` directory. Set
`CARGO_MANIFEST_DIR` to the repository root and `CARGO_BIN_EXE_foster` to the frozen
after compiler while compiling that test driver. This executes the same test
source with the ordinary release compiler/library without rebuilding bundled
tools under integration-test-only feature unification. The normal
`cargo test --test agent_documentation` command is also available.
