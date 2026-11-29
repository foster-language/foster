# Proven-unique owned callee inlining — 2026-11-29

Bounded native inlining removes the private owned-updater call while preserving the existing uniqueness proof, ownership transfer, cancellation polls and failure cleanup. The owned-update workload takes **8.0% less runtime** (147.83 → 136.04 ms). Its warm application build time changes by **−0.27%**, within observed build variation. This narrows the gap; it does not eliminate it: final Foster remains 1.65× Rust and 1.62× Swift on this workload.

## Implementation and safety

The existing call-site uniqueness analysis must prove an explicitly transferred owned argument unique. The new planner then reuses entry uniqueness and retain/release analysis to admit one concrete owned record, scalar extra parameters, scalar field updates, checked scalar leaf calls, and returns of the same ownership token. It accepts only copy-on-write checks already proved unnecessary and ownership operations already proved transferable or redundant.

Inlining is bounded to acyclic bodies of at most eight blocks and 32 instructions/terminators, with 16 unique inline sites per caller. Aliasing uses, callback parameters or invocation, managed-field updates, allocation, loops, captures, interface layouts and unsupported ownership effects keep their existing calls. Ordinary entry points and callable wrappers remain available.

Every original poll and checked operation remains. Failure edges release the transferred callee owner before remaining caller owners; addressable caller homes retain their reload behavior. Successful returns join through the normal result-registration path. No cancellation or overflow checks are removed.

## Runtime

Median elapsed milliseconds, including process launch, for 20 million iterations. Positive reduction means faster.

| Workload | Baseline Foster | Final Foster | Runtime reduction | Rust | Swift |
|---|---:|---:|---:|---:|---:|
| scalar | 89.156 | 89.117 | 0.04% | 75.836 | 78.094 |
| borrow_branch | 200.939 | 200.905 | 0.02% | 124.645 | 81.028 |
| owned_update | 147.831 | 136.038 | 7.98% | 82.569 | 83.902 |
| vector_update | 142.544 | 141.317 | 0.86% | 97.299 | 99.418 |

Scalar, borrowed-branch and vector-update executables are byte-identical between Foster versions. Their timing changes are noise, not optimization gains. Owned-update samples show a late speed shift also visible in Rust controls; rotating compiler order limits directional bias, but these medians are a local measurement rather than a confidence interval. Raw samples and runtime quartiles are retained in the accompanying JSON.

## Application compile time

Fresh entry modules, warmed runtime support and OS caches; median of five builds in milliseconds. Positive change means slower. These figures exclude compiler self-build, initial runtime-cache population and CLI project discovery: both Foster versions use the same standalone compiler API driver.

| Workload | Baseline Foster | Final Foster | Change | Rust | Swift |
|---|---:|---:|---:|---:|---:|
| scalar | 1918.659 | 1917.030 | -0.08% | 104.337 | 374.873 |
| borrow_branch | 1915.947 | 1941.036 | +1.31% | 114.442 | 391.960 |
| owned_update | 1894.294 | 1889.159 | -0.27% | 110.349 | 384.413 |
| vector_update | 1911.693 | 1918.868 | +0.38% | 142.245 | 501.319 |

No material compile-time change is established by these samples.

## Evidence and protocol

Disassembly of owned-update main contains `foster_unique_1410_0` in the baseline and no private updater call in the final executable. Separate software CPU sampling (999 Hz, eight checked invocations, after timing completed) places 61.21% of baseline samples in that updater and 34.39% in main; final main accounts for 95.01%. This confirms the call disappeared; the updater’s arithmetic remains in main, so its former sample share is not the saved runtime.

The unchanged `benchmarks/harnesses/gap_fixes.py` builds all four languages before runtime measurements. Each workload uses two runtime warmups and 12 measured runs with rotating compiler order. Independent Python checksums validate all four workloads and compiler variants with argument counts 0, 1 and 3; every timed invocation is checked again. Sources, commands, checksums, tool versions, all samples and CPU reports are in the JSON.

Measurements ran on an AMD Ryzen 5 4500, Ubuntu 22.04 WSL2 x86-64, glibc 2.35, with sources, tools, caches and output on the native Linux filesystem and a native-only PATH. Rust 1.96.1 uses `-C opt-level=3 -C overflow-checks=yes`; Swift 6.4.3 uses `-O -whole-module-optimization`. Arithmetic stays in range. Foster retains cooperative cancellation; these Rust and Swift programs do not implement equivalent polling. These are workload comparisons, not language-wide rankings.

The frozen baseline includes all changes present when this request began, including the previous borrowed-inlining and shared-scheduling fixes. It is not the older baseline from previous reports.

- Baseline driver SHA-256: `cbc72fc8e0c57fe191725c5c56126bad67f5104cf8722d9aad027aa8618372cd`.
- Final driver SHA-256: `9e1b3947f27934044ec5a39ec33713e98d0b92d0e52634f9786162b53e801c78`.
- Starting HEAD: `37645179fa5c50b3ae9058ba533490a123b104ff`, plus the preserved working changes.
- All 85 starting changed/untracked files remain: 78 byte-identical, seven integrated intentionally. Initial hashes and final build-source hashes are recorded in the JSON. The baseline binary and full initial source copies remain under ignored `target/research/unique-inlining/`.
- The release build preceded final test-only edits; production code is unchanged from the timed build. Build-input and final-source hashes are retained separately.

## Validation

- Native library suite: **264 passed, zero failed, five existing manual profiling tests ignored**.
- Writing-guide/tooling suite: **two passed**, including successful embedded C bridge rebuild.
- Six new tests are included in the native count: code-generation eligibility and site budget, aliases/callbacks/managed fields/allocations, cancellation at every original poll, destructor order and allocation census, owned-result caller cleanup, and checked scalar-helper failure.
- Both new Foster fixtures pass checkout-compiler check, run (42), and format checks. Targeted Rust formatting, native library type checking and whitespace checks pass.

See [raw measurements and preservation fingerprints](unique-inlining-2026-11-29.json).
