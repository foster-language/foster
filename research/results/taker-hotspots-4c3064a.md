# Current native Taker hotspots

Fresh instruction-pointer sampling of committed Foster `4c3064a`, using the
exact native object, Rust entry source, and runtime archive captured by the
[latest Java comparison](taker-java-4c3064a.md). Seven independent captures yield
**2,553 main-thread self samples**, zero context-read failures, and no unresolved
symbols. All **140 profile-run batch checksums** pass.

## Hotspots

| Function or nonoverlapping sample group | Samples | Self share |
| --- | ---: | ---: |
| Allocation/free, including Foster wrappers and mimalloc | 534 | 20.9% |
| `matching_prefix_end` | 306 | 12.0% |
| Memory copy/set | 204 | 8.0% |
| Context getter and named May/TLS lookup routines | 181 | 7.1% |
| Generated cleanup routines | 147 | 5.8% |
| `string_match` closure | 129 | 5.1% |
| `at_checkpoint` | 97 | 3.8% |
| `signed_number` | 82 | 3.2% |
| Checked reference load/store helpers | 82 | 3.2% |
| `List.copy_slice` | 54 | 2.1% |
| `Bytes.utf8_valid?` | 54 | 2.1% |
| `String.byte_length` | 52 | 2.0% |

The largest individual symbol is `matching_prefix_end` (12.0%), followed by
`memmove` (7.5%). Other individual shares include `mi_free` (5.1%), the literal
matcher closure (5.1%), the Foster allocation wrapper (4.9%),
`mi_zalloc_aligned` (4.2%), and `foster_rt_v5_execution_state_v2` (4.0%). The
7.1% lookup group adds the getter's self samples to named generator context-stack
and May thread-local lookup routines; it is not an inclusive stack attribution.

Allocation/free, copying, and generated cleanup together account for **34.7%**
of observed self samples. This remains the largest combined area to investigate.
No samples land in out-of-line cancellation/scheduling services or failure-pending
helpers in this ordinary inactive run. Inline poll/failure checks remain inside
generated-body samples; this does not show that polling costs nothing.

## What the source supports investigating next

1. **Reduce per-parse managed result/state allocations.** Taker's `Input`,
   `Matched`, and `ParseResult` carry Strings, Lists, and generic payloads across
   calls. They fall outside the recent scalar-only, local aggregate placement
   proofs. Extending placement/elimination to those paths requires preserving
   their ownership, result origins, and cleanup rather than simply broadening
   the scalar eligibility predicate.
2. **Reduce byte-span construction and checkpoint bookkeeping.**
   `StringCursor.copy_text_span` checks boundaries, slices bytes, and decodes the
   result; `Bytes.slice` currently stages bytes through a list. UTF-8 validation
   and copying appear separately in the profile. A validated-span path could
   avoid staging/revalidation while retaining the owned String contract and
   scalar-alignment checks. `at_checkpoint` independently calls `String.copy`
   and `active.copy_slice`; String copying may share immutable bytes, so this
   is not evidence that every checkpoint deep-copies all text.
3. **Inspect the remaining scanner and callable/context boundaries.**
   `matching_prefix_end` is the hottest generated body and invokes its predicate
   per scalar. Predicate specialization and further invocation-context forwarding
   are candidates, subject to callback effects, exact callback counts, actor
   isolation, and existing fairness/cancellation rules.

These are proposed experiments grounded in samples and source inspection, not
measured speedups. The profile has no call stacks and cannot assign all allocator
or memory-copy samples to individual parser functions.

Relevant source locations are `taker_foster/src/chars.fos:77`,
`taker_foster/src/lexical.fos:22`, `taker_foster/src/taker.fos:105`,
`library/core/string.fos:647`, and `library/core/bytes.fos:136`.

## Code identity and method

The timing and diagnostic executables have exactly matching linked `.text`
bytes, size (**737,792 bytes**), and RVA (**4096**). Their code-section SHA-256 is
`ce5e3d512135d0669bb916a193b2c8581529b1112a9fdbb929ea30f41f75381e`.
The diagnostic only adds a linker map; it reuses the captured runtime archive,
avoiding a different runtime-cache build. All **117 generated body IDs** exactly
match the source-name mapping produced with the matching release Foster library.

Sampling uses the existing Windows AMD64 `native_sample.ps1` main-thread
instruction-pointer sampler. It requests 1 ms intervals but delivers roughly
64 Hz on this machine. It briefly suspends the target and does not reconstruct
deeper stacks because generated code lacks Windows unwind metadata. These are
self samples across setup, calibration, warmup, and all four workloads, not
per-workload costs or inclusive call costs. Profiler wall/CPU times are not used
as throughput results. Builds and tests finish before sampling.

Compiler SHA-256:
`e4c838c4b60165e5b0c7ac06439acf23bcd3cce9d3ee7521c43006d742103471`.
Taker revision: `b41699487bc707fed75f981933de13b48f8d08d7`.
Native object SHA-256:
`1fd10a6b09fb0dfcc8185553ca465c11563630ad28003aab5cac870b14ec2bc0`.
Production mimalloc remains enabled. Hardware is the AMD Ryzen 5 4500 on Windows
AMD64 10.0.26300 used by the timing comparison.

The [raw JSON](taker-hotspots-4c3064a.json) retains every sampled instruction
pointer, symbol histogram, profile checksum output, classification pattern,
and artifact hash. The [experiment directory](../experiments/taker-hotspots-4c3064a/README.md)
contains the relinker, analyzer, and reproduction instructions. Raw maps,
executables, source-symbol TSV, and logs remain under ignored
`target/research/taker-hotspots-4c3064a`.
