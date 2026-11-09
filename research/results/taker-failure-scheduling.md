# Separate failure propagation from scheduling checks

Native generated bodies now observe pending failures directly, without calling
the runtime, invoking cancellation callbacks, or spending an actor scheduling
tick. Scheduling and cancellation discovery use a separate runtime service at
the existing poll sites. The actor budget remains 1,024 polls.

The change improves three Taker workloads and regresses scanning:

| Workload | Before µs/parse | After µs/parse | Time change | Java µs/parse |
| --- | ---: | ---: | ---: | ---: |
| literal16 | 1.127 | 1.096 | 2.8% lower | 0.02349 |
| integer9 | 1.037 | 0.930 | 10.3% lower | 0.05042 |
| scan256 | 18.887 | 19.859 | **5.1% higher** | 0.57407 |
| trimmed_integer | 6.042 | 5.508 | 8.8% lower | 0.10829 |

All 420 measured batch checksums pass. Java remains substantially faster.

| Workload | Before process-median range, µs | After range, µs |
| --- | ---: | ---: |
| literal16 | 1.121–1.160 | 1.082–1.129 |
| integer9 | 1.011–1.044 | 0.912–0.984 |
| scan256 | 18.585–19.847 | 19.725–20.592 |
| trimmed_integer | 5.954–6.554 | 5.482–5.758 |

## Implementation

The explicitly shared context prefix has two independent bytes: scheduling
activity and a canonical pending-failure value. Post-call failure propagation
loads only the failure byte. Poll sites test the initialized two-byte word for
zero, so ordinary inactive execution retains a single fast check. A nonzero
state first checks for an existing failure and goes directly to cleanup if one
exists. Otherwise it calls the scheduling/cancellation service and reloads the
failure byte, observing failures published by cancellation, callbacks, or
suspension. Loads remain mutable across calls.

The word is exactly two initialized bytes, aligned to two bytes, with asserted
size and field offsets. Its zero test is endian independent. The compiler never
reads private `RefCell` internals. The versioned execution-state getter is a
link-time guard against runtimes with an older prefix, including readers which
only observe failure and never call the scheduling service.

Failure-slot mutation guards publish the byte before native reentry. Cleanup
continues to save and restore the first failure. Post-call observation cannot
discover cancellation before a successful owned return value is registered for
cleanup. Actor contexts always take the scheduling service, which retains the
existing budget, timer yield, control check, and current worker's embedding
probe. No epoch policy, poll placement, or context-cache selection changes are
included.

## Correctness

**89 unique targeted Rust tests pass:** 35 native runtime/execution tests,
12 context-cache tests, nine poll-placement tests, eight native-boundary tests,
two ABI tests, 21 runtime tests, and both agent-documentation tests. The manual
profiling helper remains ignored.

New regressions execute both optimization modes and verify immediate failure
propagation with and without active scheduling flags, cancellation discovered
by the service, no callback or scheduling service for an existing failure, and
zero runtime failure-helper calls in inactive generated work. A successful
owned return arms cancellation during allocation; propagation does not discover
it before ownership is registered, and the allocation census verifies
reclamation. Runtime tests independently verify that pure observation does not
invoke a probe or decrement the actor budget, and that service return values
are independent of failure publication.

Existing native tests cover callback reentry, actor isolation, suspension,
single-worker fairness, shutdown, and cleanup after failure. Actor handle
instrumentation checks the new scheduling service against the currently running
context. All eight Taker regression groups pass in both optimization modes,
each executable returning 42. Changed Rust files pass rustfmt and whitespace
checks. The two documentation tests use their unchanged source linked directly
against the fresh release library and frozen compiler, avoiding bundled-tool
rebuilds under integration-test dependency features.

## Measurement method and limits

The baseline is `995973d`, SHA-256
`97c42ffba44d0497141c68a26df3c978ebd49746e0cfa91f627a2a275974ba09`.
The after compiler is this working tree, SHA-256
`713cb65c1da67995e1babf948bcd8bba4c4cab8c1a790b80670f27ebfef41b8e`.
Both variants use production mimalloc 0.1.52 / bundled 3.3.2 without allocator
injection. Taker is `b41699487bc707fed75f981933de13b48f8d08d7`.
Hardware: AMD Ryzen 5 4500, Windows AMD64 10.0.26300; Rust 1.98.1,
Cranelift 0.134.4; Oracle HotSpot 21+35-LTS-2513 with `javac --release 21`.

The harness uses seven fresh processes per backend and five measured batches
per workload/process, reversing backend order on alternating processes. Values
are medians of process medians. Native calibration targets at least 100 ms and
is followed by two warmup batches; Java gets two seconds of warmup per workload
and a 256 MB heap. Builds, correctness tests, and sampling run outside timing.
Process ranges are observations, not confidence intervals or individual-parse
tail latency. Actor throughput, cancellation-latency distributions, and memory
footprint are not measured here; preservation claims concern retained policy
and functional tests.

An earlier run of this final compiler was excluded after an editor Cargo check
restarted during timing. The complete seven-process comparison above was then
repeated, with no background Cargo build detected during the repeat. The excluded
run remains locally as `interfered-v2-results.json`; its hash and exclusion reason
are recorded in the JSON.

An initial packed-bit prototype improved three workloads but regressed scanning
by 4.2% in its first paired run. It was replaced by independent bytes, removing
masking from pure failure observation. Its complete raw timing results are
retained in the JSON as exploratory evidence. This is not a controlled
packed-versus-separate-byte comparison and does not establish the cause of that
regression.

## Fresh hotspots

Seven separate captures produce **2,509 self samples**, with successful exits,
zero context failures, valid checksums, 117 generated bodies mapped to source,
and no unresolved symbols.

| Self-sample group or function | Share |
| --- | ---: |
| Allocation/free, including Foster wrappers | 21.6% |
| `matching_prefix_end` | 11.8% |
| Memory copy/set | 8.0% |
| Generated cleanup | 4.9% |
| `string_match` closure | 4.4% |
| `at_checkpoint` | 4.0% |
| Context acquisition | 3.9% |
| `foster_rt_v5_ref_load_ptr` | 3.5% |
| Runtime failure-pending helpers | 0 samples |
| Runtime scheduling/poll helpers | 0 samples |

The previous report attributed 5.5% of self samples to runtime failure helpers;
none appear here. Inline failure and scheduling checks are charged to generated
callers, so this does not mean that observation or polling costs zero. Samples
include calibration, warmup, and all four workloads, and are not inclusive
stacks. Relative shares alone do not establish changes in absolute cost.

`matching_prefix_end` remains a useful follow-up target. Disassembly shows its
stack frame grows from 144 to 160 bytes, with changed register allocation and
spills. That is a concrete code-generation difference to investigate; these
captures do not prove that it causes the scanning regression. The separation
is therefore a tested architectural change with mixed performance results,
not a universal speedup.

The [JSON](taker-failure-scheduling.json) retains timing batches, process medians,
source and implementation hashes, passing test names, and profile counts.
[Reproduction scripts](../experiments/failure-scheduling/README.md) use the
existing harness and Windows sampler. Binaries, maps, logs, and raw captures
remain under ignored `target/research/taker-failure-scheduling`.
