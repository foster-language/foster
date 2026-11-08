# Taker cursor reuse, ASCII paths, and scalar-count correction

Measured 2026-11-08 on Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor.
Both Foster variants use the **same frozen release compiler** at
`e1036ac697ab23145d51b529bbc7df0ce3aa9680`, Rust 1.98.1, LLVM 22.1.8, Cranelift
0.134.3, and identical runtime sources. Java is pinned to Oracle HotSpot
21+35-LTS-2513, compiled with `javac --release 21` and run with a 256 MB heap.

## Implemented changes

The implementation is in the sibling `taker_foster` project:

- Scanning retains the accepted UTF-8 byte checkpoint and Unicode scalar count.
  `scan` and `count_while` publish that progress directly, without counting the
  returned string's graphemes or traversing it again through `skip`. A single
  standard-library cursor serves both Unicode fallback and span extraction.
- Signed/unsigned integer, floating-point, and hexadecimal parsing use one ASCII
  byte snapshot per invocation and construct the final input once. They preserve
  integer bounds, leading-zero behavior, exponent rollback, and failure positions.
  Non-ASCII input remains an unconsumed terminator or a digit failure according to
  the existing ASCII numeric grammar.
- Generic scanning tests ASCII bytes directly, passing the corresponding CodePoint
  to the original predicate. Non-ASCII scalars use `StringCursor` decoding. Exact
  literals and prefix checks compare validated UTF-8 bytes. Literal failures stop
  before the complete mismatching scalar, including mismatches inside multibyte
  encodings. Case-insensitive matching retains Unicode folding and expansion rules.
- Scanner minima and counts now consistently measure **Unicode scalars**, as
  `Input.position`, `skip`, `count_while`, and the existing Unicode checkpoint tests
  already do. `String.length` continues to count grapheme clusters. Before the fix,
  scanning `e` plus U+0301 with minimum two incorrectly failed: two scalars form one
  grapheme. The issue was reproduced before editing and is covered by regression tests.
  The same audit corrected unquoted CSV advancement and diagnostic snippet bounds:
  CSV now uses the shared direct `scan_prefix` operation, and diagnostics slice by
  scalar offsets rather than interpreting them as grapheme indexes.

`Input.byte_position` stays a UTF-8 byte offset, separately from scalar `position`.
The shared `at_checkpoint` constructor checks bounds and scalar alignment, retains
source ownership, and independently copies active parser frames. Its caller supplies
an accurate scalar count from the same source. No compiler, runtime, standard-library,
ownership, or cancellation policy changed.

## Paired runtime comparison

Median microseconds per parse, lower is better. “After/Java” is the remaining time
ratio. All four workloads use the same fixed ASCII input, full consumption rules,
predicates, and constant-time result checksums as the preceding fresh comparison.

| Workload | Native before, µs | Native after, µs | Speedup | Time reduction | Java, µs | After/Java |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Literal, 16 characters | 11.991 | 2.227 | 5.38× | 81.4% | 0.02541 | 87.7× |
| Integer, 9 digits | 18.875 | 1.936 | 9.75× | 89.7% | 0.06742 | 28.7× |
| Scan, 256 characters | 1170.861 | 41.319 | 28.34× | 96.5% | 0.59411 | 69.5× |
| Trimmed integer | 39.078 | 14.037 | 2.78× | 64.1% | 0.13513 | 103.9× |

All seven paired process medians improved for every workload. Every one of the
**420 measured batches** passed its expected checksum. This measures the combined
library changes; no ablation assigns a speedup to an individual change. Unicode
correctness is covered by tests; these ASCII timings do not establish non-ASCII
throughput or Java/Foster equivalence for arbitrary Unicode inputs.

The harness builds both variants before timing, using separate dependency manifests
and immutable before/after source snapshots. Seven fresh sequential processes per
backend run five calibrated batches per workload; backend order reverses between
forks. Java receives two seconds of JIT warmup per workload; Foster receives two
warmup batches after calibration. Each measured batch is calibrated to at least
100 ms. The table reports medians of process medians. Timing includes parsing and
checksum accumulation, excluding compilation, startup, parser construction,
validation, and output. Builds, correctness tests, and samplers were inactive. Desktop
activity and CPU-frequency variation remain uncontrolled; process ranges are retained
in the JSON, and all paired workload comparisons improved.

## Separate native profiles and generated code

Seven fresh profiles per source variant produced **2,539 before samples** and
**2,298 after samples**, with zero context-read failures. All 280 profile-batch
checksums passed. Generated-body symbol mappings exactly match the linker maps:
118 before functions and 117 after functions.

| Aggregate native self-sample group | Before | After |
| --- | ---: | ---: |
| execution control | 26.2% | 29.8% |
| named heap machinery | 26.4% | 26.7% |
| StringCursor bodies | 11.3% | 0.4% |
| grapheme segmentation | 3.4% | 0.0% |
| checked reference loads | 1.0% | 0.7% |
| other Foster bodies | 12.8% | 20.4% |
| other named runtime | 6.0% | 8.2% |
| unresolved | 12.9% | 13.8% |

`grapheme_end` has 86 before samples and zero after samples. StringCursor bodies
fall from 286 to ten samples. The scalar/byte scanning helper `matching_prefix_end`
accounts for 5.0% of after samples.

The largest remaining individual after symbols are cached cancellation polling
(21.9%), `RtlFreeHeap` (10.4%), `RtlSizeHeap` (4.6%), and cached failure reads (3.5%).
Heap and execution-control costs remain useful follow-up targets. A higher relative
share after removing other work does not establish more absolute overhead or a
regression.

These are main-thread instruction-pointer self samples across setup, warmup, and
all four adaptive workloads, with roughly 64 Hz sampling despite the requested
1 ms interval. They are not inclusive costs, per-workload profiles, or throughput
measurements. Generated code lacks Windows unwind metadata, so deeper native
stacks are not inferred. The unresolved after share is 13.8%.

Generated Foster `.text` increases from **349,689 to 363,017 bytes** (about 3.8%) as
specialized byte paths, checkpoint checks, and Unicode fallback coexist. Static
helper relocations also increase slightly: cached polls 855→882, cached failure
reads 1,023→1,039, allocation references 190→194, and deallocation references
550→554. Static references do not measure dynamic invocation or allocation counts;
the speedup comes from doing less work per parse, not simply reducing total object
code size or the number of call sites.

Java timings were collected afresh. The JFR, GC, and JIT-inlining evidence from the
[immediately preceding comparison](taker-refresh-2026-11-08.md) remains applicable
to the unchanged Java side: all 49 class files are byte-identical, with identical
JVM and heap settings. Its diagnostics show inlining through parser/input helpers
and record ongoing allocations. Those instrumented samples are not used to derive
the new timing ratios.

## Correctness and validation

- The full Taker package has **46 passing tests with optimization enabled and
  disabled**. Eight new regression groups cover scalar versus grapheme counts,
  combining marks, regional-indicator flags, emoji/joiners, CRLF, mixed ASCII/Unicode
  transitions, predicate stopping, exact-literal mismatch checkpoints, numeric limits,
  non-ASCII digit rejection, floating-point exponent rollback, independent frames, unquoted Unicode CSV, and scalar-indexed diagnostics.
- All eight new regression groups were also compiled into a native consumer and
  executed with optimization enabled and disabled; both returned 42.
- The compiled Taker library was rebuilt on final source. Calculator, Unicode, and
  JSON consumers pass checks, all nine tests, and their sample runs. The standalone
  native application was rebuilt and printed `[12, -3, 45]` and its zero result.
- Both Foster agent-documentation tests pass. Changed Foster files pass formatting;
  JavaScript syntax and Git whitespace checks pass.
- The repository-wide Taker `verify.ps1` stops at pre-existing formatting drift in
  five untouched files: `apply`, `combinators`, `iso_dates`, `regex`, and `tokens`. Their hashes match the baseline. They were preserved, and
  the script's remaining library/consumer checks were run directly on final source.

Existing Taker changes in `src/main.fos` and `src/taker.fos` were preserved in the
before snapshot. Source differences measured here are exactly `chars.fos`, `csv.fos`, `diagnostics.fos`,
`lexical.fos`, `main.fos`, `numeric.fos`, and `taker.fos`; the README also documents
the scalar/byte contract. The Taker base revision is
`cdf6b9682b2d39eef1453e2a933068408267a966`. Java remains clean at
`f83dc3c349303bacad9edf5d19254c4424623e69`.

## Evidence and reproduction

[Supporting JSON](taker-cursor-access.json) retains all timing batches, process
ranges, source/compiler/runtime/executable hashes, native self samples and mappings,
object helper references, compiler phase reports, validation identities, and Java
class-identity verification. Frozen sources/compiler, native executables, raw logs,
objects/maps, fourteen raw sampling captures, and local analysis tools remain under
ignored `target/research/taker-cursor-access-final/`. Compiler phase diagnostics came from
separate builds and do not establish compiler-build performance changes.

The runtime harness now accepts `--taker` and `--before-taker` source projects, in
addition to the existing compiler comparison options. With preserved original and
updated Taker source trees:

```powershell
$env:PATH = 'C:/Program Files/Java/jdk-21/bin;' + $env:PATH
$env:FOSTER_NATIVE_CACHE_DIR = 'C:/Users/jason/git/foster/target/research/taker-frame-context/runtime-cache'
node benchmarks/harnesses/taker_runtime.cjs --native-only --forks 7 --compiler target/research/taker-cursor-access-final/compiler.exe --taker target/research/taker-cursor-access-final/after-library --before-taker target/research/taker-cursor-access-final/before-library --output target/research/taker-cursor-access-reproduction
```

Use the [native profiling instructions](../../tools/profiling/README.md) to build
mapped before/after executables with the matching symbol mapper. Capture native
samples only after uninstrumented timings finish.
