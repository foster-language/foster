# Native Taker: inactive-cancellation fast path

Measured 2026-11-07 on Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor.
Release Foster compilers use Rust 1.98.1 (48a229cea), LLVM 22.1.8 and Cranelift
0.134.3. Java is Oracle HotSpot 21+35-LTS-2513, compiled with `javac --release 21`
and run with `-Xms256m -Xmx256m`.

## Change and preserved behavior

The native cancellation-point helper now returns pending failure status directly
when its execution context has no actor cancellation control and the current
embedding probe is absent. This skips the full cancellation body, including its
cleanup/control slot borrows. The pending failure read remains mandatory; the fast
path does not return an unconditional success.

A `Cell<bool>` in the owning boxed context tracks actor-control presence. All slot
changes use one setter; the read helper exposes an immutable option instead of its
mutable `RefCell`. The setter replaces the slot, releases the borrow, publishes
the new presence bit, then drops the previous control. Dropping a control can
release user-owned callback captures, so reentry must see the new slot/bit without
a live slot borrow. Recursive replacement during those drops also retains the
inner setter's state.

Embedding probe presence is checked on every poll. A handle acquired before a
nested embedding or callback scope therefore observes activation and restoration
without a cached probe result. Installed actor controls remain active even while
healthy; asynchronous shutdown/failure is checked at every retained poll through
the original full path. Post-call failure readers continue to observe already
raised failures without discovering new cancellation before ownership registration.

Coroutine scheduling-budget accounting occurs before the fast-path guard. The
same 1024-poll budget and zero-duration timer suspension apply to active actors
and inactive coroutines. Poll placement, callback scopes, cleanup suppression,
first-failure preservation, and opaque handle lifetimes remain unchanged. The
private context layout changes without changing the runtime helper ABI; source
hashes invalidate the affected native runtime cache automatically.

## Final paired comparison

Median microseconds per parse; lower is better. Both native compilers use the
same current sources, optimizations, and corrected constant-time ASCII checksums.

| Workload | Native before | Native after | Speedup | Time reduction | Java |
| --- | ---: | ---: | ---: | ---: | ---: |
| Literal, 16 characters | 13.882 | 12.093 | 1.15× | 12.9% | 0.02681 |
| Integer, 9 digits | 20.574 | 18.561 | 1.11× | 9.8% | 0.06794 |
| Scan, 256 characters | 1569.186 | 1096.865 | 1.43× | 30.1% | 0.59225 |
| Trimmed integer | 42.777 | 38.218 | 1.12× | 10.7% | 0.14652 |

All seven paired process medians improved for integer/scanning; six of seven
improved for literal/trimmed integer. Process variability remains visible in the
raw samples. Java remains substantially faster. These workloads exercise the
ordinary-thread inactive path; actor regressions establish correctness/progress,
not unchanged actor throughput or a general wall-clock cancellation guarantee.

Seven fresh sequential processes per backend each run five measured batches per
workload, reporting medians of process medians. Backend order reverses between
forks. Java receives two seconds of JIT warmup per workload; both implementations
calibrate batches to at least 100 ms, and Foster runs two extra warmup batches.
Timing includes parsing and checksum accumulation, excluding compilation, startup,
parser construction, validation, and output. Every parse requires complete input
consumption and scanning uses matching ASCII predicates. All 420 final measured
batches passed their expected checksums.

The final comparison was repeated after adding control-drop reentrancy hardening;
only that final binary's results appear in the table and retained primary JSON.
Builds, correctness tests, and samplers were inactive during timing. Preliminary
artifacts remain under the ignored investigation directory.

## Generated-code and profile checks

Separate diagnostic objects have identical runtime-helper relocation counts,
including 855 cached cancellation polls, 1023 cached failure reads, 170 context
getter references, and 190/550 allocation/deallocation references. Native `.text`
sizes are 349673 and 349721 bytes; the objects are recorded with their hashes.
No native transformation pass or application/library source changed in this A/B.

Three separate final-binary native profiles contain 933 main-thread instruction-
pointer self samples, with zero context-read failures and all 60 emitted batch
checksums checked. The out-of-line full `FosterContext::poll` body has zero samples.
Execution-control helpers still account for 255 samples (27.3%) and named heap
machinery for 242 (25.9%). The cached poll helper itself contains the inactive
guard/status read, so its self share includes useful fast-path work.

These are aggregate self samples across adaptive workloads, including setup and
warmup. They are not inclusive caller costs or a before/after throughput estimate.
Linker-map function ranges and local DbgHelp symbols resolve sampled addresses;
no deeper stacks are inferred because generated code lacks Windows unwind data.
The requested 1 ms interval produces roughly 64 samples per second. Throughput
claims come from the uninstrumented paired timings above.

## Validation

- All 17 runtime tests pass on the final implementation. New cases prove that an
  inactive poll skips cleanup/control borrows while still reporting failure;
  cached handles observe control installation/removal and nested probe activation/
  restoration; inactive cleanup preserves the first error; and dropping control
  callback captures can reenter polling during both replacement and removal.
- The full 108-test enabled native suite passes, with one existing profiler test
  ignored. After the final setter refinement, nine focused native tests were rerun
  successfully: context forwarding/acquisition, actor isolation, active/inactive
  fairness, single-worker native stack suspension, and physical shutdown/queue cleanup.
- The generated fairness regression now exercises both active actors and a raw
  coroutine without actor control on one worker. A peer is enqueued after the busy
  loop starts, and must run through a budget yield. The inactive loop exits through
  a pending failure after that peer runs. Active cancellation also waits for the
  generated loop's physical return. Both optimization modes pass, with watchdogs.
- Both C callback tests were rerun on the finalized runtime and pass, covering
  nested calls, failure containment, retained/queued state, and thread boundaries
  on VM and both native optimization modes. Both agent-documentation tests pass.
- Rust formatting and whitespace checks pass. Every application hash matches the
  preceding corrected-checksum comparison. Existing modified sibling Taker sources
  were preserved.

## Identities and reproduction

Baseline compiler: committed context-forwarding/CFG-polling implementation at
`3e8b68caf6d91090ddda3608c04aa843f3387d98`. Both variants use the prior uncommitted
[ASCII checksum correction](taker-current-profile.md) as the same benchmark input.
The only changed runtime source is `runtime/src/host.rs`.

- Before compiler SHA-256: `bb5ed85f469916ae0b28dccd52f16729336a34f2c4c6a4e21828cc3489815f84`
- After compiler SHA-256: `7f38c8975206a43d0132c3169e941183b89af02197d25d958705d95bdf08f8ad`

Foster Taker is based on `cdf6b9682b2d39eef1453e2a933068408267a966` with existing
changes in `src/main.fos` and `src/taker.fos`; Java Taker is clean at
`f83dc3c349303bacad9edf5d19254c4424623e69`. All 51 application hashes were verified
after timing. Raw batches, compiler/runtime/source hashes, executable identities,
object reference counts, and final profile metadata are retained in
[the supporting JSON](taker-inactive-cancellation.json).

```text
node benchmarks/harnesses/taker_runtime.cjs --native-only --forks 7 --compiler AFTER_COMPILER --before-compiler BEFORE_COMPILER --output DIRECTORY
```

Frozen compilers, logs, maps, objects, and raw captures stay under ignored
`target/research/taker-inactive-cancellation/`. The workspace-local runtime cache is
`target/research/taker-frame-context/runtime-cache`. Use the
[Windows sampling instructions](../../tools/profiling/README.md) for separate profiles.
