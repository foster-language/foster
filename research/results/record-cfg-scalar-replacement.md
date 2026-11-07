# Scalar replacement across control-flow boundaries

Measured 2026-11-07 on Windows x64 (10.0.26300), AMD Ryzen 5 4500 6-Core Processor,
Rust 1.98.1 (48a229cea), Cranelift 0.134.3. Both compilers are release builds and
compile identical sources with native optimization enabled.

The baseline is `b1c2a17f9abdbb5cbc4d31de310394ef51bb8211`, including borrowed-method
inlining and [block-local scalar replacement](record-scalar-replacement.md). The changed
compiler extends escape components and field snapshots through SSA block parameters,
branch joins, and loop backedges.

## Native execution

All workloads run 2,000,000 outer iterations. Medians use nine alternating execution
pairs after two warmups per executable. Every execution checks its checksum.

| Workload | Before median ms | After median ms | Speedup | Runtime reduction |
| --- | ---: | ---: | ---: | ---: |
| Temporary record, branch mutation | 443.060 | 305.496 | 1.450x | 31.0% |
| Temporary record, three inner-loop updates | 863.934 | 726.190 | 1.190x | 15.9% |
| Alternative constructors at a join | 440.732 | 304.263 | 1.449x | 31.0% |
| One record reused across a loop | 159.281 | 159.448 | 0.999x | -0.1% |
| Already-scalarized fresh-record control | 156.986 | 153.859 | 1.020x | 2.0% |
| Scalar-loop control | 151.828 | 152.373 | 0.996x | -0.4% |

The three temporary-record ranges do not overlap. Branch mutation was 429.9–470.2 ms
before and 292.5–329.5 ms after; inner-loop mutation was 847.2–888.6 ms before and
712.9–766.6 ms after; constructor joins were 428.4–447.2 ms before and 290.6–347.9 ms
after. The reused-record and control ranges overlap.

The branch and join workloads alternate paths each iteration. The inner-loop case
constructs one record per outer iteration, updates it three times through a loop
backedge, then reads its fields. The reused-record case removes an allocation made
only once and has no measurable runtime improvement here. The fresh-record control
was already eliminated by the baseline pass. These are selected microbenchmarks on
one machine; they do not establish an application-wide speedup or VM timing improvement.

## Warm native builds and executable size

| Workload | Before build ms | After build ms | Before bytes | After bytes |
| --- | ---: | ---: | ---: | ---: |
| Branch mutation | 461.845 | 445.643 | 398336 | 396288 |
| Inner-loop mutation | 449.242 | 449.418 | 398336 | 396288 |
| Constructor join | 450.541 | 456.055 | 398336 | 396288 |
| Reused record | 446.793 | 475.510 | 397824 | 395776 |
| Fresh-record control | 473.926 | 472.744 | 395776 | 395776 |
| Scalar-loop control | 480.076 | 462.281 | 394752 | 394752 |

The four newly eligible cases shrink by 2048 bytes; control sizes are unchanged.
Three alternating warm build pairs range from 3.7% lower to 6.4% higher. These end-to-end
build timings include startup, checking, shared optimization, native preparation,
entry-shim compilation, and linking; they do not isolate optimizer cost. More samples
and compiler-phase profiling would be needed to attribute the build-time variation.

## Implementation and correctness

The pass first connects constructor values, moves, owned move-outs, copy-on-write
aliases, and all incoming block-parameter arguments into components. Every definition
and use in a component must be eligible before any member is removed. This handles
cyclic loop phis without guessing their contents from a single predecessor. An unknown
incoming definition, unavailable seed, mismatched nominal type, or escaping use keeps
the entire connected component.

Each eliminated record parameter receives one additional scalar block parameter per
field. Both arms of every branch and every jump supply the source record version's
field snapshots, in layout order. Parameters are allocated before rewriting blocks,
so backedges, parallel transfers, and block numbering do not depend on traversal order.
Constructors and field stores snapshot their scalar sources, and moves/copy-on-write
operations retain independent field maps. Structurally unreachable continuations after
returns do not contribute edge state; their dead terminators become unreachable.

The previous limits remain: complete non-generic records, no destructor, at most 32
fields of type `()`, `Bool`, `Int`, `Float`, `CodePoint`, or `Byte`, and a 4096-entry
field-state budget per function. CFG parameters count toward that budget and the VM
register-space guard. References, captures, aggregate storage, remaining calls,
caller-backed storage, and direct cross-block uses outside explicit SSA edges remain
conservative. There is no interprocedural escape analysis or partial materialization
of a component on its escaping paths.

Eliminated record IDs remain Unit placeholders until ordinary scalar cleanup. The
pass verifies SSA and rebuilds logical flow, storage, projections, and cleanup evidence.
Surviving shapes, places, and reference bindings must retain their previous contracts.

Validation:

- All 13 scalar-replacement integration tests pass. Optimized and unoptimized VM
  executions include serialization round trips; native preparation checks both modes.
  New cases cover diamonds, alternate constructors, nested loops, loop-carried field
  mutation, swaps, replacement, early returns, break/continue, scalar-source snapshots,
  all supported field representations, escaping and unknown incoming paths, checked
  failure paths, and CFG state budgets.
- All 289 compiler-core tests pass, including reversed block numbering and the VM
  register-limit fallback.
- The native suite passed 90 tests, and the updated cancellation regression passed
  its targeted rerun: all 91 enabled native tests are validated. One existing profiling
  test remains ignored by default. The cancellation fixture now has a managed field
  so its live-owner premise survives optimization; its query bound and cleanup
  assertions are unchanged.
- The new native allocation regression checks branch, inner-loop, and constructor-join
  cases with ten outer iterations: ten allocations without optimization and zero with
  optimization. A swap case checks two allocations versus zero. Outputs and complete
  reclamation are checked in both modes. These are test allocation counts, not a paired
  allocation census of the frozen optimized compilers or a measure of all host memory.
- Native failure cleanup also passes with a scalarized record carried through a loop
  alongside a retained managed owner.
- Both agent-documentation tests pass. New Foster sources pass checking and formatting;
  targeted Rust formatting, harness syntax, and diff checks pass.

## Reproduction

Freeze release compilers for the baseline and changed source, then run from the root:

```text
node benchmarks/harnesses/record_scalar_replacement.cjs BEFORE_COMPILER AFTER_COMPILER target/research/record-cfg/run --cfg
```

The harness builds an untimed artifact per variant, collects three alternating warm
build pairs, finishes every build, then performs the execution warmups and nine
alternating execution pairs. Validation and release-compiler builds finished, and the
editor check was stopped, before this run; those jobs did not overlap the recorded
pairs. Timings include process startup, printing, and cleanup, using the normal supported
runtime. The runtime cache for this run was `target/research/record-cfg/runtime-cache`.

[Raw samples](record-cfg-scalar-replacement.json) retain platform, compiler hashes,
source hashes, checksum expectations, all timings, executable sizes, and artifact paths.
Generated inputs and binaries remain under ignored `target/research/record-cfg/`.

- Before compiler SHA-256: `34c157ce757c4e746407222fe523366dcd7ca5b7050e4e15de2512d49b45ecee`
- After compiler SHA-256: `dcc63d311b0577f7111cbebf962addf24714d2f665a5d8adc06ba765acad19e3`
