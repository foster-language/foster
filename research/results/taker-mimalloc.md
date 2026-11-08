# Native Taker: System allocator versus mimalloc

Measured 2026-11-08. Switching only the final executable's Rust global allocator
to mimalloc reduces median parse time by **29–33% on three workloads**. Scanning
improves **3.1%**, with overlapping process ranges. This supports an opt-in native
allocator integration, followed by broader workload testing; it does not justify
a universal allocator default from this one benchmark.

| Workload | System µs/parse | mimalloc µs/parse | Time reduction | Speedup | Java µs/parse |
| --- | ---: | ---: | ---: | ---: | ---: |
| literal16 | 2.269 | 1.593 | 29.8% | 1.42× | 0.02434 |
| integer9 | 1.935 | 1.375 | 28.9% | 1.41× | 0.05317 |
| scan256 | 34.904 | 33.817 | 3.1% | 1.03× | 0.57476 |
| trimmed_integer | 10.911 | 7.301 | 33.1% | 1.49× | 0.10845 |

Mimalloc still takes 26–67× Java's parse time here. A faster allocator helps the
heap bottleneck but leaves generated call/polling work and allocation volume.

## Controls and method

Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor; Rust 1.98.1,
Cranelift 0.134.3. Frozen release compiler code revision
`e1036ac697ab23145d51b529bbc7df0ce3aa9680`; Taker
`b41699487bc707fed75f981933de13b48f8d08d7`. Compiler SHA-256:
`251a58729a6cc26ac1b23d391a7e2f508cdd5884bfb918047c034dd0bfd350f9`.

The isolated [experiment](../experiments/native-allocator/README.md) selects
`std::alloc::System` or `mimalloc::MiMalloc` in an allocator-bearing Rust rlib
linked into the native entry shim. Both variants use exactly the same saved
Foster program object, identical original entry-source bytes, and the same cached
runtime rlib. Separately generated Foster objects have different hashes because
of nondeterministic symbols; the mimalloc link explicitly substitutes System's
saved object. Linker maps confirm Rust allocation entry points resolve through
the selected allocator crate, including `mi_zalloc_aligned` and `mi_free`.
The production compiler, runtime, root Cargo dependencies, and allocator default
are unchanged. Foreign C malloc calls are not overridden.

Pinned Rust wrapper **mimalloc 0.1.52**, libmimalloc-sys **0.1.49**, bundled
**mimalloc 3.3.2** (`MI_MALLOC_VERSION=30302` in the downloaded v3 header).
No secure/debug/override features. This tests the published Rust integration,
not a claim about the newest upstream release. See the
[wrapper's global-allocator usage and v3 default](https://github.com/purpleprotocol/mimalloc_rust).

Seven fresh processes per backend, alternating order with a fresh Java reference;
five measured batches per workload/process. Native calibration chooses enough
iterations for at least 100 ms, followed by two warmup batches. Java has two
seconds of JIT warmup per workload and a 256 MB heap, JDK 21+35-LTS-2513. Reported
values are medians of process medians, excluding build/startup time. All 420
measured batch checksums pass. No builds, correctness tests, memory sampling, or
profiles overlapped timed runs.

Process-median ranges, µs/parse:

| Workload | System range | mimalloc range |
| --- | ---: | ---: |
| literal16 | 2.255–2.421 | 1.555–1.716 |
| integer9 | 1.898–1.974 | 1.332–1.469 |
| scan256 | 33.957–36.636 | 33.297–35.071 |
| trimmed_integer | 10.412–11.468 | 7.130–7.930 |

These ranges describe observed process medians, not confidence intervals or
tail-latency guarantees. The small scanning change is less convincing than the
other three gains. Compare these contemporaneous controls, rather than numbers
from earlier reports taken under different machine conditions.

## Memory and profiles

Five additional process pairs, separately from timing:

| Median process footprint | System MiB | mimalloc MiB | Difference MiB |
| --- | ---: | ---: | ---: |
| Peak working set | 4.520 | 5.598 | +1.078 |
| Sampled peak private memory | 0.699 | 3.820 | +3.121 |

Working set comes from the OS peak counter; private memory is sampled every
10 ms and can miss short peaks. Both run the adaptive benchmark, so iteration
counts differ: this is process footprint, not fixed-work allocation traffic,
retention after idle time, or a leak check. No allocation counters were inserted
into timing binaries, and this experiment does not measure allocations per parse.

Three separate main-thread instruction-pointer profiles per allocator:

| Self-sample group | System (1,012 samples) | mimalloc (955 samples) |
| --- | ---: | ---: |
| Allocator internals, excluding Foster wrappers | 21.8% | 9.3% |
| Cancellation poll / failure-pending / execution-context functions | 27.2% | 36.8% |

The saved JSON includes the exact grouping regexes and all symbol counts.
System's allocator samples are dominated by `RtlFreeHeap`
(109), `RtlSizeHeap` (38), and `GetProcessHeap` (28); mimalloc shows
`mi_zalloc_aligned` (33), `mi_free` (26), and `_mi_page_malloc_zero` (19).
`foster_rt_v5_cancellation_point_in` is the largest remaining individual hotspot
(290/955 = 30.4% under mimalloc). Other visible work includes `memmove` (44),
`foster_rt_v5_alloc` (34), and generated parser functions. All captures exit
successfully with zero context failures.

These are self samples, not inclusive stacks; unresolved addresses and attribution
boundaries remain. Relative shares change when other work becomes faster, and
adaptive workloads execute different iteration counts. The profile supports the
allocator explanation but does not establish absolute per-parse polling costs or
actor scheduling performance.

## Validation and retained evidence

- Both backends pass zeroed allocation, alignment (8/64/4096), growth/shrink
  reallocation payload preservation, and cross-thread frees after the allocating
  thread exits.
- Both pass the eight native Taker regression groups, including Unicode scanner
  positions, numeric boundaries, closures, CSV, and diagnostics; both return 42.
- Both pass the native actor/virtual-thread fixture, including owned String
  transfer through 32 recursive remote calls; both return 42.

The [retained JSON](taker-mimalloc.json) contains all timing batches, fork medians,
memory runs, profile symbol counts, source/binary hashes, and runtime/object
identity. Reproduction scripts live in the experiment directory. Bulky binaries,
maps, objects, original shims, link arguments, logs, and raw profiles remain under
ignored `target/research/taker-mimalloc`. No production allocator switch has been
made.
