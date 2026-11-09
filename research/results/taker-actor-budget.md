# Specialized native actor-budget path

The existing native scheduling entry selects a dedicated budget service when the context's
activity byte contains only the coroutine flag. Contexts with installed
cancellation controls or published embedding probes retain the general service.
Ordinary inactive execution retains the existing zero-state fast path.

The inactive-actor comparison improves median parse time by **4.5–6.9%**. The
ordinary comparison records **2.2–5.7% higher** medians. All **840 measured batch
checksums pass** across the two complete comparisons. This is a targeted actor
result with an ordinary-execution regression in this run, not an overall Taker
performance win.

| Inactive-actor workload | Before µs/parse | After µs/parse | Time reduction |
| --- | ---: | ---: | ---: |
| literal16 | 1.768 | 1.685 | 4.7% |
| integer9 | 1.481 | 1.415 | 4.5% |
| scan256 | 49.422 | 46.027 | 6.9% |
| trimmed_integer | 9.346 | 8.821 | 5.6% |

| Ordinary workload | Before µs/parse | After µs/parse | Time increase | Java µs/parse |
| --- | ---: | ---: | ---: | ---: |
| literal16 | 1.078 | 1.102 | 2.2% | 0.02552 |
| integer9 | 0.922 | 0.956 | 3.7% | 0.06668 |
| scan256 | 22.807 | 23.469 | 2.9% | 0.59121 |
| trimmed_integer | 6.376 | 6.737 | 5.7% | 0.12548 |

| Mode/workload | Before process-median range, µs | After range, µs |
| --- | ---: | ---: |
| Ordinary literal16 | 1.066–1.180 | 1.086–1.123 |
| Ordinary integer9 | 0.904–0.962 | 0.923–0.967 |
| Ordinary scan256 | 20.165–24.294 | 20.632–24.173 |
| Ordinary trimmed_integer | 5.677–6.988 | 5.708–7.033 |
| Inactive actor literal16 | 1.719–2.092 | 1.660–1.878 |
| Inactive actor integer9 | 1.442–1.624 | 1.385–1.471 |
| Inactive actor scan256 | 43.047–51.484 | 39.489–48.921 |
| Inactive actor trimmed_integer | 7.915–9.491 | 7.211–9.178 |

The ranges overlap and some processes vary substantially. Java integer process
medians in the ordinary run range from 52.4 to 95.1 ns/parse. Native lowering in
`operations.rs` is byte-for-byte identical to the baseline source, and inactive
ordinary execution still makes no scheduling service calls. These observations
do not establish whether ordinary differences come from runtime/code placement
or machine variation; no causal attribution is made. The results warrant
further controlled measurement before treating this as a general performance
improvement.

## Preservation and scope

The dedicated service decrements the same coroutine-owned 1,024-poll budget,
with timer suspension isolated in a cold, non-inlined function. Before budget
exhaustion it avoids the general coroutine-kind and cancellation-control
presence checks. It still consults the **current worker's embedding probe on
every poll**, because the prefix snapshot can be stale after migration. A
present probe takes the cancellation path, including a reentrant probe which
installs a control. After yielding, the service checks both the current probe
and control. The context and budget remain attached to the coroutine, never to
a worker thread.

Failure observation remains separate: a pending failure branches to cleanup
before either service, and a fresh load after service observes cancellation or
failure published during suspension. No poll placement, cancellation frequency,
cleanup policy, ABI-prefix layout, or budget changes are included. Runtime-cache
identities include the dispatcher and budget-service source.

This specializes **coroutines without installed cancellation controls**, not all
Foster actors. Remote actors with active controls continue checking cancellation
at every original poll site through the general path.

Dispatch stays behind the existing runtime entry, preserving generated native
control flow. The private specialized budget path is forced inline within the
Rust runtime; native callers still use the original scheduling entry.

## Correctness

**95 unique targeted Rust tests pass:** 40 native execution/runtime-cache tests,
12 context-cache tests, nine poll-placement tests, eight boundary tests, two ABI
tests, 22 runtime tests, and both documentation tests. The manual profiling test
remains ignored. Rust formatting and whitespace checks pass.

The generated-code test runs both optimization modes and counts actual helper
selection: coroutine-only execution uses the budget helper, an active probe uses
the general helper, cancellation stops execution, and leaving the probe scope
restores the budget path. A worker probe deliberately absent from the context
snapshot still cancels at the first specialized entry poll. Handle assertions
verify that the service receives the current coroutine's context.

The runtime regression verifies exactly 1,023 decrements followed by a yield and
reset on poll 1,024, immediate worker-probe cancellation, and a control installed
by probe reentry. The existing single-worker generated-loop test now counts
both services and proves that newly awakened peers run and shutdown cancels
controlled work. Existing callback, isolation, owner shutdown, failure cleanup,
and allocation-reclamation tests are retained.

## Measurement method

The baseline is the preceding **uncommitted failure/scheduling-separation working
tree**, based on `995973d`, compiler SHA-256
`713cb65c1da67995e1babf948bcd8bba4c4cab8c1a790b80670f27ebfef41b8e`.
The JSON records its implementation hashes and the saved tracked-diff hash;
comparing with clean `995973d` would include the preceding task as well.
The final after compiler SHA-256 is
`c1221c24aae4266d3b1461973293f5d311f36ddc15963d5733acf8fb590a7058`.

Both native variants use production mimalloc 0.1.52 / bundled 3.3.2. Taker is
`b41699487bc707fed75f981933de13b48f8d08d7`. Machine: AMD Ryzen 5 4500,
Windows AMD64 10.0.26300; Rust 1.98.1, Cranelift 0.134.4, Oracle HotSpot
21+35-LTS-2513, freshly compiled with `javac --release 21`.

The ordinary comparison uses unchanged native Taker execution. The second
comparison runs the identical native entry inside a single May coroutine with
one worker, no installed control, and no embedding probe. The same diagnostic
Rust forwarding wrapper is used for both compilers; it checks coroutine-local
failure before returning the scalar result. It does not change allocation or
add instrumentation to measured execution. Java remains ordinary Java in both
runs; the second comparison is **not** a Java-versus-Foster actor comparison.

Each comparison uses seven fresh processes per backend, five measured batches
per workload/process, and alternating backend order. Native calibration targets
at least 100 ms and precedes two warmup batches. Java warms up for two seconds
per workload with a 256 MB heap. Results are medians of process medians. Builds
and tests finish before timing; no sampling runs during timing.

The single-coroutine run measures scheduling overhead without competing actors.
It does not establish contended actor throughput, cancellation-latency
distributions, or individual-operation tail latency. Fairness and responsiveness
claims concern unchanged policy and functional regressions, not measured tail
latency. Process ranges are observations, not confidence intervals.

An initial prototype put service selection in generated native control flow.
Its ordinary comparison completed, but its actor comparison was stopped after
early regressions. The final implementation moves selection behind the existing
runtime entry instead. Complete prototype ordinary timings and partial actor
timings are retained separately in the JSON as exploratory evidence; the
partial run is not counted among the 840 final checksums. This is not a
controlled comparison of the two dispatch implementations.

The [JSON](taker-actor-budget.json) retains both comparisons, source and compiler
hashes, implementation hashes, and passing test names. The
[experiment directory](../experiments/actor-budget/README.md) documents reproduction.
Executables, runtime caches, logs, and the baseline patch remain under ignored
`target/research/taker-actor-budget`.
