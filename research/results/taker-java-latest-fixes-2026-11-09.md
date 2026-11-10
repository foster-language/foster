# Taker versus Java after the borrowed-callable fix

The latest Foster working tree remains **18.8–51.0 times slower than Java** on
these four warmed ASCII workloads. The borrowed-effectful-callable crash fix is
present, but it does not change the generated code for these Taker workloads:
the previous and latest compilers produce identical native objects, entry
sources, runtime archives, and linked `.text` sections. Their small timing
differences are measurement variation, not an optimization effect.

## Fresh comparison

Times are ns/parse, using the median of nine fresh processes' batch medians.
Lower is better. All **540 batch checksums pass**.

| Workload | Previous native | Latest native | Java 21 | Latest / Java |
| --- | ---: | ---: | ---: | ---: |
| literal16 | 1,046.47 | 1,045.78 | 22.47 | 46.6x |
| integer9 | 895.63 | 900.07 | 47.96 | 18.8x |
| scan256 | 12,740.94 | 12,742.64 | 564.84 | 22.6x |
| trimmed_integer | 5,108.00 | 5,121.95 | 100.40 | 51.0x |

Java's trimmed-integer process medians range from 99.61 to 126.32 ns; the latest
native range is 5,114.54–5,129.01 ns. That Java variation affects the exact ratio.
The [raw comparison](taker-java-latest-fixes-2026-11-09.json) retains every batch,
fork median, range, input hash, compiler-source hash, and native artifact identity.
All benchmark and sibling Taker source hashes match the
[previous callable-specialization comparison](taker-java-callables-2026-11-09.json).

## Fresh native profile

Seven separate captures collect **3,269 main-thread self samples**. All **140
profile batch checksums** pass, with zero context-read failures or unresolved
symbols. All 117 generated body IDs match the source-symbol map. The diagnostic
and timing executable have exactly identical `.text` bytes, size, and RVA.

| Function or nonoverlapping sample group | Samples | Self share |
| --- | ---: | ---: |
| Allocation/free wrappers and mimalloc | 714 | 21.8% |
| `matching_prefix_end` | 514 | 15.7% |
| Memory copy/set | 266 | 8.1% |
| Generated cleanup | 231 | 7.1% |
| `at_checkpoint` | 183 | 5.6% |
| Literal matcher closure | 168 | 5.1% |
| Checked-reference load/store helpers | 134 | 4.1% |
| `signed_number` | 122 | 3.7% |
| `String.byte_length` | 100 | 3.1% |
| `List.copy_slice` | 58 | 1.8% |

Allocation/free and generated cleanup together account for **28.9%**; adding
memory copy/set gives **37.0%**. These groups exclude retain/release work inside
ordinary generated bodies. `memmove` alone has 250 samples (7.6%).

No samples land in the named context-lookup, out-of-line poll-service, or
failure-pending helpers. Inline poll/failure checks and callable dispatch guards
remain inside generated-body samples; these zero counts do not measure their
cost. The [raw profile](taker-latest-fixes-profile-2026-11-09.json) retains every
instruction pointer, symbol histogram, source mapping, and validation result.
Sampling covers setup, calibration, warmup, and all four workloads. It provides
self attribution, not call stacks or per-workload cost attribution.

## Remaining allocation traffic

A separate instrumented census runs 1,000 parses per workload, including parser
setup and excluding runtime initialization and final printing. Every execution
checks successful results and complete reclamation. The control disables only
managed caller-provided result slots in the same prepared program.

| Workload | Allocation requests | Requested bytes | Approximate requests/parse |
| --- | ---: | ---: | ---: |
| literal16 | 24,008 | 863,304 | 24 |
| integer9 | 20,005 | 742,177 | 20 |
| scan256 | 28,007 | 1,273,528 | 28 |
| trimmed_integer | 128,033 | 4,999,526 | 128 |

All counts are identical with managed result slots enabled and disabled; there
are **zero eligible managed placement sites**. These are allocation requests,
not live object counts. The setup contribution means the last column is an
approximation. The raw comparison JSON includes both control and enabled rows.

## What to target next

1. **Eliminate temporary parser state and managed results across calls.**
   `Input` is passed into parser callables or nested in `Matched`; `Matched` is
   wrapped in the returned `ParseResult` enum. Current local placement proofs
   stop at these boundaries. The next useful extension needs storage-group
   locality across calls and enclosing records/enums, while preserving child
   identity, ownership transfer, and failure/cancellation cleanup. Bigger scope
   arenas alone do not eliminate these escaping intermediate representations.
   The trimmed parser's composition of `between` and two `skip_while` parsers
   amplifies this cost to roughly 128 requests per parse.
2. **Specialize the scanner loop as a whole.** The current bounded inliner
   handles small scalar callbacks; managed parser bodies still use direct calls
   with the existing capture ownership. Carrying known parser/predicate targets
   through captures and arguments would let bounded specialized bodies remove
   repeated callable guards in the loop. Independently, proven local reference
   homes could be promoted to scalar SSA values with correct writeback at every
   exit. Both require preserving callback effects, call counts, failures, and
   polls. The 15.7% scanner and 4.1% checked-reference shares motivate this work;
   they do not predict its speedup.
3. **Reduce checkpoint and wrapper copying after those boundaries are visible.**
   `at_checkpoint` copies the source String and active-frame list, and returns
   another managed `Input`. String copying can share immutable bytes, so the
   profile is not evidence that every checkpoint deep-copies the text. The byte
   span optimization removed list staging, but remaining wrapper construction,
   list copies, and copies required by the current ownership representation
   still deserve investigation.

This native evidence identifies concrete costs to remove. It does not establish
which Java JIT transformations occur or prove that any one pass will close the
entire gap; Java was measured for throughput, not profiled in this experiment.

## Provenance and reproduction

Host: AMD Ryzen 5 4500, Windows 10.0.26300 x64. Java: JDK 21+35-LTS-2513,
`javac --release 21`, `java -Xms256m -Xmx256m`. Foster: optimized native codegen
with production mimalloc. The compiler executable uses Cargo's optimized test
profile (`opt-level = 2`), matching the previous comparison. Its refresh with
`cargo test --test agent_documentation --no-run` verified it was up to date.

The checkout is based on `4c3064af55deceb5b1c1bdb60dbf751af71b2360` with the
existing working-tree optimizations and borrowed-callable fix. The raw data
records the dirty status and 537 compiler/runtime/library source hashes rather
than representing the base commit as the measured source. Taker is unchanged
at `b41699487bc707fed75f981933de13b48f8d08d7`; Java inputs are identified by
their complete source hashes.

Native object SHA-256:
`75199d11b7b2c597cdb9e8ac201cc7327c4bf21efdb0920e516dd19ab5f9f5b7`.
Both variants and the diagnostic have `.text` SHA-256
`d5cf2f1849edec6aca612c7c98dc52e912b31db68dbeda75aef99f730881a86c`
(741,888 bytes, RVA 4,096).

Java warms up for two seconds per workload. Both implementations calibrate to
at least 100 ms, and native Foster performs two extra warmup batches. Each
process reports five measured batches per workload; nine forks rotate three
backends through all order positions. Builds, tests, allocation instrumentation,
and profilers finish before or start after the normal timing phase. Parser
construction and output are outside timed parse loops. ASCII inputs align byte,
Unicode-scalar, and Java UTF-16 length checksums for these cases.

The [experiment instructions](../experiments/taker-latest-fixes/README.md)
describe the harness, capture wrapper, exact-code relinker, symbol mapping,
sampler, and allocation census. Executables, maps, and logs remain under ignored
`target/research/taker-latest-fixes`.
