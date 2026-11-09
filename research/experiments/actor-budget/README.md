# Specialized actor-budget investigation

Retain the preceding failure/scheduling-separation compiler as
`target/research/taker-actor-budget/before-compiler.exe` (SHA-256 begins
`713cb65c`). This is the preceding working tree, not clean `995973d`.
Save its tracked diff as `before.patch`. Build the updated compiler with
`cargo build --release --locked --bin foster --lib` and freeze it as `compiler.exe`
in the same experiment directory. Both use the production mimalloc default.

Finish all builds and correctness tests before timing. Put JDK 21 on PATH and
set `FOSTER_NATIVE_CACHE_DIR` to a dedicated experiment runtime-cache directory.
With `RUSTC` pointing to the real Rust compiler, run:

```powershell
node benchmarks/harnesses/taker_runtime.cjs --native-only --compiler target/research/taker-actor-budget/compiler.exe --before-compiler target/research/taker-actor-budget/before-compiler.exe --output target/research/taker-actor-budget/run --forks 7
```

Compile `actor_rustc.rs` directly with `rustc --edition=2024 -C opt-level=2`,
producing `target/research/taker-actor-budget/actor-rustc.exe`. Set `RUSTC` to
that wrapper and `FOSTER_ACTOR_REAL_RUSTC` to the real compiler. Repeat the same
harness command with `--output target/research/taker-actor-budget/actor-run`.
The wrapper runs the unchanged native entry inside one May coroutine with one
worker, checking coroutine-local failure before returning its integer result.
It does not change allocation or inject counters. Both native variants use the
same wrapper. Java remains ordinary Java; its actor-run measurements are not a
comparison of Java and Foster actors.

Correctness commands:

```powershell
cargo test -p foster-compiler-native --lib native::runtime -- --test-threads=2
cargo test -p foster-compiler-native --lib failure_cache
cargo test -p foster-compiler-native --lib polling::tests
cargo test -p foster-compiler-native --lib boundary_tests
cargo test -p foster-bytecode --lib native::abi
cargo test -p foster-native-runtime --lib
cargo test --test agent_documentation
```

For this recorded run the unchanged documentation-test source was compiled
directly with `rustc --test`, linking the fresh release `libfoster.rlib` and
`walkdir`, with `-L dependency=target/release/deps` and the registry's
`windows_x86_64_msvc-0.52.6/lib` native search path. Compile with
`CARGO_MANIFEST_DIR` set to the repository and `CARGO_BIN_EXE_foster` set to the
frozen after compiler. This avoids rebuilding embedded tools under integration
test feature unification while executing both original tests.

`analyze.cjs` verifies matching source hashes, compiler identities, complete
timing samples, and passing test logs, then retains the report's JSON. The report
describes limitations; timing does not measure actor tail latency or a contended
multi-actor workload.
