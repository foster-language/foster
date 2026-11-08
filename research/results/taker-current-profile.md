# Current native Taker comparison and hotspots

Measured 2026-11-07 on Windows AMD64 10.0.26300, AMD Ryzen 5 4500 6-Core Processor.
Compiler revision `3e8b68caf6d91090ddda3608c04aa843f3387d98` includes context
forwarding and bounded CFG poll coalescing. The release compiler SHA-256 is
`bb5ed85f469916ae0b28dccd52f16729336a34f2c4c6a4e21828cc3489815f84`.
Rust is 1.98.1 (48a229cea), LLVM 22.1.8, Cranelift 0.134.3; Java is Oracle
HotSpot 21+35-LTS-2513 with `javac --release 21` and a fixed 256 MB heap.

## Checksum correction

The first fresh run reproduced the historical workload. Profiles exposed extra
work inside the timed Foster checksum: `strings()` called `.length` on each parsed
string. Foster's `String.length` counts grapheme clusters through
`unicode::grapheme_end`, whereas the Java loop reads its string length directly.
The checksum accumulation itself is timed in both versions, even though checksum
validation and printing are outside the clock.

The harness now uses `.byte_length()` for its fixed ASCII string-result workloads.
This matches the expected lengths of 16 and 256 without an additional grapheme
traversal. No compiler, runtime, Taker library, input, or Java implementation changed.
The substitution is specific to these ASCII checksums; no Unicode API contract changed.

The original run is preserved in the raw timing/profile data. Native literal
latency was 48.706 µs with grapheme counting versus 13.912 µs with the corrected
checksum; scanning was 2053.050 versus 1374.895 µs. This is a benchmark correction,
not a compiler speedup. Integer workloads were unchanged, and differences between
their runs illustrate process/system variability. Earlier compiler before/after
reports measured the older combined parser-plus-checksum workload; their percentages
must not be transferred directly to this corrected workload.

## Corrected comparison

Median microseconds per parse; lower is better.

| Workload | Native Foster | Java | Native / Java |
| --- | ---: | ---: | ---: |
| Literal, 16 characters | 13.912 | 0.02462 | 565× |
| Integer, 9 digits | 20.969 | 0.05268 | 398× |
| Scan, 256 characters | 1374.895 | 0.57502 | 2391× |
| Trimmed integer | 34.626 | 0.11514 | 301× |

Seven fresh sequential processes per backend each run five measured batches per
workload; the table uses the median of process medians. Java receives two seconds
of JIT warmup per workload. Both implementations calibrate to at least 100 ms per
batch; Foster runs two additional warmup batches. Backend order reverses between
process repetitions. All 280 corrected measured batches passed their checksums;
the 280 historical-checksum batches also passed.

The internal monotonic timing includes parsing and checksum accumulation, excluding
compilation, startup, parser construction, validation, and printing. Every parse
requires complete consumption; scanning uses matching explicit ASCII predicates.
No builds, tests, or samplers ran concurrently with either timing run. Java remains
substantially faster on these fixed successful inputs; these numbers are not a
general language-performance comparison.

## New native hotspots

Seven separate corrected-checksum profile processes yielded **2463 main-thread
instruction-pointer self samples**. The largest groups are:

| Disjoint self-sample group | Samples | Share |
| --- | ---: | ---: |
| Cancellation-check body, `FosterContext::poll` | 511 | 20.7% |
| Poll wrapper, `foster_rt_v5_cancellation_point_in` | 180 | 7.3% |
| Cached failure reads | 111 | 4.5% |
| Context acquisition and May/generator discovery | 11 | 0.45% |
| Named heap allocation/free machinery | 494 | 20.1% |
| `StringCursor` method bodies | 242 | 9.8% |
| `grapheme_end` body | 134 | 5.4% |
| Checked reference-load helpers | 60 | 2.4% |
| Other Foster bodies | 290 | 11.8% |
| Other/unclassified code | 430 | 17.5% |

The broader execution-control classifier totals 813 samples, **33.0%**. Context
acquisition/discovery is now small; repeated polling and status handling remain
the largest runtime group. The poll body still checks cleanup state, the embedding
cancellation probe, and actor cancellation state even for ordinary successful
execution. A fast path for an inactive cancellation context is the next runtime
candidate, while retaining failure observation, callback scopes, and actor fairness.

Heap traffic is the second large category. `RtlFreeHeap` alone has 210 samples
(8.5%); `RtlSizeHeap` has 91 (3.7%). This category includes identifiable heap/Rust
allocation wrappers, not inferred caller costs or unidentified heap internals.
An allocation census by layout/call site should precede choosing an allocator or
scalar-replacement change. Source inspection suggests cursor/Input copies and
temporary enum results as candidates; self samples do not establish which objects
account for the allocations.

Generated symbols were mapped back to source names using matching optimized native
preparation, with all 118 body IDs checked against the corresponding linker map.
Named cursor hotspots include `StringCursor.next_scalar` (2.2%), `scalar` (2.0%),
`next` (1.7%), `boundary?` (1.6%), and `restore` (1.1%). Taker's `skip` is 2.2%,
`reader` 1.4%, and `current_char` 1.0%; those latter three are in "other Foster bodies."

Grapheme segmentation did not disappear after correcting the checksum: it also
runs inside the parser. In sibling `taker_foster/src/chars.fos`, `scan` calls
`text.length` for the minimum check, calls it again when passing a count to `skip`,
and then `skip` reads through the prefix again. `matching_prefix` already had an
advanced cursor/checkpoint. Reusing that progress, with appropriate character-count
semantics, is a concrete library optimization candidate. The numeric parser also
repeatedly constructs readers via `current_char` and `skip`. These observations
explain useful work to investigate; the aggregate profile does not provide
per-workload attribution or the speedup from changing any one routine.

## Profile limits and validation

The sampler briefly suspends the main thread and reads its AMD64 instruction pointer.
Linker-map function ranges resolve local/generated and private Rust symbols; local
DbgHelp information resolves external symbols. Generated code lacks Windows unwind
metadata, so no deeper call stacks are inferred. The requested 1 ms interval produces
about 64 samples/second. All corrected captures had zero context-read failures and
all 140 emitted profile-batch checksums passed. The preserved original-checksum
captures contain 2281 samples, also with zero failures and 140 checked batches.

Profiles cover all four adaptive workloads and include setup/warmup; faster code
executes more iterations. Profile process CPU times and before/after sample shares
must not be used as throughput measurements. Percentages are aggregate self time,
not inclusive costs; nearby small categories should not be overinterpreted.

The corrected consumer passes the checkout compiler's `check`, the benchmark passes
Foster formatting, and both agent-documentation tests pass. The standalone symbol
mapping tool was compiled against the matching release Foster library and produced
the same mapping as the diagnostic preparation. No compiler/runtime source changed.
All 51 corrected application-source hashes were verified after measurement; only
`benchmarks/taker/main.fos` differs from the preserved historical-checksum run.
The existing modified Foster Taker sources remain untouched. Foster Taker is based
on `cdf6b9682b2d39eef1453e2a933068408267a966`; Java Taker is clean at
`f83dc3c349303bacad9edf5d19254c4424623e69`.

## Evidence and reproduction

[Timing batches, identities, and original-run comparison](taker-current-profile.json)
and [symbol-level profiles, mapping, groups, and capture metadata](taker-current-hotspots.json)
retain the evidence. Raw captures, binaries, maps, logs, and temporary tools remain
under ignored `target/research/taker-current-profile/`.

```text
node benchmarks/harnesses/taker_runtime.cjs --native-only --forks 7 --compiler target/release/foster.exe --output DIRECTORY
```

Use the [Windows profiler and symbol-mapping instructions](../../tools/profiling/README.md)
to build a separate mapped executable and collect samples only after timing/builds/tests
finish. The runtime cache was workspace-local at
`target/research/taker-frame-context/runtime-cache`.
