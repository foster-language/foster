# Owned forwarding regression fix

Measured November 27, 2026 on Windows x64 (10.0.26300), AMD Ryzen 5 4500
6-Core Processor, Rust 1.98.1. [Raw samples](forwarding-fix-2026-11-27.json).

The preceding [uniqueness-flow measurement](uniqueness-flow-2026-11-27.md)
improved loops and branches but regressed allocating forwarding by 2.16% and
long-lived forwarding by 4.10%. Its implementation, tests, fixtures and historical
samples are preserved. This follow-up retains its CFG and call-result proofs.

## Investigation and fix

Object-code inspection confirmed that the flow proofs removed the expected
copy-on-write check. The long-lived case used a smaller stack frame than the
baseline, so an increased frame was not the explanation. Both forwarding
workloads still executed an ordinary call to an owned identity function, and
reloaded a scalar field immediately after storing it. These observations identify
remaining work; they do not isolate a single machine instruction as the cause of
the earlier timing regression.

Native lowering now recognizes a narrowly verified owned identity: one consumed
record parameter, one block, exactly one entry cancellation poll, an ownership
transfer returning that same record, and no other observable operations or normal
ownership actions. Up to four direct sites per caller inline the transfer and
the original poll. Poll failure releases the transferred argument before the
caller's cleanup, preserving callee-before-caller destruction. The ordinary
failure-propagation boundary remains. Unknown calls, borrowed views, callbacks,
mutating functions, allocations and functions with multiple owners are not
eligible. Public ABIs and uniqueness eligibility are unchanged.

A separate adjacent store/load rule forwards an Int, Bool or Float SSA value
when a scalar field load immediately follows a store to the same SSA record and
field. Physical storage and semantic types must match, and both instructions
must have no normal ownership actions. Boolean byte storage requires the Boolean
semantic tag. Managed fields, contract views, addressable scalar homes and
strided-window replay are excluded. No fact crosses another instruction, call,
aliasing store or block edge. This introduces no new phis or control flow.

Broader reference-cache changes were explored and discarded; they are absent
from the final compiler. The final change leaves the existing loop and branch
uniqueness analysis intact.

## Final paired comparison

The baseline is the preserved release driver from
`dac5dd5cd2b41aefe2af1f69ab4fe014cf4c3022`, SHA-256
`e19fc18d74f4936966ae2b9a569ff0653bfd405da0fd337cac440b4bedeeacbe`.
The final release driver is
`904d312fa54c15266e8cddcc2a83faf3eae25b7ad1811548f465a95fb154bc96`.
The regressed intermediate driver is also retained locally as `regressed.exe`.
Drivers and intermediate artifacts remain under ignored
`target/research/forwarding-fix/`.

Both drivers use the unchanged `tools/profiling/uniqueness_compiler.rs` and the
ordinary optimized native-build API. The unchanged
`benchmarks/harnesses/uniqueness_flow.cjs` executes two million iterations per
workload. Three separate batches provide nine alternating warmed build samples
and 27 alternating execution samples per variant, with two execution warmups per
batch. Every output is checked. All builds precede each runtime phase; no tests
or other builds overlap these final measurements. Earlier exploratory runs,
including one that overlapped compilation, are excluded.

Times below are pooled medians. Runtime reduction is `1 - final / baseline`;
positive build change means a longer native build.

| Workload | Baseline ms | Final ms | Runtime reduction | Native build change |
| --- | ---: | ---: | ---: | ---: |
| Loop | 20.963 | 18.474 | 11.88% | +0.45% |
| Branch | 210.915 | 190.985 | 9.45% | +0.18% |
| Forward, allocate each iteration | 195.596 | 191.588 | 2.05% | +0.17% |
| Forward, reuse one record | 21.489 | 18.340 | 14.65% | -0.34% |
| Alias control | 210.395 | 210.299 | 0.05% | +0.12% |
| Scalar control | 17.233 | 17.237 | -0.02% | -0.20% |

Both forwarding workloads improved in every batch. The allocating gain is small:
individual batch median reductions were 1.07%, 3.05% and 2.94%. Long-lived
forwarding reductions were 15.48%, 14.61% and 14.26%. Alias and scalar controls
are essentially flat. These synthetic workloads include process startup,
printing and cleanup; they do not establish whole-application gains.

Native build timings include Foster compilation and linking with a warmed
runtime cache. Their -0.34% to +0.45% differences show no material compile-time
impact on these inputs; they do not measure rebuilding the Rust compiler.

## Validation

Targeted tests cover exact owned-identity recognition and rejection, the four-site
growth bound, actual call removal, unchanged success/cancellation poll counts,
callee-before-caller cleanup, adjacent scalar load removal without extra block
parameters, and alias/callback/reshape behavior. Runtime checks use optimized and
unoptimized native compilation with allocation instrumentation.

Validation completed successfully:

- `cargo test -p foster-compiler-native --lib -- --test-threads=4`: 235 passed,
  5 existing manual/profiling tests ignored, 0 failed (793.60 seconds).
- `cargo test --test agent_documentation`: 2 passed, 0 failed.
- The rebuilt checkout compiler checked, formatted and ran the uniqueness-flow
  fixture and all five retained record-flow benchmark sources. The fixture
  returned 42; benchmark outputs matched their expected 100,000-iteration sums.
- Rust formatting and `git diff --check` passed.

The full run includes all five new tests and the existing uniqueness, collection
shape, callback, contract-view, polling/fairness and failure-cleanup coverage.
Native tests used the workspace-local `target/uniqueness-runtime-cache`.
Preservation snapshots confirm that the prior uniqueness implementation, tests,
fixtures, harness and historical reports remain byte-identical; only the required
lowering/backend wiring and documentation were extended among preserved files.
