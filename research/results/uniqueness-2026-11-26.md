# Native record uniqueness

Measured November 26, 2026 on Windows x64 (10.0.26300), AMD Ryzen 5 4500
6-Core Processor. Both versions use release compiler libraries and native
optimization. [Raw samples, compiler/source fingerprints and validation](uniqueness-2026-11-26.json)
accompany this report.

The subsequent [validation investigation](uniqueness-validation-2026-11-26.md)
resolves the storage-hint failure and embedded C bridge build limitations
recorded below.
The [final compiler rerun](uniqueness-final-2026-11-26.md) reports runtime and
compile-time impact after those fixes, against the same preserved baseline.

## Change and baseline

The baseline includes the working tree's existing native loop/overflow changes,
including its untracked `row_search.rs` and `overflow_branch.rs`. Those changes
were preserved. A source archive plus the initial working-tree patch and both
untracked files was retained under `target/research/uniqueness/baseline-src`.
The baseline driver was linked before editing the native compiler.

The changed compiler proves physical uniqueness within a native SSA block for
fresh records, successful owned copy-on-write results, and verified ownership
transfers. Scalar field accesses preserve the proof; unknown uses discard it.
Address-taken and mutable-parameter homes are excluded. Facts do not cross CFG
edges. Proven sites forward the original pointer instead of emitting the
reference-count load, branch, and detach path.

The existing adjacent copy/drop counter-pair pass now also crosses a bounded
sequence of reviewed non-failing scalar instructions. It rejects normal ownership
actions in their metadata, including implicit destruction when a scalar result
replaces a managed home. Calls, polls, memory accesses, checked arithmetic and
drops remain barriers. Neither final cleanup nor destructor timing changes.

## Method

[`uniqueness_compiler.rs`](../../tools/profiling/uniqueness_compiler.rs) calls the
ordinary native-build API, excluding CLI/project-resolution and embedded-tool
startup. Identical driver source was linked against each compiler version.
This avoids an unrelated CLI build bottleneck; these build times are compiler-library
plus Rust entry-shim/link times, rather than full CLI build times.

[`uniqueness.cjs`](../../benchmarks/harnesses/uniqueness.cjs) uses 2,000,000 outer
iterations per workload. All binaries are built before execution timing. Build
medians use three alternating pairs after runtime-cache warmup; execution medians
use nine alternating pairs after two warmups. Every checksum is checked. No other
agent build or test ran during measurement. Timings include process startup,
printing and cleanup, with ordinary polling and cancellation enabled.

```text
node benchmarks/harnesses/uniqueness.cjs BEFORE_DRIVER AFTER_DRIVER OUTPUT_DIRECTORY
```

## Results

| Workload | Before ms | After ms | Speedup | Runtime reduction |
| --- | ---: | ---: | ---: | ---: |
| Fresh managed record, four mutations | 205.553 | 193.185 | 1.064x | 6.02% |
| Unknown returned record, four mutations | 207.600 | 195.133 | 1.064x | 6.01% |
| Reused-record control | 17.913 | 17.931 | 0.999x | -0.10% |
| Scalar control | 17.291 | 17.367 | 0.996x | -0.44% |

Fresh-record execution ranges were 204.158–206.691 ms before and
192.617–194.123 ms after. Returned-record ranges were 206.335–252.384 ms before
and 194.041–195.459 ms after. The positive workload ranges do not overlap;
both control ranges overlap. These are selected microbenchmarks on one host,
not a general application speedup.

| Workload | Before build ms | After build ms | Before executable bytes | After executable bytes |
| --- | ---: | ---: | ---: | ---: |
| Fresh managed record | 498.605 | 482.239 | 764416 | 763392 |
| Unknown returned record | 477.954 | 471.972 | 764416 | 763904 |
| Reused record | 477.696 | 478.265 | 761344 | 761344 |
| Scalar | 473.562 | 468.746 | 761344 | 761344 |

Three end-to-end build samples do not isolate the pass's analysis cost or
establish a compiler-throughput improvement. The execution result primarily
measures copy-on-write check removal; it does not independently quantify the
extended counter-pair pass's contribution. No allocation reduction is claimed.

## Validation and limits

- The final Cargo native test invocation passed 18 targeted tests covering
  uniqueness, retained aliases, loop boundaries, counter-pair barriers, ownership
  verification, destructor order, failure cleanup and cancellation sweeps.
- A physical-IR comparison with the new optimization disabled verifies fewer
  atomic reference-count loads, independently of elapsed-time measurements.
- All 31 fenced programs in `writing-foster.md` returned 42 through the current
  core/VM libraries in both optimization modes. Foster fixture/workload formatting,
  changed Rust formatting, harness syntax and `git diff --check` passed.
- A broader native test run encountered
  `native_lowering_uses_shared_places_independently_of_allocation_hints` failing
  at `grapheme_end optimize=false`. The same failure was reproduced against the
  preserved baseline native source. It occurs before the new lowering pass.
  The remaining broad run was interrupted; no full-suite pass is claimed.
- `cargo test --test agent_documentation` did not reach its tests: the embedded
  C bridge build remained unfinished after more than ten minutes. That build was
  stopped before timing. The original baseline CLI build stalled at the same
  embedded-tool step. The guide example checks above are supplementary and do
  not replace the uncompleted CLI/repository-example portion of that target.
