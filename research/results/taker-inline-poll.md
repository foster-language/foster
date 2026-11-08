# Inline inactive native polling

Inlining the inactive poll reduces native Taker median parse time by **24.4% for
literals, 19.5% for integers, 39.8% for scanning, and 10.9% for trimmed integers**.
Both native variants use the committed mimalloc default. Poll placement,
post-call failure checks, and the actor scheduling budget are unchanged.

| Workload | Before µs/parse | Inline poll µs/parse | Time reduction | Java µs/parse |
| --- | ---: | ---: | ---: | ---: |
| literal16 | 1.492 | 1.127 | 24.4% | 0.02330 |
| integer9 | 1.290 | 1.039 | 19.5% | 0.04987 |
| scan256 | 31.206 | 18.773 | 39.8% | 0.57527 |
| trimmed_integer | 6.903 | 6.148 | 10.9% | 0.12372 |

## Implementation and preservation

Generated native bodies already receive a borrowed execution-context handle.
They now load a mutable, one-byte state flag from an explicitly defined ABI
prefix. Zero means ordinary execution with no pending failure, cancellation
control, or embedding probe: execution continues without calling Rust. Nonzero
branches to a cold runtime handler and uses its returned failure status through
the existing cleanup path. The compiler does not inspect a Rust `RefCell` layout
or mark the load read-only across calls.

The prefix definition is shared by the runtime and ABI catalog. Compile-time
offset assertions keep it at the context address. Its distinct
`foster_rt_v5_poll_slow_v1` import prevents objects reading this prefix from
linking against older runtimes which did not provide it. Runtime cache identities
include the assembled prefix and handler source.

Failure storage is encapsulated by a mutable-borrow guard that publishes the
pending bit on borrow release, including Rust unwinding. This also publishes
updates before reentrant callbacks after the borrow ends. Cleanup saves and
restores failures through the same storage API. Control installation publishes
its flag before dropping the previous control, whose captures can reenter.
Embedding entry/restoration updates the probe bit for the current context.

Actor/coroutine contexts always take the existing runtime path. This preserves
their 1,024-poll budget, yielding, control checks, and worker-migration behavior;
the handler continues to consult the current worker's embedding probe. Active
ordinary controls and probes also use that handler. This first implementation
optimizes inactive ordinary execution, not actor poll throughput. Boundary
adapters retain the existing context-cache selection policy.

## Correctness

**76 targeted Rust tests pass:** 19 runtime tests, 31 native execution regressions,
12 context-cache tests, nine poll-placement tests, two ABI-catalog tests, one new
generated-code test, and both agent-documentation tests.

The generated-code test executes both optimization modes and proves zero slow
poll calls for inactive work, restored runtime handling under an active probe,
successful cancellation under a cancelling probe, and a return to zero slow
calls after scope restoration. The new runtime test covers failure publication,
cleanup preservation, publication before reentry, unwinding, nested probe scopes,
and cancellation requested from another thread. The control-replacement test
also checks header publication before capture destruction can reenter.

Existing native regressions verify callbacks, actor isolation, cancellation,
single-worker fairness, owner shutdown, suspension, and allocation reclamation.
Three poll-count instrumentation tests install a non-cancelling probe so they
continue counting logical poll sites through the handler instead of measuring
only the remaining slow calls. Their original count and cleanup assertions pass.

All eight Taker native regression groups pass in both optimization modes, each
executable returning 42. Changed Rust files pass rustfmt; the diff passes
whitespace checks. Documentation tests were compiled from their unchanged source
directly against the fresh release `libfoster.rlib` and frozen compiler, avoiding
a rebuild of bundled tools under integration-test-only dependency features.

## Timing method

Seven processes per backend, five measured batches per workload/process, with
backend order reversed on alternating processes. All **420 measured batch
checksums pass**. Values are medians of process medians; native calibration
targets at least 100 ms and is followed by two warmup batches. Java gets two
seconds of warmup per workload and a 256 MB heap. Builds, tests, and profiling
finish outside the timing runs.

| Workload | Before process-median range, µs | After range, µs |
| --- | ---: | ---: |
| literal16 | 1.477–1.591 | 1.117–1.171 |
| integer9 | 1.252–1.417 | 1.021–1.112 |
| scan256 | 30.339–33.964 | 18.515–18.931 |
| trimmed_integer | 6.760–6.935 | 6.012–6.226 |

These are observed ranges, not confidence intervals or individual-parse tail
latencies. Actor throughput and cancellation-latency distributions were not
benchmarked; the preservation claims above concern unchanged policy and passing
functional tests. Memory footprint was not remeasured.

Machine: AMD Ryzen 5 4500, Windows AMD64 10.0.26300, Rust 1.98.1, Cranelift
0.134.3. Java is Oracle HotSpot 21+35-LTS-2513, freshly compiled with
`javac --release 21`. Taker is `b41699487bc707fed75f981933de13b48f8d08d7`.
The baseline is the compiler committed in `601b420`, SHA-256
`135ce0d7454bc9c1e28b475a8423d3f768aaa7cdd91793b5f091b8e598066717`.
The after compiler is this working-tree implementation, SHA-256
`97c42ffba44d0497141c68a26df3c978ebd49746e0cfa91f627a2a275974ba09`.
Both are ordinary production builds; no allocator-injection wrapper is used.

## Fresh hotspots

Seven separate main-thread instruction-pointer profiles produce **2,486 self
samples**, with successful exits, zero context failures, matching checksums,
117 generated body IDs matched to source names, and no unresolved symbols.

| Self-sample group or function | Share |
| --- | ---: |
| Runtime poll helpers | 0 samples |
| Allocation/free, including Foster wrappers | 20.2% |
| `matching_prefix_end` | 11.4% |
| Memory copy/set routines | 8.0% |
| Failure-pending checks | 5.5% |
| Generated cleanup bodies | 5.3% |
| `string_match` closure | 4.5% |
| Context-acquisition entrypoint | 3.9% |

`memmove` alone is 7.6%. The runtime poll-helper hotspot has disappeared from
these captures, but the inline flag loads/branches are charged to their generated
caller bodies: polling is not free. Shares are relative and include calibration,
warmup, and all four workloads. They are not inclusive stacks and cannot assign
callee work to a particular parser caller. Higher relative allocator/context
shares do not by themselves show higher absolute costs.

The [retained JSON](taker-inline-poll.json) includes all timing batches, process
medians, implementation and benchmark hashes, test counts, and profile symbol
counts/grouping patterns. Reproduction notes and analysis scripts are in the
[experiment directory](../experiments/inline-poll/README.md). Binaries, raw
captures, maps, and logs remain under ignored `target/research/taker-inline-poll`.
