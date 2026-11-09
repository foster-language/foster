# Ordinary Taker regression investigation

The preceding actor-budget compiler is the baseline, SHA-256 beginning `c1221c24`.
Retain it at `target/research/taker-actor-regression/before-compiler.exe` and save
its tracked diff as `before.patch`. Build the fixed release compiler/library with
`cargo build --release --locked --bin foster --lib`, freezing the executable as
`target/research/taker-actor-regression/compiler.exe`.
Also retain the pre-specialization compiler (SHA-256 begins `713cb65c`) as
`pre-actor-compiler.exe` there to verify original recovery and actor gains.

The investigation found that repeated fresh native preparations produced
different failure-cleanup ordering, physical IR, and register assignments despite
identical rendered native IR. The focused regression test fails before the fix.
Sorting only the diagnostic rendering had hidden the instability. Entry-poll
failure plans now use the same reverse owner order as instruction-site plans;
rendering shows that actual execution order.

Actual failure-return blocks and checked-operation error branches are also
marked cold. The determinism-only checkpoint is retained separately because
stable cleanup alone did not uniformly improve the first timing run.
The final implementation additionally shares identical ordered physical cleanup
tails. A second checkpoint retains the cold-only comparison. Sharing keys retain
exact SSA/home identity, release function, and action order.
Native function entries also receive 16-byte minimum alignment. Object-level
tests and the retained benchmark-object analysis verify actual symbol offsets.

Compile `rustc_capture.rs` with the real compiler:

```powershell
rustc --edition=2024 -C opt-level=2 research/experiments/actor-regression/rustc_capture.rs -o target/research/taker-actor-regression/rustc-capture.exe
node research/experiments/actor-regression/benchmark.cjs --build-only
```

The capture wrapper retains each native object and Rust entry source. In actor
mode only, it runs the unchanged scalar Taker entry in one May coroutine with
one worker and checks failure before the coroutine exits. It adds no allocation
override or measurement counters. It forwards dependency compilation unchanged.

Build all eighteen binaries before timing: three independent builds per compiler
per mode. The actor-specialized baseline and fixed compiler link the identical
runtime archive; all three variants use identical Rust entry sources within each mode. All six
fixed native objects must match; the six baseline builds reproduce variability.
After adding cold hints, `--rebuild-after` rebuilds only the fixed binaries and
retains the exact six independently compiled baseline artifacts; identities are
checked again before measurement.
`--add-control` adds only the six pre-specialization binaries while retaining
verified existing artifacts. That control uses its own runtime archive.

After all tests, builds, and background editor Cargo checks have stopped:

```powershell
node research/experiments/actor-regression/benchmark.cjs --run-only
node research/experiments/actor-regression/analyze.cjs
```

Each mode uses three process forks per independent build. Three-way order rotates
by build and fork, balancing each variant's position. Each process runs the existing Taker calibration, two warmup
batches, and five measured batches per workload. The summary is the median of
three build medians, each the median of its three process medians. All 1,080 batch
checksums are verified. This investigation is native-only; it does not refresh
Java numbers. Actor mode has no installed control/probe or competing actor.

Validation used the complete `foster-compiler-native` library test suite,
`foster-native-runtime --lib`, the bytecode `native::abi` tests, and both unchanged
agent-documentation tests. The documentation test driver links the fresh release
`foster` and `walkdir` rlibs directly using the same method as the preceding
actor-budget investigation. The new Foster fixture is checked, run, and formatted
with the fixed checkout compiler. The fresh-preparation regression is rerun after
fixture formatting. Taker's eight regression groups run in both optimization
modes, ordinarily and inside the actor wrapper.

The report and JSON retain implementation/compiler hashes, raw timings, test
names, build/object identities, and the nondeterminism reproduction hashes.
Binaries and raw IR remain under ignored `target/research/taker-actor-regression`.
