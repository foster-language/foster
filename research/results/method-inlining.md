# Borrowed record method inlining

Measured 2026-11-07 on Windows x64 (10.0.26300), AMD Ryzen 5 4500 6-Core Processor,
Rust 1.98.1 (48a229cea), with Cranelift 0.134.3. Both compilers are release builds;
both compile the same sources with native optimization enabled.

The baseline is commit `5db4522c6e422275a425bf572b554d7efee7aeb3`. The comparison
adds bounded, straight-line borrowed record method expansion before the existing shared
scalar optimizer. It does not expand mutating methods, generic specializations, methods
with control flow, or managed/reference results. Existing scalar leaf inlining is unchanged.

## Execution results

| Workload | Before median ms | After median ms | Speedup | Runtime reduction |
| --- | ---: | ---: | ---: | ---: |
| Repeated method reads, 2,000,000 iterations | 368.616 | 226.587 | 1.627x | 38.5% |
| Mixed method calculations and receiver mutation, 1,000,000 iterations | 267.298 | 124.139 | 2.153x | 53.6% |
| Direct-field control, 2,000,000 iterations | 246.974 | 249.004 | 0.992x | -0.8% |
| Direct-field mutation control, 1,000,000 iterations | 127.106 | 123.976 | 1.025x | 2.5% |

The method workload sample ranges do not overlap: repeated reads were 352.9–429.6 ms
before and 206.6–255.6 ms after; mixed calculations were 244.4–282.0 ms before and
116.9–133.9 ms after. Control sample ranges overlap substantially. These are measurements
of the selected workloads on one machine, not expected gains for arbitrary applications.

The mixed workload updates the record's left field on every iteration, then calls both
`sum()` and `scaled(2)`. This exercises scalar arguments and observes changing receiver
contents, rather than measuring only a constant getter. Its checksum is `1500001500000`.

## Build time and executable size

Warm native build timings include compiler process startup, checking, optimization,
object generation, entry-shim compilation, and linking. Runtime-cache creation is excluded
by the initial untimed builds.

| Workload | Before build ms | After build ms | Before executable bytes | After executable bytes |
| --- | ---: | ---: | ---: | ---: |
| Repeated method reads | 1087.603 | 1115.716 | 397824 | 397312 |
| Mixed calculations/mutation | 729.942 | 731.264 | 398848 | 397824 |
| Direct-field control | 656.810 | 677.286 | 397312 | 397312 |
| Direct-field mutation control | 647.954 | 675.098 | 397824 | 397824 |

Build medians increased by 0.2–4.2%, including increases for unchanged controls. With only
three build pairs and linking included, these samples do not isolate optimizer cost or
establish a statistically significant build-time regression. The method executables became
512 and 1024 bytes smaller; the control executable sizes were unchanged.

## Procedure and reproduction

`benchmarks/harnesses/method_inlining.cjs` generates fixed-size inputs from the checked-in
workloads. For each compiler/workload, it first builds and executes an untimed artifact,
then collects three alternating build pairs. All builds finish before execution timing.
Execution uses two warmups per artifact and nine alternating before/after sample pairs.
Every execution must succeed and match the independently specified expected result.
Timings include executable startup, result printing, and cleanup. No builds or tests from
this investigation overlapped the timed comparison.

```text
cargo build --release --bin foster
# Freeze this executable before applying the change, then build and freeze the changed compiler.
node benchmarks/harnesses/method_inlining.cjs BEFORE_COMPILER AFTER_COMPILER target/research/method-inlining/run
```

The harness uses a workspace-local native runtime cache unless `FOSTER_NATIVE_CACHE_DIR`
is supplied. [Raw samples](method-inlining.json) retain source hashes, compiler hashes,
individual timings, checksums, sizes, and the original local artifact paths. Binaries and
runtime caches remain under ignored `target/research/method-inlining/`.

Compiler SHA-256 hashes:

- Before: `140774d85ee74eeece11f284b0880a9c51b4d66306226a3749b5c4f71ae0705b`
- After: `4416a65988279f6fdc64e45629d1de6e0fb793378c2938458f3610326b3ddd2a`

## Validation

- All 287 compiler-core tests validated; the junction-path test required an isolated
  rerun outside the sandbox because junction creation was denied.
- All 88 enabled native tests validated, with one existing profiling test ignored.
  The virtual-thread test required a rerun with loopback socket access.
- Both agent-documentation tests passed.
- The new growth-budget integration test passed on the VM in both optimization modes
  and through native preparation.
- New structural tests require eligible method calls to disappear while mutation,
  control-flow, and borrowed-result methods retain their calls. They cover changing
  receiver contents, borrowed receivers, argument evaluation exactly once, checked
  division failures, and assertion failures.
- The new native allocation-census regression passes in both code-generation modes.
  The benchmark source passes checking and formatting; all timed results are checked.
