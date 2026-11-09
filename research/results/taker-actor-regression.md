# Ordinary Taker: stable cleanup and native code placement

Repeated builds of the same compiler and Taker source produced different native
code. Entry-poll failure cleanup iterated a randomized live-owner hash map,
changing cleanup-call order and register allocation in successful execution.
The fix uses the same deterministic reverse-owner order as instruction-site
failure cleanup and marks actual failure exits cold for Cranelift layout and
register allocation. Actor scheduling, cancellation, and poll placement are unchanged.

Identical ordered physical cleanup plans now share one cold return block per
function. The key includes the exact SSA value or storage home and release
function for every action, in execution order. Homes are reloaded when failure
is taken, including after replacement. Different owners, release functions, or
orders retain separate tails. This removes duplicated cleanup code without
introducing another runtime call.

Native function entries are aligned to 16 bytes. Previously they were tightly
packed, so changes in preceding cold tails changed entry fetch alignment. The
alignment is verified in emitted object symbols in both optimization modes.

## Diagnosis and fix

The preceding actor-budget comparison used seven process forks of one binary
per variant. That sampled execution variability but did not control independent
build variability. Its 2.2–5.7% higher ordinary medians therefore cannot be
attributed solely to actor dispatch.

With the same checked Taker compilation, four fresh native preparations had:

| Artifact | Before: distinct hashes | Fixed: distinct hashes |
| --- | ---: | ---: |
| Rendered native IR | 1 | 1 |
| Physical Cranelift IR | 4 | 1 |
| Native object | 4 | 1 |

The old renderer separately sorted failure releases for display, hiding the
execution-plan difference. Physical IR exposed changed cleanup callees and
argument order; repeated command-line builds also changed register assignments
in `matching_prefix_end`. This was a pre-existing instability exposed by the
actor comparison, not evidence that ordinary inactive Taker began scheduling.

Entry-poll plans now collect live owners in a sorted set and reverse them, as
other instruction failure sites already do. The renderer prints the verified
execution order instead of a separately sorted copy. No runtime fast path is
removed or replaced to obtain reproducibility.

Canonical cleanup alone did not uniformly improve timings in the first paired
run. Inspection also found that actual failure returns were not marked cold.
Both failure-status exits and checked-operation error branches now carry the
cold hint, keeping exceptional cleanup away from successful-path layout and
register priorities. The determinism-only checkpoint is retained in the JSON.
Cold classification improved scanning but left the scalar cases near baseline,
so the final implementation also shares equivalent failure tails. The determinism-only, cold-only, and unaligned shared-tail comparisons are
retained as checkpoints rather than discarded.

Shared tails reduced native `.text` to 364,369 bytes. With entry alignment, the
final Taker native `.text` section is **369,511 bytes**, versus
399,161–399,193 bytes for the ordinary actor-specialized baseline builds: about **7.4% smaller**.
This is the Cranelift-generated code section, not total executable size or heap
usage. The footprint change alone does not establish a runtime speedup.

All six independent fixed benchmark builds, ordinary and actor-wrapped, have
the same native-object hash. All six actor-specialized baseline builds differ. The actor-specialized
baseline and fixed binaries link the **same runtime archive**; the earlier
pre-specialization control has a separate archive. Rust entry sources match
between all three compilers within each mode. Thus the existing specialized actor service,
per-poll worker-probe check, 1,024-poll budget, and cold timer yield are retained.

## Measured results

Times are ns/parse; lower is better. Positive changes mean slower.

| Mode / workload | Pre-specialization | Actor-budget baseline | Fixed | Change vs actor baseline | Change vs pre-specialization |
| --- | ---: | ---: | ---: | ---: | ---: |
| ordinary / literal16 | 1085.6 | 1085.9 | 1103.0 | +1.58% | +1.61% |
| ordinary / integer9 | 912.0 | 925.6 | 921.0 | -0.50% | +0.99% |
| ordinary / scan256 | 20173.4 | 20757.6 | 19937.2 | -3.95% | -1.17% |
| ordinary / trimmed_integer | 5631.9 | 5691.9 | 5557.5 | -2.36% | -1.32% |
| actor / literal16 | 1767.4 | 1709.0 | 1733.3 | +1.43% | -1.92% |
| actor / integer9 | 1478.5 | 1403.5 | 1430.1 | +1.89% | -3.28% |
| actor / scan256 | 42781.5 | 39797.9 | 38733.1 | -2.68% | -9.46% |
| actor / trimmed_integer | 7490.6 | 7227.4 | 7286.8 | +0.82% | -2.72% |

The ordinary scan and trim medians improve by 3.95% and 2.36% against the
actor-budget baseline. Integer parsing improves 0.50%, while literal parsing
remains 1.58% slower. Against the original pre-specialization control, ordinary
scalar medians remain 0.99–1.61% slower; scan and trim are 1.17–1.32% faster.
This does **not** establish complete elimination of the ordinary regression.

All four actor medians remain faster than the pre-specialization control
(1.92–9.46%). Against the immediate actor-budget baseline, scanning improves
2.68%, while the other workloads are 0.82–1.89% slower. Thus the actor-path
gains are retained relative to the original control, but not every preceding
median is preserved. Process ranges overlap; these small differences should
not be interpreted as statistically established effects. All **1,080 measured
checksums** pass across 18 binaries and 54 processes.

## Correctness

**143 Rust tests pass:** the complete native compiler library suite has 117
passing tests and one ignored manual profiler, plus 22 runtime tests, two ABI
tests, and both unchanged agent-documentation tests. The fresh-preparation test
was rerun after formatting the new Foster fixture.

The new fresh-preparation regression fails before the fix. It compares actual
ownership rendering, physical CFGs, and object bytes across eight additional
fresh preparations in both optimization modes, rather than repeatedly emitting
one already-frozen plan. The new execution regression cancels at a loop entry
with three live owners. Both optimization modes release them in `3, 2, 1` order,
retain the cancellation error, reclaim their allocations, and do not invoke the
probe during cleanup. Existing callback, actor isolation, worker-probe, exact
budget rollover, single-worker fairness, and shutdown tests pass unchanged.

A physical-IR regression verifies that actual failure returns are cold while
the successful return remains hot in both optimization modes. It also requires
shared failure predecessors while keeping empty and three-owner cleanup paths
distinct. Runtime cancellation tests verify actual destructor order and reclamation.
An object-level regression checks that all defined function symbols are
16-byte aligned, including in unoptimized output.

The Foster fixture is checked, run, and formatted with the fixed compiler.
Taker's eight regression groups pass in both optimization modes, ordinarily and
inside the one-coroutine wrapper. Rust formatting and whitespace checks pass.
The documentation driver compiles its unchanged test source directly against
the fresh release library/compiler using the method documented in the experiment.

## Measurement method

Baseline: the preceding uncommitted actor-budget implementation based on
`995973d`, compiler SHA-256
`c1221c24aae4266d3b1461973293f5d311f36ddc15963d5733acf8fb590a7058`.
Fixed compiler SHA-256:
`976f4fabeb282ff111f58252f526ed281a60e52ce08398260f6519d5498b2918`.
The saved baseline patch hash identifies the tracked working-tree changes.

A third, pre-specialization control directly checks original ordinary performance
and actor gains. It is the failure/scheduling-separation compiler, SHA-256
`713cb65c1da67995e1babf948bcd8bba4c4cab8c1a790b80670f27ebfef41b8e`.
It has its own runtime archive; the actor-specialized baseline and fixed variant
continue to link the exact same archive.

The comparison is native-only, with **three independent builds per compiler
per mode and three fresh process forks per build** for all three variants. Order
rotates by build and fork, giving each variant each position equally often.
Each process uses the existing Taker calibration targeting at
least 100 ms, two warmup batches, and five measured batches per workload.
Summaries are medians of three build medians, each the median of its three
process medians. This samples code-generation variability separately from
execution variability. All builds and tests finish before timing.

Ordinary mode runs the existing Taker entry normally. Actor mode runs the same
scalar entry inside one May coroutine with one worker, no installed cancellation
control/probe, and no competing actor. Failure is checked inside the coroutine
before returning its scalar result. No allocator override or timing counters
are injected. Java is not remeasured in this investigation.

Taker: `b41699487bc707fed75f981933de13b48f8d08d7`; production mimalloc 0.1.52 /
bundled 3.3.2; AMD Ryzen 5 4500, Windows AMD64 10.0.26300, Rust 1.98.1,
Cranelift 0.134.4. Source, compiler, wrapper, object, entry, and runtime-archive
hashes are retained with the raw samples.

Ranges are observations, not confidence intervals. Three builds cannot exhaust
all baseline code shapes or establish performance on other machines. This does
not benchmark contended actor throughput, memory footprint, or cancellation and
fairness tail latency. Preservation claims concern unchanged runtime code and
passing functional tests; the prior single-build actor gain percentages are not
reused as a controlled estimate here.

The [JSON](taker-actor-regression.json) retains raw timings, independent-build
identities, reproduction hashes, and passing test names. The
[experiment directory](../experiments/actor-regression/README.md) contains the
capture wrapper, paired benchmark, analyzer, and reproduction instructions.
Raw IR, binaries, maps, logs, and the baseline patch remain under ignored
`target/research/taker-actor-regression`.
