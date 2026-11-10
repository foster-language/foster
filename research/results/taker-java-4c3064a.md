# Native Foster versus Java Taker at 4c3064a

Fresh comparison of committed Foster `4c3064af55deceb5b1c1bdb60dbf751af71b2360`
against the sibling Java Taker source snapshot. Both benchmark consumers were
rebuilt. Foster uses production mimalloc; Java is Oracle HotSpot 21+35-LTS-2513
with `javac --release 21`, matching the established comparison configuration.

Median microseconds per parse; lower is better. The ratio divides native Foster
time by Java time.

| Workload | Native Foster, µs | Java, µs | Foster/Java time ratio |
| --- | ---: | ---: | ---: |
| literal16 | 1.115 | 0.02352 | 47.4× |
| integer9 | 0.944 | 0.05200 | 18.2× |
| scan256 | 20.274 | 0.57668 | 35.2× |
| trimmed_integer | 5.682 | 0.12226 | 46.5× |

Java remains **18.2–47.4× faster** on these fixed ASCII workloads. This is a fresh
throughput comparison, not a new hotspot profile or an optimization speedup claim.
The recent local aggregate optimizations do not change the generated Taker
object: it matches the previous inline-aggregate investigation byte-for-byte.
They improve eligible local-record workloads but have not closed this gap.

## Method and validation

Seven fresh sequential processes per backend, with backend order reversed on
alternate pairs. Each process measures five batches per workload; summaries are
medians of seven process medians. Java receives two seconds of JIT warmup per
workload and `-Xms256m -Xmx256m`. Both implementations calibrate batches to at
least 100 ms; native Foster performs two additional warmup batches.

All **280 measured batch checksums pass**: 140 native and 140 Java. Foster Taker's
**46 library tests pass in each optimization mode** through the VM. The benchmark
consumer also passes source checking. Builds, tests, and profilers were inactive
during measured execution. Compilation, startup, parser construction, validation,
and reporting are excluded; parsing and checksum accumulation are included.

Inputs are the existing successful ASCII literal, integer, scan, and trimmed
integer cases. Complete consumption and scan predicates match. Foster uses
constant-time `byte_length()` for string-result checksums; Java uses constant-time
`String.length()`. These counts agree for these inputs. This does not benchmark
arbitrary Unicode or malformed input, actor throughput, memory, or tail latency.

Observed process-median ranges, in microseconds:

| Workload | Native range | Java range |
| --- | ---: | ---: |
| literal16 | 1.087–1.118 | 0.02299–0.02446 |
| integer9 | 0.922–0.973 | 0.05044–0.07498 |
| scan256 | 19.897–20.492 | 0.57190–0.58035 |
| trimmed_integer | 5.532–5.906 | 0.10430–0.15377 |

Ranges are observations, not confidence intervals. Historical comparisons are
unpaired; no performance change is attributed to individual recent commits.

## Provenance and reproduction

Foster Taker is unchanged at `b41699487bc707fed75f981933de13b48f8d08d7`.
All **37 Java source hashes**, including the benchmark consumer, match the
preceding inline-poll comparison. Every current input hash is recorded in the
[raw JSON](taker-java-4c3064a.json), alongside all batch samples and process medians.

Machine: AMD Ryzen 5 4500, Windows AMD64 10.0.26300, Rust 1.98.1,
Cranelift 0.134.4. Release compiler SHA-256:
`e4c838c4b60165e5b0c7ac06439acf23bcd3cce9d3ee7521c43006d742103471`.
Generated native object SHA-256:
`1fd10a6b09fb0dfcc8185553ca465c11563630ad28003aab5cac870b14ec2bc0`.
The runtime archive hash differs from the earlier experiment and is recorded
separately; identical generated Taker code does not imply identical linked images.

The existing `benchmarks/harnesses/taker_runtime.cjs` harness compiled Java
sources directly and built the native consumer with the checkout compiler:

```powershell
# Put C:/Program Files/Java/jdk-21/bin first on PATH.
node benchmarks/harnesses/taker_runtime.cjs --native-only `
  --compiler target/research/taker-java-4c3064a/compiler.exe `
  --output target/research/taker-java-4c3064a --forks 7
```

Object/archive capture used the unchanged
`research/experiments/actor-regression/rustc_capture.rs` wrapper, with actor
wrapping disabled and the real Rust compiler selected through
`FOSTER_RESEARCH_RUSTC`. It does not inject counters or override the allocator.
The compiler snapshot, binaries, classes, objects, entry source, and logs remain
under ignored `target/research/taker-java-4c3064a`.
