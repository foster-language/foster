# Mimalloc as the native executable default

Generated native executables now install mimalloc as their Rust global allocator.
The production path reproduces the earlier experiment's improvement: **30–35%
lower median parse time on three Taker workloads**. Scanning is largely unchanged.

| Workload | Previous System µs/parse | Default mimalloc µs/parse | Time reduction | Speedup | Java µs/parse |
| --- | ---: | ---: | ---: | ---: | ---: |
| literal16 | 2.273 | 1.557 | 31.5% | 1.46× | 0.02379 |
| integer9 | 1.926 | 1.344 | 30.2% | 1.43× | 0.04978 |
| scan256 | 34.313 | 33.471 | 2.5% | 1.03× | 0.57453 |
| trimmed_integer | 11.019 | 7.109 | 35.5% | 1.55× | 0.10644 |

Java still takes considerably less time: the native/Java ratios are approximately
65×, 27×, 58×, and 67× respectively. Allocator selection improves one source of
overhead without changing generated parser calls, cancellation polls, or allocation
volume.

## Implementation

The runtime exports the `NativeAllocator` type, backed by pinned `mimalloc 0.1.52`
and `libmimalloc-sys 0.1.49` (bundled mimalloc 3.3.2). The generated Rust entry shim
declares its global allocator using that type. Cached-runtime and full-source
instrumented builds share this entry generation. Merely linking the runtime into
a Rust host does not replace the host's global allocator; the compiler and VM
retain their allocator selection.

The embedded native Cargo recipe and workspace runtime dependency agree. Runtime
cache metadata tracks the mimalloc archive, includes its linker dependency, and
rebuilds if it is missing. Manifest/lock/source changes invalidate earlier caches.
Foreign C allocation APIs are not overridden. No opt-out or compatibility layer
was added; the pre-change compiler supplies the System benchmark control.

## Measurement

Seven fresh processes per backend, alternating order; five measured batches for
each of four workloads. All **420** measured batch checksums pass. Values above
are medians of process medians. Native calibration targets at least 100 ms and is
followed by two warmup batches. Java warms up for two seconds per workload and
uses `-Xms256m -Xmx256m`. Build/startup times are excluded. All builds and tests
finished before timing; no profiling, allocation instrumentation, or memory
sampling overlapped the measurements.

Both native variants are ordinary compiler outputs, with no allocator-injection
wrapper and no substituted object file. They compile the same benchmark source
against the same Taker checkout. Unlike the preceding isolated experiment,
these executables were independently generated and linked by their respective
production compilers. Compare the contemporaneous controls here rather than
combining measurements from the earlier experiment.

Process-median ranges, µs/parse:

| Workload | System | mimalloc |
| --- | ---: | ---: |
| literal16 | 2.237–2.287 | 1.511–1.573 |
| integer9 | 1.912–2.047 | 1.280–1.476 |
| scan256 | 33.350–40.646 | 32.485–36.903 |
| trimmed_integer | 10.679–13.625 | 6.915–7.549 |

Ranges describe observed process medians, not confidence intervals or individual
parse tail latency. Scanning's small change has overlapping ranges. Memory was
not remeasured in this follow-up; those measurements and their limits remain in
the [preceding experiment](taker-mimalloc.md).

Machine: AMD Ryzen 5 4500 6-Core Processor, Windows AMD64 10.0.26300. Rust 1.98.1,
LLVM 22.1.8, Cranelift 0.134.3; Java rebuilt with Oracle JDK 21+35-LTS-2513 and
`javac --release 21`. Taker: `b41699487bc707fed75f981933de13b48f8d08d7`.

The baseline compiler's code revision is
`e1036ac697ab23145d51b529bbc7df0ce3aa9680`, SHA-256
`251a58729a6cc26ac1b23d391a7e2f508cdd5884bfb918047c034dd0bfd350f9`.
The new compiler is the working-tree implementation over
`780475f79918a32ea7fdaf890ce3f1c63b1aacc6`, SHA-256
`135ce0d7454bc9c1e28b475a8423d3f768aaa7cdd91793b5f091b8e598066717`.
The [retained JSON](taker-mimalloc-default.json) records timestamps, all batches,
fork medians, binary/source hashes, and toolchain versions.

## Fresh production-default hotspots

Seven separate main-thread instruction-pointer captures of a map-enabled native
build from the same frozen production compiler yielded **2,303 self samples**.
All captures exit successfully, have zero context failures, and pass the 20 batch
checksum checks each. Source mapping matches every one of the 117 generated body
IDs against the diagnostic linker map. This diagnostic build adds a linker map;
it does not inject an allocator or modify the recorded timing binaries.

| Self-sample group | Samples | Share |
| --- | ---: | ---: |
| Cancellation polls | 709 | 30.8% |
| Post-call failure-pending checks | 110 | 4.8% |
| Context acquisition | 59 | 2.6% |
| Allocation/free, including Foster wrappers | 375 | 16.3% |
| Memory copy/set routines | 109 | 4.7% |
| Generated cleanup bodies | 96 | 4.2% |

Execution-control functions total **38.1%**, predominantly the poll itself rather
than context acquisition. The inactive-cancellation path still performs a native
call, checks context/probe state, and inspects pending failure state. The profile
does not separate those operations within the poll.

Allocator internals excluding `foster_rt_v5_alloc`/`dealloc` are **11.8%**; the
16.3% grouping above includes those two wrappers. This distinction matters when
comparing the previous experiment's allocator-internal percentage. Individual
allocation samples include `mi_free` 4.2%, `mi_zalloc_aligned` 3.4%,
`_mi_page_malloc_zero` 3.0%, and Foster's allocation wrapper 3.6%.

Prominent application/helper bodies are `matching_prefix_end` **4.9%**,
`at_checkpoint` **3.2%**, `signed_number` **2.7%**, the `string_match` closure
**2.6%**, `String.byte_length` **2.0%**, and `List.copy_slice` **1.5%**.
`memmove` alone accounts for **4.4%**. These are self costs: their polls,
allocations, copies, and cleanup are charged to the corresponding callees.

The next investigation should measure poll counts by call site in hot parser
loops, then assess specialization/call overhead while preserving cancellation
responsiveness and actor fairness. Allocation volume and input/checkpoint copying
remain secondary opportunities. These samples cannot attribute the aggregate
poll cost to a specific caller: they are main-thread instruction pointers, not
inclusive call stacks. They include calibration/warmup and all four workloads,
and do not measure actor throughput. No unresolved symbols were reported.

[Saved hotspot evidence](taker-mimalloc-hotspots.json) includes grouping patterns,
all symbol counts, mapped source names, capture metadata, and executable/object
hashes. Raw captures and the map remain in
`target/research/mimalloc-default/diagnostic`.

## Validation

**56 targeted Rust tests pass:**

- Four runtime-cache tests, including missing mimalloc archive invalidation.
- One executable allocator-selection test, executing all four combinations of
  cached/full-source runtime and optimization enabled/disabled. It queries
  mimalloc ownership for ordinary Rust and native ABI allocations, verifies
  zeroing, alignment, growing/shrinking reallocation, and cross-thread release
  after the allocating thread exits.
- Thirty-one native execution regressions covering ownership/cleanup, failure
  paths, callbacks, cancellation responsiveness, actor isolation, shutdown,
  single-worker fairness, and virtual-thread suspension.
- Eighteen runtime tests, including a new test selecting a different allocator
  in a Rust host and proving embedded native allocation honors that selection.
- Both agent-documentation tests.

All eight Taker native regression groups also pass with optimization enabled and
disabled, each executable returning 42. Changed Rust files pass rustfmt checks;
the Git diff passes whitespace checks.

## Reproduction

Requires the retained baseline compiler, matching sibling Taker/Java projects,
JDK 21, and a native Rust/C toolchain. Build and freeze the new compiler before
running the comparison:

```powershell
cargo build --release --locked --bin foster --lib
New-Item -ItemType Directory -Force target/research/mimalloc-default
Copy-Item target/release/foster.exe target/research/mimalloc-default/compiler.exe
pwsh -NoProfile -File research/experiments/native-allocator/build-default.ps1
node research/experiments/native-allocator/benchmark.cjs target/research/mimalloc-default/comparison target/research/mimalloc-default/comparison/classes
node research/experiments/native-allocator/save-default.cjs
```

The native build script supports explicit `-Compiler` and `-BeforeCompiler` paths.
Raw binaries, build/test logs, classes, and process output remain under ignored
`target/research/mimalloc-default`. The earlier isolated experiment remains
available with its original defaults.
