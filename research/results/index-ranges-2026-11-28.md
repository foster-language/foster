# Index-range proofs across guarded calls

Measured November 28, 2026 on Windows x64 (10.0.26300), AMD Ryzen 5 4500
6-Core Processor, Rust 1.98.1. [Raw samples and source fingerprints](index-ranges-2026-11-28.json).

## Implementation

The existing guarded collection-shape protocol now preserves a successful
access's valid index range across eligible direct unit-mutator calls. A later
access may use the same index, a contained constant, or a smaller index proved
by dominating guards. Signed order requires a nonnegative lower index before
it can imply unsigned containment. Boolean normalization and verified SSA
forwarding through block arguments are supported. Distinct mutable reloads do
not acquire the earlier value's range proof.

Guard facts require a dominating branch edge with a single-predecessor
successor. A merged successor does not establish the condition, and the implicit
caller edge prevents an entry backedge from establishing a first-iteration fact. Guard inference
is bounded to 128 blocks, 4096 instructions, 64 relation edges, eight Boolean
wrappers, and 16 candidate prior checks per site. Exceeding a budget discards
guard-derived facts; simple constant containment remains independently valid.
This work requires an earlier successful access; it does not add general loop
induction analysis or remove arithmetic-overflow checks.

The call must still satisfy the existing verified physical write and entry-poll
contract. A clear poll token permits bypassing the redundant length load and
bounds check. A resumed token executes both at their original site. Unknown
callbacks, overlapping shape writes and reshape effects retain the checked
path. Different parameter names do not establish disjointness, and element
values still reload after mutation.

When the post-call length serves only its comparison and private cold error
message, the fast edge needs no cached length or new length phi. The error block
must have exactly one predecessor and remains dominated by the slow load. If
the length has other uses, the existing already-live-length requirement remains.
Existing site/variant budgets, cancellation, failure propagation, source unit
results and public ABIs are unchanged.

## Preserved baseline

The baseline is the exact starting checkout at
`37645179fa5c50b3ae9058ba533490a123b104ff` plus every existing uncommitted change,
including private unique callees, forwarding fixes, CFG uniqueness and previous
collection-shape work. Source snapshots and hashes were saved before editing.
Local compiler release artifacts were freshly rebuilt because the shared cache
still referenced the earlier isolated baseline checkout. A native link-map probe
confirmed the baseline includes the existing private unique-callee body.

Release drivers use the unchanged `tools/profiling/uniqueness_compiler.rs`:

- Baseline SHA-256: `f9ce109d65f70da8a18823869ae2fda2082fad6081a270165cc7f503c86632f3`.
- Final SHA-256: `cf91d8371053e57d50000eb88a99c512bd116eb965cea5cc0dc2fa9b1c6dcbb1`.

Frozen drivers, initial sources, diagnostic artifacts and logs remain under
ignored `target/research/index-ranges/`. Historical measurements are unchanged.

## Measurement and results

`benchmarks/harnesses/index_ranges.cjs` uses three alternating warmed native-build
pairs and nine alternating execution pairs per batch, after two execution
warmups. Three complete batches give nine build and 27 runtime samples per
compiler and workload. Every output is checked. All builds precede runtime
sampling; no correctness tests or other builds overlap measurements.

Pre-entry-edge measurements and interrupted validation runs are excluded.

The three new range workloads run 20 million iterations using
`FOSTER_RANGE_BENCH_ITERATIONS=20000000`; existing controls retain two million.
Times include process startup, output and cleanup. Native-build timings include
Foster compilation and linking with a warm runtime cache, not rebuilding the
Rust compiler. Positive runtime reduction means faster; positive build change
means slower. Values below are pooled medians.

| Workload | Iterations | Baseline ms | Final ms | Runtime reduction | Native-build change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Constant subrange | 20 million | 85.135 | 79.902 | **+6.15%** | +0.23% |
| Guarded subrange | 20 million | 141.989 | 134.671 | **+5.15%** | +0.33% |
| Aliased range case | 20 million | 247.744 | 245.777 | +0.79% | +0.23% |
| Existing shape update | 2 million | 27.629 | 27.777 | -0.53% | +0.14% |
| Existing shape alias | 2 million | 38.669 | 38.899 | -0.59% | +0.09% |
| Dead-length control | 2 million | 23.220 | 23.119 | +0.44% | +0.29% |
| Reshape control | 2 million | 27.679 | 27.438 | +0.87% | +0.10% |
| Scalar control | 2 million | 17.014 | 17.093 | -0.46% | -0.82% |

Constant and guarded subranges improved in every batch. The aliased case is
effectively flat; this is not evidence of a meaningful alias-workload gain.
All controls differ by less than 1% in the pooled results. Native-build changes
range from -0.82% to +0.33%, with no material penalty on these inputs. Synthetic
workloads do not establish whole-application gains.

## Validation

Nine targeted tests pass. They cover unsigned containment, the signed lower
bound requirement, merged and entry-backedge guard rejection, actual guarded-call selection,
absence of new length phis, aliases, element-changing callbacks, callback and
alias reshapes, mutated indices, allocation reclamation, scheduler reentry and
cancellation. A reentrant poll shrinks the list after the prior access succeeds;
optimized and unoptimized executables both report `index 2 is outside 0..2`.
The cancellation run reports `execution cancelled` before the later access.
The Foster fixture and source-level failure cases also run through both VM modes.

The existing nine collection-shape/flow tests passed during implementation.
Final validation completed successfully:

- `cargo test -p foster-compiler-native --lib -- --test-threads=4`: 251 passed,
  5 existing manual/profiling tests ignored, 0 failed (770.86 seconds).
- `cargo test --test agent_documentation`: 2 passed, 0 failed (121.20 seconds).
- All nine targeted range tests passed, including the entry-backedge regression.
- The rebuilt CLI checked, formatted and ran the four new Foster sources.
  The fixture returned 42; each 100,000-iteration range benchmark returned
  5000150000. A native fixture built by the final frozen driver also returned 42.
- Rust formatting, harness syntax and `git diff --check` passed.

Native tests used `target/uniqueness-runtime-cache`. Initial source hashes confirm
that all pre-existing compiler changes remain byte-identical, apart from the
runtime module's registration of the new tests. The prior uniqueness, forwarding,
scalar and collection-shape tests, benchmarks and historical reports are intact.
