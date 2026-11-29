# Private owned-record scalar-field promotion — 2026-11-29

Write-through scalar-field promotion reduces owned-update runtime by **27.6%**, from 131.190 to 94.984 ms. Warm application build time changes by **-0.25%**. The baseline is the current compiler at the start of this request, including the previous owned-callee inlining and quotient-proof optimizations.

## What changed and why it is safe

The existing native uniqueness dataflow now records bounded per-site owner facts. A separate bounded escape check follows concrete same-layout records through construction, transfers, COW operations, CFG arguments, and validated identity-returning owned callees. A component must contain a local fresh constructor and no incoming owner, borrowed result, address-taken home, field borrow, capture, publication, managed-field access, layout conversion or unsupported owned call. Returning the owner is allowed after its last private access. A COW check reestablishing reference-count uniqueness cannot erase an earlier escape.

Only scalar fields of a private lineage with a uniqueness proof at the access enter the existing physical SSA cache. Constructor stores seed values, loop merges carry them, and eligible owned inlining maps the callee’s scalar accesses to the same protected owner. The heap object, managed fields, token transfers and destruction remain intact.

All value stores and initialization stores remain write-through at their original positions. Polls, checked arithmetic, failure propagation and ordered cleanup remain. Unrelated calls—including scheduling and callbacks—cannot reach these nonescaping records, so their cached scalar fields survive. Any call receiving any private record retains the normal barrier, including outlined updaters and destruction. Existing aliasing-write barriers remain. Incoming owned arguments alone do not establish privacy or uniqueness; ordinary owned callees keep their memory reads unless inlining carries a proven-private caller owner.

Bounds: 128 native blocks, 2048 native instructions, 256 record SSA values, at most 16 owners in a per-site uniqueness snapshot, and the existing physical cache’s 128-merge and bounded fixed-point limits. Unsupported cases retain their original accesses. No new runtime ABI, speculative field read or ownership assumption is introduced.

## Generated-code evidence

The actual owned-update hot loop changes as follows; full disassembly and parsed instructions are retained in JSON.

| Per iteration | Baseline | Final |
|---|---:|---:|
| Scalar field reads | 2 | 0 |
| Scalar field stores | 1 | 1 |
| Initialization stores | 1 | 1 |
| Poll loads | 3 | 3 |
| Arithmetic overflow branches | 3 | 3 |
| Calls | 0 | 0 |

This removes the loop-carried store/reload dependency and the redundant reload for accumulation. It preserves the writes needed by destructors and failure paths.

## Runtime

Median process elapsed milliseconds, 20 million iterations; positive reduction means faster.

| Workload | Baseline Foster | Final Foster | Reduction | Rust | Swift |
|---|---:|---:|---:|---:|---:|
| scalar | 84.280 | 83.854 | 0.51% | 75.190 | 77.595 |
| borrow_branch | 177.146 | 177.883 | -0.42% | 125.546 | 80.635 |
| owned_update | 131.190 | 94.984 | 27.60% | 82.205 | 83.975 |
| vector_update | 118.540 | 118.189 | 0.30% | 103.687 | 105.462 |

The other three Foster executables are byte-identical between compiler versions; their small timing changes reflect measurement noise.

Owned-update interquartile ranges: 130.991–131.680 ms baseline and 94.500–96.333 ms final. Final Foster is 1.16× Rust and 1.13× Swift on this workload. Remaining differences include arithmetic lowering, polls, induction checks and retained write-through stores; this experiment does not attribute a separate speedup to each.

## Application compile time

Median of five fresh-entry-module builds, milliseconds; positive change means slower. Support libraries and OS caches are warm.

| Workload | Baseline Foster | Final Foster | Change | Rust | Swift |
|---|---:|---:|---:|---:|---:|
| scalar | 1868.191 | 1889.567 | +1.14% | 103.897 | 371.819 |
| borrow_branch | 2009.010 | 1909.753 | -4.94% | 111.235 | 393.945 |
| owned_update | 1888.111 | 1883.458 | -0.25% | 110.777 | 376.767 |
| vector_update | 1991.086 | 1966.783 | -1.22% | 147.914 | 494.129 |

These figures measure application compilation through the same standalone compiler API driver on both Foster versions. They exclude compiler self-build, initial runtime-cache population and CLI project discovery. Samples and quartiles are retained; small changes within sample variation do not establish a compile-time gain or regression.

## Validation

- Full native library suite: **275 passed, zero failed; five existing manual tests ignored**.
- Writing-guide/tooling suite: **two passed**.
- Seven new tests are included in the native count. They cover zero scalar loads across owned updates/loops with unchanged stores and polls; whole and field aliases after COW; incoming and unknown-call fallbacks; Int/Float/Bool fields, callback mutation and allocation census; every loop cancellation point with exact destructor values/order; first-overflow cleanup; and updates beyond the 16-site inlining budget.
- The fixture passes checkout-compiler check, run (42), and format checks. Targeted Rust formatting, native library type checking and whitespace checks pass.
- Enabled/disabled-promotion artifacts compare outputs, every original cancellation point, destructor traces and failure diagnostics. Allocation tracking checks success, cancellation and failures for leaks, double releases and layout mismatches.

## Protocol and preserved baseline

The unchanged `benchmarks/harnesses/gap_fixes.py` builds all four workload/compiler combinations. Each workload uses five fresh-source build samples with rotating compiler order. All builds finish before runtime measurement: two warmups followed by 12 measured process invocations, again with rotating compiler order. No validation, profiling or toolchain builds overlap timing. Independent Python checksums validate all 16 workload/compiler combinations with argument counts 0, 1 and 3; every timed output is checked.

Separate post-timing software `cpu-clock` profiles use 999 Hz and 16 checked owned-update invocations for baseline, final Foster, Rust and Swift. Main-loop annotations and summaries are retained; sampled instruction percentages can include skid and are not causal timing estimates.

Machine: AMD Ryzen 5 4500, Ubuntu 22.04 WSL2 x86-64, glibc 2.35. Timed sources, tools, support caches and outputs reside on the native Linux filesystem with a native-only PATH. Rust 1.96.1 uses `-C opt-level=3 -C overflow-checks=yes`; Swift 6.4.3 uses `-O -whole-module-optimization`. Arithmetic stays in range. Foster preserves cooperative cancellation not implemented by these Rust/Swift kernels. These results apply to the measured workloads.

- Baseline compiler SHA-256: `2d9c1e4e4fd9dac22a12a982680c1a3739ff9944d6fdaafc10d6d0e348738fc2`.
- Final compiler SHA-256: `a1b617b064c95f064e7e8629f3af104b0e44109ca34c7b3f816b4148288dfafe`.
- HEAD: `37645179fa5c50b3ae9058ba533490a123b104ff`, plus preserved working changes.
- All **96** starting modified/untracked files remain: **87 byte-identical**, nine integrated intentionally. Three previously clean backend files contain the scalar load/store and builder integration. Prior reports, harnesses, workloads and unrelated compiler changes are unchanged.
- Initial fingerprints, final release-build input hashes, executable/source hashes, commands and all samples are in JSON. Full initial source copies and the independently copied baseline executable remain under ignored `target/research/record-promotion/`.

See [raw measurements, profiles, validation and preservation fingerprints](record-promotion-2026-11-29.json).
