# Private callees for proven-unique owned records

Measured November 28, 2026 on Windows x64 (10.0.26300), AMD Ryzen 5 4500
6-Core Processor, Rust 1.98.1. [Raw samples and fingerprints](unique-callees-2026-11-28.json).

## Implementation

Direct calls can select a private callee body whose consumed record parameter is
known physically unique. The caller must prove uniqueness at that instruction,
transfer the actual ownership token, and pass it only once. Seeding that
parameter at the private entry lets the existing forward must-analysis remove
copy-on-write reference-count checks and detach paths until a normal proof
barrier invalidates the fact. This introduces no runtime dispatch check.

Checked entry points and public ABIs remain available. Borrowed parameters,
indirect calls, addressable homes, retained aliases and captures receive no new
exclusivity assumption. A callback that does not alias the record can coexist
with a proof; capturing or borrowing the record retains the existing barriers.
Recursive calls require a proven token at their own call site.

Selection requires both a proven call-site demand and additional removable
copy-on-write sites compared with ordinary lowering. It considers the first four
parameter positions and selects at most one per callee, with at most 16 callees
per module. Candidate bodies have at most 16 blocks and 256 native-IR
instructions. A selected callee gets a private context body and a matching
regional body when the existing regional ABI applies. There are no combinations
of multiple unique parameters. Ordinary bodies stay in their original order;
private bodies are appended. Variants use the existing loop-optimization and
lowering pipeline. Result-placement calls keep their existing path.

The original ownership plans, entry/loop polls, context and regional argument
order, failure propagation, destructors and public function pointers are
unchanged. Ordinary uniqueness plans are computed once and shared by selection
and lowering. Specialized entry plans are separate.

## Baseline and methodology

The baseline is the exact starting checkout at
`37645179fa5c50b3ae9058ba533490a123b104ff`, including the checked-record-loop
optimization and **all pre-existing uncommitted changes**: CFG/call-result
uniqueness, forwarding inlining, scalar store/load forwarding, tests and reports.
It was reconstructed in an isolated archive checkout with the preserved files
overlaid and verified against their initial SHA-256 hashes. The older frozen
forwarding driver predates the checked-record-loop commit; exploratory runs using
it are excluded.

Release driver SHA-256:

- Baseline: `7358124d9ce353a2e56f7933c35f7279b6e50b13b04f848f74ce6b143478836a`.
- Final: `60805a8e4bc698f8b02040aab86c936b0e7c0b1a2e2d38592827f4732f7f510e`.

Both drivers use the unchanged `tools/profiling/uniqueness_compiler.rs` and the
ordinary optimized native-build API. `benchmarks/harnesses/unique_callees.cjs`
uses three alternating warmed build pairs and nine alternating execution pairs
per batch, following two execution warmups. Three batches provide nine build
and 27 runtime samples per compiler and workload. All outputs are checked.
Builds precede each runtime phase; no correctness tests or other builds overlap
the final measurements. Executables are optimized and uninstrumented.

The full eight-case suite uses two million iterations. Because process startup
is substantial in its shorter cases, the two new mutating-callee workloads were
also measured in three batches at 20 million iterations. Set
`FOSTER_UNIQUE_BENCH_ITERATIONS=20000000` and select `record_unique_call` and
`record_unique_call_alloc` as trailing harness arguments to reproduce those runs.
Frozen drivers, the isolated baseline tree, source snapshots and diagnostic
objects remain under ignored `target/research/unique-callees/`.

## Results

Pooled runtime medians, including process startup, output and cleanup. Positive
runtime reduction means faster; positive native-build change means slower.

| Mutating callee, 20 million iterations | Baseline ms | Final ms | Runtime reduction | Native-build change |
| --- | ---: | ---: | ---: | ---: |
| Reuse one owned record | 83.244 | 77.751 | **6.60%** | +0.09% |
| Allocate one record per iteration | 2072.482 | 2011.806 | **2.93%** | +1.20% |

Both workloads improved in all three long batches. Reuse reductions were 5.85%,
5.58% and 7.98%; allocating reductions were 2.46%, 0.42% and 5.41%. The allocation
gain is modest and more variable. Both new executables grew by 512 bytes.

The shorter full suite is retained rather than discarding variable controls:

| Workload, 2 million iterations | Baseline ms | Final ms | Runtime reduction | Native-build change |
| --- | ---: | ---: | ---: | ---: |
| Mutating callee, reuse | 24.959 | 24.538 | +1.69% | -1.85% |
| Mutating callee, allocate | 222.174 | 215.159 | +3.16% | -0.63% |
| Loop | 21.209 | 21.301 | -0.43% | +2.03% |
| Branch | 208.630 | 212.255 | -1.74% | +0.93% |
| Forward, allocate | 214.609 | 213.608 | +0.47% | +1.31% |
| Forward, reuse | 20.864 | 21.595 | -3.51% | +0.21% |
| Alias control | 233.998 | 234.473 | -0.20% | -1.74% |
| Scalar control | 20.398 | 20.364 | +0.17% | +0.55% |

The branch and forwarding-reuse controls were investigated because their timings
varied. Their generated native objects are byte-for-byte identical between the
baseline and final compiler (SHA-256 `cf7a370c15a35feb8be1943f545c75cc8d170af018f6ef2876609adec7b0e560`
and `8bfd9f1e95de40c0f7822938712ac439bf9ba53525d8dd825893598fbf14e155`,
respectively). Those short-run timing changes do not demonstrate a native
code-generation regression; the prior optimizations remain present. They also
show why small timing differences should not be treated as precise gains.

Native-build changes range from -1.85% to +2.03% across the complete measurements;
there is no large compile-time penalty on these inputs. These timings include
Foster compilation and linking with a warm runtime cache, not rebuilding the Rust
compiler. Synthetic results do not establish whole-application gains.

## Validation

Six targeted tests pass. They cover actual private call selection and fewer
physical loads, retained physical aliases at the call site, borrowed and aliased
entry rejection, a nonfirst owned parameter, the specialization budget,
callbacks that do and do not alias the record, callbacks inside loops, allocation
reclamation, unchanged success/cancellation poll counts, and callee-before-caller
cleanup. Runtime cases use optimized/unoptimized native compilation with
allocation instrumentation; the alias/callback fixture also runs in both VM
modes.

Validation completed successfully:

- `cargo test -p foster-compiler-native --lib -- --test-threads=4`: 242 passed,
  5 existing manual/profiling tests ignored, 0 failed (837.42 seconds).
- `cargo test --test agent_documentation`: 2 passed, 0 failed.
- After strengthening the callback test to instrument fully optimized SSA as well,
  `cargo test -p foster-compiler-native --lib unique_call -- --test-threads=3`:
  all 6 targeted tests passed again. This test-only extension did not change the
  benchmarked compiler implementation.
- The rebuilt CLI checked, formatted and ran all three new Foster sources;
  the fixture returned 42 and each 100,000-iteration benchmark returned 5000050000.
  A separate fully optimized native CLI build of the callback fixture returned 42.
- Rust formatting, harness syntax and `git diff --check` passed.

Native validation used the workspace-local `target/uniqueness-runtime-cache`.
Preservation hashes confirm that earlier forwarding/scalar implementations,
collection-shape tests, flow sources, historical reports and the checked-record-loop
source remain unchanged. Existing uniqueness logic was extended with call-site
facts and explicit private-entry seeding; it was not replaced.
