# Native Taker: forward the execution context through static calls

Measured 2026-11-07 on Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor.
Release Foster compilers use Rust 1.98.1 (48a229cea), LLVM 22.1.8, and Cranelift
0.134.3. Java is Oracle HotSpot 21+35-LTS-2513, compiled with `javac --release 21`
and run with `-Xms256m -Xmx256m`.

## Change and boundary rules

Generated source bodies now take a final, hidden opaque execution-context argument.
Direct calls, selected contract and copy implementations, and concrete closure
targets forward the caller's borrowed handle. The body installs it before lowering
polls or failure reads and never resolves the coroutine-local context itself.
Known concrete closure layouts identify one function and specialization, allowing
a direct body call with the hidden argument instead of an indirect boundary call.

Main, stored function pointers, destructor callbacks, erased callables, C callbacks,
and remote requests retain context-free entry adapters. An adapter acquires the
active context and forwards it to its body. In particular, remote request frames
still contain only source arguments: the receiving actor acquires its own handle.
Closures and callable environments store code/data, never the context pointer.
The main and foreign callback ABIs and logical Foster signatures are unchanged.
No runtime ABI change or runtime source change is needed.

Incoming and forwarded handles bypass the local cache-selection rewrite so a
single-use fallback cannot delete an acquisition still used as a call argument.
Other helper-only builders retain their existing CFG cache selection. The boxed
context stays owned by its thread or coroutine; nested native frames borrow the
same address across scheduling yields and worker migration. Callbacks acquire
their current context on entry, and embedding scopes continue to save/restore
failure state. No field borrow spans a callback or a yield.

Both compiler variants include the preceding bounded CFG polling pass. Poll
placement, the 1024-poll actor scheduling budget, cancellation behavior, cleanup,
and managed-value ownership are unchanged by this comparison. Static helper
reference counts are retained with the timing data; context-getter call-site
counts include entry adapters and must not be treated as a dynamic lookup census.

## Measurement

Median microseconds per parse; lower is better.

| Workload | Native before | Native after | Speedup | Time reduction | Java |
| --- | ---: | ---: | ---: | ---: | ---: |
| Literal, 16 characters | 55.598 | 49.935 | 1.11× | 10.2% | 0.02377 |
| Integer, 9 digits | 24.234 | 20.946 | 1.16× | 13.6% | 0.05098 |
| Scan, 256 characters | 2111.858 | 1896.395 | 1.11× | 10.2% | 0.57344 |
| Trimmed integer | 38.238 | 34.475 | 1.11× | 9.8% | 0.11832 |

Each of the seven paired process medians improved for every workload. Java remains
substantially faster. The change includes static dispatch for concrete closure
targets as well as handle forwarding; the timings do not isolate those two effects.

Seven fresh sequential processes per backend each run five measured batches per
workload; results use medians of process medians. Backend order reverses between
forks. Java receives two seconds of JIT warmup per workload. Both implementations
calibrate batches to at least 100 ms; Foster runs two additional warmup batches.
Internal monotonic clocks exclude compilation, startup, parser construction,
printing, and checksum validation. All iterations require complete input
consumption; scanning uses matching explicit ASCII predicates. This is a comparison
of fixed successful parser workloads, not a general language-performance claim.

All builds and correctness tests completed before timing, with no concurrent
sampler. Both native compilers use normal optimization and identical current Taker
and standard-library inputs. Diagnostic objects/maps are built separately from
the timed executables.
All 420 primary measured batches passed their expected checksums.

Diagnostic `.text` relocations confirm 855 cancellation call sites and 190/550
allocation/deallocation references in both variants. Afterward all 855 polls use
the cached helper, replacing 842 cached plus 13 direct before. Context-getter
references increase from 105 to 170 because context-free adapters are now explicit;
generated bodies contain none. Cached failure-read references increase from 853
to 1023, with the 52 direct reads eliminated. These are static counts, including
boundary code, and do not measure dynamic call frequency. The recursive acquisition
regression establishes the intended dynamic reuse separately.

## Validation

- All 108 enabled native tests pass; one existing profiling test remains ignored.
- A physical-IR test checks that generated bodies have a final pointer parameter,
  contain no context-getter calls, and forward that exact SSA parameter on direct
  call and recursive edges, in both optimization modes.
- An instrumented 33-frame recursive computation returns `33`
  while acquiring exactly one context, in both optimization modes. The existing
  1,000-iteration regression still acquires once and uses cached polls exclusively.
- A generated actor test runs with one worker and recursively calls across enough
  polls to yield. Instrumentation compares every cached poll and failure-read
  handle to the active coroutine's actual boxed context. A second actor fails;
  the healthy actor completes both outstanding and subsequent requests correctly.
  Both optimization modes pass. Main and actor context acquisition is observed
  separately; the test allows legitimate address reuse after a coroutine exits.
- Both C callback tests pass. The fixture now uses recursive static call chains
  inside successful callbacks, failing callbacks, and oversized return conversion.
  Existing nested C reentry, retained/queued callbacks, managed state, shutdown,
  and foreign-thread rejection cases pass on VM and both native optimization modes.
- Existing allocation, destructor, failure-cleanup, actor
  shutdown, and single-worker fairness regressions pass in the full native suite.
- Both agent-documentation tests, Foster formatting for the callback fixture,
  Rust formatting, and whitespace checks pass.

## Identities and reproduction

The baseline is the frozen compiler from the [CFG polling comparison](taker-poll-placement.md),
including that uncommitted patch on base `2d8f8e4434f8a4f4253e7da8b60e986b8a3bcf21`.
The after compiler adds context forwarding and static concrete-closure dispatch.

- Before compiler SHA-256: `b414389411a5d44cbc386b61a97460befefb942db4f785048af487d28e84cebe`
- After compiler SHA-256: `bb5ed85f469916ae0b28dccd52f16729336a34f2c4c6a4e21828cc3489815f84`

Foster Taker remains based on `cdf6b9682b2d39eef1453e2a933068408267a966`, with its
existing changes in `src/main.fos` and `src/taker.fos` preserved. Java Taker is clean
at `f83dc3c349303bacad9edf5d19254c4424623e69`. All 51 application hashes match the
preceding comparison and were checked again after measurement; runtime sources
also match the baseline.

[Raw timing samples and object references](taker-context-arguments.json) retain
every measured batch, process median, compiler/application/runtime/harness hash,
and executable identity. Frozen compilers, logs, executables, maps, and objects
stay under ignored `target/research/taker-context-arguments/`.

```text
node benchmarks/harnesses/taker_runtime.cjs --native-only --forks 7 --compiler AFTER_COMPILER --before-compiler BEFORE_COMPILER --output DIRECTORY
```

The runtime cache is workspace-local at
`target/research/taker-frame-context/runtime-cache`. Use the
[Windows map wrapper](../../tools/profiling/README.md) for separate diagnostic objects.
