# Investigations and measurement evidence

`experiments/` contains diagnostic tools tied to particular investigations, such
as native route inspection and cancellation ablation. `results/` contains saved
reports, raw samples, profiles, and interpretation limits. Routine harnesses and
workload sources live under [benchmarks](../benchmarks/README.md).

These reports describe the recorded revision and machine. Their paths, compiler
hashes, and measurements are evidence from that run; they do not establish current
performance or the language contract. Use [documentation](../documentation/README.md)
and tested source for current behavior. Some older experiments require retained
objects, a matching compiler revision, Windows-specific tools, or sibling projects.

The standalone [Foster lexer prototype](experiments/lexer/README.md) also lives
here. Its package tests cover scanning independently of the production Rust lexer.

| Investigation | Evidence |
| --- | --- |
| Private owned-record scalar fields | [Write-through promotion, alias/cancellation validation and paired benchmarks](results/record-promotion-2026-11-29.md) |
| Remaining owned-update arithmetic gap | [Profiles, exact quotient proofs, validation and paired benchmarks](results/owned-gap-2026-11-29.md) |
| Unique owned-callee inlining | [Ownership/failure preservation and paired current-compiler comparison](results/unique-inlining-2026-11-29.md) |
| Foster runtime and compiler gaps | [Profile-guided fixes with paired Foster, Rust and Swift measurements](results/gap-fixes-2026-11-29.md) |
| Failure-state handles, selective caching, and actor follow-up | [Reports and raw samples](results/failure-cache/README.md) |
| Native storage/cleanup | [Cleanup comparison](results/native_cleanup.md) |
| Native allocator | [Production mimalloc default and fresh Taker comparison](results/taker-mimalloc-default.md), [isolated System/mimalloc timings, memory, and profiles](results/taker-mimalloc.md) |
| Inline native polling | [Inactive fast path, preservation tests, Taker timings, and new hotspots](results/taker-inline-poll.md) |
| Failure observation and scheduling | [Separate state, preservation tests, Taker timings, and hotspots](results/taker-failure-scheduling.md) |
| Specialized actor budgets | [Coroutine-only scheduling path, cancellation/fairness tests, and paired Taker comparisons](results/taker-actor-budget.md) |
| Ordinary Taker regression | [Deterministic failure cleanup, independent-build comparison, and actor preservation](results/taker-actor-regression.md) |
| Native runtime and polling | [Runtime profile](results/native-runtime-profile.md), [status reuse](results/native-poll-status-reuse.md) |
| Native compilation routes | [Route analysis](results/native_route_analysis.md) |
| Compiler/optimizer cost | [Compiler measurements](results/compiler-optimizer.md) |
| Borrowed method inlining | [Paired runtime/build measurements](results/method-inlining.md) |
| Temporary record scalar replacement | [Escape analysis, allocation census, and timings](results/record-scalar-replacement.md) |
| Record scalar replacement across control flow | [Branch/loop/join correctness and paired timings](results/record-cfg-scalar-replacement.md) |
| Native record uniqueness | [Final compiler runtime and build-time comparison](results/uniqueness-final-2026-11-26.md), [original proofs and paired timings](results/uniqueness-2026-11-26.md), [storage-hint and embedded-build validation](results/uniqueness-validation-2026-11-26.md) |
| Collection-shape proofs | [Preservation across calls, safety tests, and paired benchmarks](results/collection-shape-2026-11-27.md) |
| Uniqueness through control flow | [Branch, loop, and owned-call proofs with paired measurements](results/uniqueness-flow-2026-11-27.md) |
| Caller-provided native result storage | [Fresh owned records, preservation tests, and paired benchmarks](results/native-result-storage.md) |
| Managed caller-provided result storage | [Managed cleanup, locality boundaries, allocation census, and Taker/Java control comparison](results/managed-result-storage.md) |
| Local inline aggregate fields | [Contiguous parent/child storage, boundary tests, and paired benchmarks](results/native-inline-aggregates.md) |
| Fresh native Foster versus Java Taker | [Committed 4c3064a comparison and raw samples](results/taker-java-4c3064a.md) |
| Taker after the latest native fixes | [Fresh Java comparison, exact-code controls, allocation census, and remaining hotspots](results/taker-java-latest-fixes-2026-11-09.md) |
| Managed parser intermediates across calls | [Bounded caller regions, cleanup preservation, allocation savings, and fresh Java comparison](results/taker-java-call-regions-2026-11-10.md) |
| Current native Taker hotspots | [Exact-code self sampling at 4c3064a](results/taker-hotspots-4c3064a.md) |
| Library algorithms | [Collection measurements](results/library-algorithms.md) |
| Owned forwarding regressions | [Polling-preserving identity inlining, adjacent scalar forwarding, and final baseline comparison](results/forwarding-fix-2026-11-27.md) |
| Unique owned arguments in callees | [Bounded private variants, alias/callback/cancellation tests, and comparison against the preserved current compiler](results/unique-callees-2026-11-28.md) |
| Index ranges across calls | [Guarded bounds-check elimination, alias/callback/reshape coverage, and current-compiler comparison](results/index-ranges-2026-11-28.md) |
| Borrowed record retain/release elision | [Private read-only bodies, alias/callback/cancellation coverage, and preserved-current-compiler comparison](results/borrowed-callees-2026-11-28.md) |
| Embedded library | [Bundled-library comparison](results/bundled-library.md) |
| LSP | [Snapshot comparison](results/lsp-snapshots.md), [library comparison](results/lsp-libraries.md), [earlier investigation](results/lsp-performance.md) |
| Application parsing | [Cursor/ASCII optimizations and scalar counts](results/taker-cursor-access.md), [Fresh native/Java comparison and diagnostics (2026-11-08)](results/taker-refresh-2026-11-08.md), [Inactive-cancellation fast path](results/taker-inactive-cancellation.md), [current comparison and hotspots](results/taker-current-profile.md), [context arguments across calls](results/taker-context-arguments.md), [CFG poll coalescing](results/taker-poll-placement.md), [context reuse across polls](results/taker-frame-context.md), [profile-driven native Taker fix](results/taker-native-context-profile.md), [scalar-replacement comparison](results/taker-runtime-scalar-replacement.md), [original comparison](results/taker-runtime.md) |

Start new local investigations under ignored `target/research/<name>/`. Build all
variants before measuring and avoid running builds or correctness tests during
timing. Retained reports should identify the question, revisions/hashes, workload,
hardware/OS/toolchain, timing boundary, warmups/repeats, correctness checks,
results, and limitations. Keep a report beside its supporting JSON; avoid committing
executables, object files, caches, dependency trees, or bulk profiler captures.
