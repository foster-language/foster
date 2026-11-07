# Native Taker: profile-driven execution-context optimization

Measured 2026-11-07 on Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor.
Both Foster compilers are release builds. Rust is 1.98.1 (48a229cea), LLVM 22.1.8,
Cranelift 0.134.3. Java is Oracle HotSpot 21+35-LTS-2513, compiled with
`javac --release 21` and run with `-Xms256m -Xmx256m`.

## Confirmed hotspot

Three quiet, sequential native processes per version were sampled by suspending the
main thread briefly and reading its AMD64 instruction pointer. Linker-map function
ranges resolve private Rust and local Foster symbols missing from the PDB. The
generated Foster object has no `.pdata`, `.xdata`, or debug/unwind sections, so the
report uses self samples only; inferred deeper stacks were discarded.

Before the fix, **742 of 940 samples (78.9%)** were in execution-control handling or
May's coroutine-context/TLS lookup machinery:

| Before-fix group | Self samples | Share |
| --- | ---: | ---: |
| Cancellation poll body and its actor-control lookup callback | 367 | 39.0% |
| Failure-status checks and cached-handle acquisition | 123 | 13.1% |
| Generator context discovery and May thread-local map access | 252 | 26.8% |
| Other sampled code | 198 | 21.1% |

Source inspection confirmed the redundant work. Each ordinary-thread poll checked
whether it was a coroutine, then separately resolved the cleanup, cancellation, and
failure keys: four context discoveries and three coroutine-local map lookups. Actor
polls additionally resolved their scheduling-budget key. Each key access discovers
the active coroutine and looks up a boxed value in May's local map.

This evidence supersedes the earlier source-only hypothesis that managed records or
closure dispatch were the primary next target. Those costs remain, but execution
control dominated the measured native workload.

## Fix and safety

Failure state, actor cancellation control, cleanup stack, and scheduling budget now
live in one boxed `FosterContext`. A poll resolves that context once, checks its
creation-time coroutine flag, and reads the fields directly. The resulting pending
status is returned directly. Cleanup begin/end also resolve their context once.
Embedded execution and C callbacks access the same context's failure field.

The context remains coroutine-local with ordinary-thread fallback. It is not cached
in scheduler-worker TLS. Its failure-slot address remains stable across local-map
growth, coroutine suspension, and worker migration; the existing borrowed failure
handle ABI continues to point to that slot. No `RefCell` borrow crosses a scheduling
yield or embedding cancellation callback. Reentrant callbacks and nested embedded
execution retain the previous error and cancellation scopes.

Poll placement and the 1024-poll actor scheduling budget are unchanged. Post-call
status checks still observe only failures already raised, and cleanup still suppresses
new cancellation and preserves the first failure. All runtime-helper relocation
reference counts match in the separate diagnostic program objects, including 881
cancellation call sites, 190 allocation call sites, 550 deallocation call sites,
86 failure-handle acquisitions, and 826 cached failure-status references. These are
static reference counts, not dynamic allocation or polling censuses.

## Uninstrumented comparison

Values are median microseconds per parse, using the same current Taker sources and
fixed successful inputs for both native compilers. Medians use three fresh processes
per backend, with five measured batches per workload in each process.

| Workload | Native before | Native after | Speedup | Time reduction | Java | After / Java |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Match 16-character literal | 195.056 | 90.717 | 2.15x | 53.5% | 0.023918 | 3793x |
| Parse 9-digit signed long | 54.780 | 31.877 | 1.72x | 41.8% | 0.050051 | 637x |
| Scan 256 ASCII letters | 8370.738 | 3723.788 | 2.25x | 55.5% | 0.570984 | 6522x |
| Parse integer with whitespace | 88.950 | 50.572 | 1.76x | 43.1% | 0.104323 | 485x |

All four native before/after process-median ranges are disjoint:

| Workload | Before range (us) | After range (us) |
| --- | ---: | ---: |
| Literal | 192.107–199.276 | 89.537–93.506 |
| Integer | 54.663–54.877 | 31.773–32.290 |
| Scan | 8269.450–8382.900 | 3705.713–3752.703 |
| Whitespace and integer | 84.632–89.546 | 49.515–50.758 |

All 180 measured batch checksums passed. The benchmark executables are 1,113,088 bytes
before and 1,113,600 bytes after. Build durations in the raw data are single untimed
observations with different cache warmth; they are not a compilation-speed comparison.

Java remains 485–6522 times faster on these selected fixed-input tests. This result
establishes a substantial native runtime improvement, not parity with Java or an
application-wide speed ratio. The harness is not JMH; Java JIT inlining and allocation
elimination remain enabled. Changing inputs, failed parses, backtracking, and large
grammars are outside this measurement.

## Remaining profile

After the fix, 541 of 812 self samples (66.6%) still fall in execution-control or
context lookup. The remaining cost includes frequent basic-block polls and context
acquisition; reusing a context across polls in one native invocation is a candidate
for further investigation. This change removes repeated field-key lookups within a
poll. It does not remove all execution-control overhead.

The requested 1 ms sampling interval produced roughly 64 samples per second because
of Windows timer resolution. All six final captures had zero context-read failures
and checked all 120 emitted batch checksums. Profiling uses the adaptive benchmark,
so faster code executes more iterations per batch. Profile process CPU/elapsed times
must not be used as before/after throughput measurements. Self-sample proportions
aggregate all four workloads and are not per-workload cost breakdowns.

## Validation and artifacts

- All 12 runtime unit tests pass, including new reentrant cancellation-probe and
  actor-isolation tests spanning scheduler-budget yields. Cached-state tests also
  force unrelated coroutine-local map growth after acquiring a failure handle.
- All 91 enabled native compiler/runtime tests pass; one profiling test remains
  explicitly ignored. The poll regression still counts one status read per poll,
  injects failure with a live owner, and verifies reclamation. Its counter now hooks
  the common context status reader rather than the exported wrapper.
- Both C callback regressions pass on their supported VM/native paths, checking
  state, lifetimes, thread boundaries, and unsafe-shape rejection.
- Both agent-documentation tests pass. Rust formatting, PowerShell parsing, harness
  syntax, and whitespace checks pass.
- The standalone `../taker_foster/target/taker-native.exe` was rebuilt with the fix
  and again printed `[12, -3, 45]` followed by `0`.
- All 51 application input-source hashes match after measurement. The existing
  modified Foster Taker sources were preserved. Foster Taker is based on
  `cdf6b9682b2d39eef1453e2a933068408267a966`; Java Taker is clean at
  `f83dc3c349303bacad9edf5d19254c4424623e69`.

The baseline is the [previous current compiler](taker-runtime-scalar-replacement.md),
already including both scalar-replacement passes. It and the fixed compiler have
the same working-tree compiler optimizations on base
`b1c2a17f9abdbb5cbc4d31de310394ef51bb8211`; this comparison adds the runtime-context fix.

- Before compiler SHA-256: `4c87d3332bf6b9315c79e9ba30778aff88039ddb750dcaba8fb6feb12097d277`
- After compiler SHA-256: `5cb7c9b0231c10f296b4d61eefc5a66cd0490c9c0bd635843a5fd85ac8d7bafd`

[Timing samples](taker-native-context-profile.json) contain every batch, process
median, source hash, executable hash, and toolchain/library identity.
[Profile counts and object references](taker-native-context-samples.json) retain
the symbol-level counts, grouping rule, per-capture metadata, and relocation counts.
Raw instruction pointers, linker maps, PDBs, logs, objects, and frozen binaries remain
under ignored `target/research/taker-profile/`.

## Reproduction

See the [Windows sampler instructions](../../tools/profiling/README.md) to compile
diagnostic executables with linker maps and run instruction-pointer sampling. Sampling
and normal timing must run separately. All builds, tests, and profiler processes
finished before the uninstrumented comparison; its backends ran sequentially.

```text
cargo build --release --bin foster
node benchmarks/harnesses/taker_runtime.cjs --native-only --compiler AFTER_COMPILER --before-compiler BEFORE_COMPILER --output target/research/taker-profile/run
```

Parser construction, compilation, startup, printing, and checksum validation are
outside the internal monotonic timings. Java receives two seconds of JIT warmup per
workload. Both versions calibrate batches to at least 100 ms; Foster runs two extra
untimed batches. Backend order reverses between process repetitions. Every iteration
uses `parseAll`/`parse_all` and requires complete input consumption. Both versions
use the same explicit ASCII predicate for the scan. The normal timing run uses the
supported runtime with no diagnostic bypasses. Its cache is workspace-local at
`target/research/taker-profile/runtime-after-cache`.
