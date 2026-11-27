# Collection-shape proofs across calls

Measured November 27, 2026 on Windows x64, AMD Ryzen 5 4500 6-Core Processor.
[Raw samples, source hashes, and compiler fingerprints](collection-shape-2026-11-27.json)
accompany this report.

## Implementation and safety boundary

Native lowering distinguishes collection header/binding loads from ordinary
element values. Typed primitive element writes preserve the header facts, even
through aliased arguments. Bounded physical write summaries substitute actual
argument storage; parameter names do not imply disjointness. Pointer-element
replacement, overlapping writes, destruction, unknown calls, and callbacks remain
barriers. Reshape effects retain their original checks.

Every ordinary Foster function can poll at entry, so a source `mut` annotation
alone cannot preserve a proof across its call. Small direct leaf unit mutators
can instead select a private native variant. Its ordinary fast body returns a
clear token; its slow entry delegates to the original function and reports that
polling may have run user code. Only the clear-token path reuses a dominating
successful bounds check for the same collection and index. A slow token executes
the original load/check at the original site. Element values always reload.
Failure, cancellation, and source unit-result semantics are preserved.

Selection requires the previous length to remain live across the call already;
it does not extend a register lifetime solely to remove a load. Searches and code
growth are bounded: at most four selected call sites per function and four
variants of at most 256 instructions per module. Unsupported control-flow shapes
fall back conservatively. This is a deliberately limited first implementation,
not general bounds-check elimination across arbitrary calls.

## Baseline and measurement

The baseline is the current compiler preserved before this task, including the
prior uniqueness optimization, storage-hint fix, SSA sealing fix, and preexisting
working-tree changes. Its driver SHA-256 is
`3e5f648f9b0ea2459a98e73785938d4c27301c719bdb6c385968857696f1ad99`.
The final driver SHA-256 is
`e19fc18d74f4936966ae2b9a569ff0653bfd405da0fd337cac440b4bedeeacbe`.
The initial patch, changed-file snapshots, and frozen drivers remain under
`target/research/collection-shape/`. The original unrelated changed files remain
byte-identical to their snapshots; the six overlapping files retain their
existing changes plus this task's additions and formatting.

Both drivers use the unchanged `tools/profiling/uniqueness_compiler.rs`, linked
against release compiler libraries. Ran three batches of:

```text
node benchmarks/harnesses/collection_shape.cjs BEFORE_DRIVER AFTER_DRIVER OUTPUT_DIRECTORY
```

Each batch alternates three warmed native builds and nine execution samples per
variant, with two execution warmups. All executables are built before execution
timing. No tests or other builds overlap these measurements. Every output is
checked. Build timings include Foster compilation and linking with a warmed
native runtime cache; they do not measure rebuilding the Rust compiler itself.
Runtime timings include process startup, output, and cleanup. Each case performs
two million iterations. Pooled medians below contain nine builds and 27 runs per
variant. Batch medians show observable machine drift; these are microbenchmarks.

## Results

| Workload | Baseline runtime | Final runtime | Runtime reduction | Baseline build | Final build | Build change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Direct element update, live length | 30.425 ms | 28.531 ms | 6.22% | 3265.8 ms | 3271.8 ms | +0.18% |
| Aliased arguments, live length | 41.099 ms | 39.595 ms | 3.66% | 3256.4 ms | 3248.2 ms | −0.25% |
| Dead pre-call length | 24.380 ms | 23.881 ms | 2.05% | 3331.7 ms | 3291.5 ms | −1.21% |
| Reshape barrier | 28.536 ms | 28.127 ms | 1.43% | 3203.0 ms | 3235.0 ms | +1.00% |
| Scalar control | 18.228 ms | 18.254 ms | −0.14% | 517.7 ms | 499.6 ms | −3.50% |

The direct-update improvement was 6.40%, 8.09%, and 2.10% by batch. The aliased
case improved 2.76%, 4.97%, and 2.93%. Structural tests verify both select private
checked-index calls. The dead-length case rejects that protocol and also benefits
from ordinary header-cache refinement inside the mutator. The reshape control's
batch improvements were 2.51%, 0.08%, and 0.02%; its pooled result is not evidence
of eliminating a reshape check. Scalar batch results ranged from 1.40% slower to
0.98% faster. There is no material measured build-time penalty in these workloads.

Executable size is unchanged for direct updates, reshape, and scalar; alias and
dead-length cases increase by 512 bytes. Private variants can increase code size
even when a caller ultimately declines guarded reuse. Larger application and
active-embedding performance are not established by this measurement; the slow
poll path adds one delegation frame.

## Validation

Seven targeted tests pass. They cover actual fast-path selection and rejection,
same/distinct aliases, growth/reallocation, whole-binding replacement, nested
pointer-element replacement, borrowed callbacks, different-index bounds failures,
clear-through-alias bounds failures, embedding callbacks that shrink the list,
cancellation, source unit results, and allocation cleanup. Runtime comparisons
exercise optimized/unoptimized native and VM execution. A physical-cache test
also checks overlapping and missing write proofs, destruction, reentry,
scheduling, and ordinary mutable element loads.

The full native suite passes: **223 passed, zero failed, five existing manual
tests ignored** (`cargo test -p foster-compiler-native --lib -- --test-threads=4`).
Both `cargo test --test agent_documentation` tests pass. The final checkout CLI
passes `check`, `run` (result `42`), and `fmt --check` for
`tests/fixtures/programs/native_collection_shape.fos`. Its rebuild also completes
the embedded C bridge and native formatter builds. Native tests use the
workspace-local `FOSTER_NATIVE_CACHE_DIR` to avoid the sandbox's AppData limit.
Changed Rust implementation files pass formatting checks, the benchmark harness
passes `node --check`, and `git diff --check` passes.
