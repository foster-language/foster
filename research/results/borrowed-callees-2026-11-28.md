# Retain/release elision in borrowed record calls

Measured November 28, 2026 on Windows x64 (10.0.26300), AMD Ryzen 5 4500
6-Core Processor, Rust 1.98.1. [Raw samples and source fingerprints](borrowed-callees-2026-11-28.json).

## Implementation

Optimized native lowering can pass a non-owning record view into a private
read-only callee instead of retaining an owned ABI snapshot and releasing it
inside the callee. The ordinary body and public ownership ABI remain available.
The proof requires an independent caller owner in the call's failure cleanup,
while the snapshot itself is transferred exactly once into the call. That owner
keeps all views alive until the call returns or unwinds.

The callee must have one borrowed concrete record argument, scalar remaining
arguments, no captures and a scalar result. Aliases are followed through moves
and every incoming CFG edge, including the implicit entry edge. Allowed work
includes scalar field reads, branches, scalar computation, polls and direct
calls to independently verified scalar-only functions. Private bodies omit
retains, normal releases and failure releases for these views. Drop sites keep
their failure-observation boundaries, and all original cancellation polls stay
in place. Since the caller owner remains live, every omitted release was
non-final; the caller's final release and destructor order do not move.

Mutation, publication, indirect callbacks, managed field reads/results, unknown
operations, address-taken or mutable homes and interface views prevent this
proof. ABI adapters and implicit receivers without an exact logical parameter
mapping are excluded. Stack, inline, arena and in-place placement plans keep
their existing protocol. Only non-failing constants may intervene between the
caller snapshot and its call. The proof does not grant uniqueness to a view,
replace the existing copy/drop transfer pass, or weaken copy-on-write checks.

Selection is limited to 16 private bodies, each with at most 16 blocks and 256
instructions. Scalar call proofs start unknown, grow for at most eight rounds
and do not assume recursive or unknown callees are safe. Private bodies are
appended after existing ordinary and placement variants to preserve their
placement. Unoptimized compilation retains the ordinary lowering.

## Preserved baseline

The baseline is the exact starting checkout at
`37645179fa5c50b3ae9058ba533490a123b104ff` plus all existing uncommitted work,
including collection-shape and index-range proofs, CFG uniqueness, forwarding
fixes and private unique-owned callee variants. Initial dirty-file copies and
SHA-256 fingerprints were saved before editing. A fresh release driver was
linked from that checkout before implementation.

The unchanged `tools/profiling/uniqueness_compiler.rs` drives both compilers:

- Baseline SHA-256: `c62e21c257bdda11b54ab282a8943b538130a7dfd8b23e91fb389247cb0ba377`.
- Final SHA-256: `01e6a8932129cc3cc0881c109a175ca739e4d2f8638ac904e3be2be640c3b72e`.

Frozen compilers, initial sources, code-generation probes and validation logs
remain under ignored `target/research/rc-flow/`. Historical reports are unchanged.
Test instrumentation was expanded after freezing the final release driver;
there were no subsequent production-code changes.

## Measurement and results

`benchmarks/harnesses/borrowed_callees.cjs` runs three alternating warmed
native-build pairs and nine alternating execution pairs per batch, with two
runtime warmups. Three complete batches provide nine build and 27 execution
samples per compiler/workload. The table uses pooled medians. All builds finish
before each runtime phase; no builds or validation tests overlap execution
measurements. Every executable result is checked.

The three new read/callback workloads use 20 million iterations. Existing
branch, loop, unique-callee, guarded-range and scalar controls use two million.
Runtime includes process startup, output and cleanup. Native-build timing
includes Foster compilation, preparation, code generation and linking against
a warm runtime cache; it does not measure rebuilding the Rust compiler itself.

| Workload | Baseline ms | Final ms | Runtime speedup | Native-build change |
| --- | ---: | ---: | ---: | ---: |
| `borrow_branch` | 217.960 | 94.158 | 2.315x | -0.35% |
| `borrow_call` | 217.767 | 73.818 | 2.950x | +0.34% |
| `borrow_callback` | 278.129 | 279.218 | 0.996x | -0.25% |
| `record_flow_branch` | 197.073 | 197.315 | 0.999x | -0.57% |
| `record_flow_loop` | 20.598 | 20.340 | 1.013x | +0.38% |
| `record_unique_call` | 23.294 | 23.206 | 1.004x | -0.26% |
| `range_guarded` | 29.953 | 30.235 | 0.991x | +0.17% |
| `scalar` | 19.272 | 18.835 | 1.023x | -0.45% |

The target branch read improves **2.315x**, reducing elapsed time **56.8%**.
The read through an eligible scalar call improves **2.950x**, reducing elapsed
time **66.1%**. Per-batch speedups were 2.303–2.334x and 2.862–3.006x,
respectively. Their median native-build changes are **-0.35%** and **+0.34%**;
all measured build changes are within **0.6%**.

Every control's PE `.text` section is byte-identical between baseline and final
in all three batches, including callbacks, prior branch/loop gains, unique
callees, guarded ranges and scalar code. Their small runtime differences are
measurement variation, especially for the roughly 20–30 ms controls; they are
not claimed as additional optimizations or regressions. Both optimized target
cases have changed machine code. These are focused microbenchmarks, not an
application-wide speedup estimate.

## Validation

- `cargo test -p foster-compiler-native --lib borrowed_callees -- --test-threads=3`:
  6 passed. Tests verify private-call selection and zero reference-count atomics
  in the private body, CFG alias joins, rejection of mutable/captured homes,
  callbacks and managed results, and the need for an independent caller owner.
- Native/VM comparisons cover both optimization modes and allocation reclamation.
  Cancellation is injected at every observed poll, with allocation checks after
  each execution. Optimized lowering with and without ownership optimization
  preserves identical poll counts, output and destructor order. Checked-overflow
  tests exercise failing scalar helpers and verify ordered cleanup without leaks.
- `cargo test -p foster-compiler-native --lib -- --test-threads=4`:
  **257 passed, 0 failed, 5 manual profiling tests ignored** (771.87 seconds).
  This includes the previous uniqueness, forwarding, shape/range, callback,
  cancellation, storage and embedded-bridge coverage.
- `cargo test --test agent_documentation`: **2 passed, 0 failed**.
- The rebuilt checkout CLI checked, formatted and ran the new fixture and three
  benchmarks. Results were 42, 4150000, 4200000 and 4200000. A separate optimized
  native CLI build of the fixture returned 42.
- Rust formatting, harness syntax and `git diff --check` passed.

Native validation used `target/uniqueness-runtime-cache`. All validation ran
outside benchmark execution timing.

Preservation fingerprints confirm the earlier ownership, forwarding, scalar,
shape/range implementations, fixtures, benchmarks and historical reports retain
their starting contents, except for the necessary integration edits to
`native.rs`, `lowering.rs`, `physical.rs` and `runtime.rs`, and documentation
additions. New tests, benchmarks and this report are separate files.
