# Escape analysis and scalar replacement for temporary records

Measured 2026-11-07 on Windows x64 (10.0.26300), AMD Ryzen 5 4500 6-Core Processor,
Rust 1.98.1 (48a229cea), Cranelift 0.134.3. Both compilers are release builds and
compile identical sources with native optimization enabled.

The baseline is `c4931b59cf25374662243518a256f95d9bfeac64`, including borrowed-method
inlining. The changed compiler adds block-local escape analysis and scalar replacement
after that inlining and before the existing scalar optimizer.

## Native execution

All workloads run 2,000,000 iterations.

| Workload | Before median ms | After median ms | Speedup | Runtime reduction |
| --- | ---: | ---: | ---: | ---: |
| Fresh records and field reads | 295.767 | 157.307 | 1.880x | 46.8% |
| Fresh records with inlined methods | 298.970 | 157.918 | 1.893x | 47.2% |
| Fresh records with field mutation | 299.964 | 162.618 | 1.845x | 45.8% |
| Reused-record control | 163.903 | 165.284 | 0.992x | -0.8% |
| Scalar-loop control | 162.451 | 160.148 | 1.014x | 1.4% |

The fresh-record sample ranges do not overlap: direct reads were 288.9–318.8 ms
before and 148.3–169.0 ms after; methods were 291.2–311.2 ms before and
155.0–180.4 ms after; mutation was 285.5–332.0 ms before and 153.1–171.4 ms after.
Both control ranges overlap substantially.

The method case exercises composition with the preceding inlining change: the baseline
already inlines `sum()`, while scalar replacement additionally removes the temporary
record allocation. The mutation case checks updated field contents on each iteration.

## Allocation census

Separate instrumented runs use 100,000 iterations and count Foster allocation hooks
around native entry execution. They do not measure all Rust/host allocations, peak
live memory, or RSS. Requested bytes are cumulative.

| Workload | Allocations before / after | Requested bytes before / after | Deallocations before / after |
| --- | ---: | ---: | ---: |
| Fresh records | 100000 / 0 | 4800000 / 0 | 100000 / 0 |
| Reused-record control | 1 / 1 | 48 / 48 | 1 / 1 |
| Scalar-loop control | 0 / 0 | 0 / 0 | 0 / 0 |

All three perform 200003 cancellation polls in both versions. The other six existing
profiling workloads also retain their allocation, deallocation, copying, and polling
counts. [Census records](record-scalar-replacement-allocations.json) contain all nine
workloads and their checked results. Census collection overlapped builds; its timing
and unsupported diagnostic polling-bypass measurements are deliberately excluded.

## Warm native builds and executable size

| Workload | Before build ms | After build ms | Before bytes | After bytes |
| --- | ---: | ---: | ---: | ---: |
| Fresh records | 499.404 | 481.765 | 397312 | 395776 |
| Fresh records with methods | 482.645 | 495.203 | 397312 | 395776 |
| Fresh records with mutation | 477.963 | 495.949 | 397824 | 395776 |
| Reused-record control | 484.534 | 500.658 | 397824 | 397824 |
| Scalar-loop control | 485.972 | 524.084 | 394752 | 394752 |

Build medians range from 3.5% lower to 7.8% higher. The largest increase is in the
unchanged scalar control. Three pairs, including process startup, checking, optimization,
entry-shim compilation, and linking, do not isolate optimizer cost or establish a
general build-time regression. The fresh-record executables shrink by 1536–2048 bytes;
control sizes are unchanged.

## Scope and correctness

Eligible records are complete, non-generic, have at most 32 fields of type `()`, `Bool`,
`Int`, `Float`, `CodePoint`, or `Byte`, and have no destructor. Their SSA move and
copy-on-write aliases must remain in the creation block, with only field reads, field
writes, and drops. Returns, remaining calls, references, captures, aggregate storage,
and control-flow edges cause escape. Parameter/capture-backed storage and reference
bindings are excluded. State is bounded to 4096 field entries per function, and a VM
register-space guard keeps records when additional temporaries might exceed its limit.

Field values are snapshotted at construction and assignment. This preserves earlier
values when source bindings change and preserves copy-on-write snapshots. Eliminated
record IDs become unowned Unit placeholders until ordinary dead-value removal. The
pass rebuilds flow, projection, and cleanup evidence and checks surviving shapes,
storage roots, and reference bindings. Other owned objects and callbacks remain intact.

Validation:

- The existing 287 compiler-core tests passed, plus the new register-space fallback test.
- All 90 enabled native tests passed; the existing profiling test remains ignored by default.
- Seven new integration tests passed on optimized/unoptimized VM bytecode, including
  serialization round trips and native preparation. They cover method composition,
  field mutation, constructor/assignment snapshots, signed zero, NaN, Bool, CodePoint,
  Unit, escape contexts, borrowed-binding replacement, deferred initialization,
  destructors, checked failures, and state budgets.
- The new native allocation regression requires exactly ten record allocations without
  optimization and zero with optimization, with all storage reclaimed. Native tests also
  check destructor output and cleanup of retained managed owners on arithmetic failure.
- Both agent-documentation tests passed. New Foster sources pass checking and formatting.
- The allocation profiling test passed before and after the change, checking every result.

## Reproduction and limits

Freeze the baseline and changed release compilers, then run:

```text
node benchmarks/harnesses/record_scalar_replacement.cjs BEFORE_COMPILER AFTER_COMPILER target/research/record-scalar-replacement/run
```

The harness builds an untimed artifact for each pair, collects three alternating warm
build pairs, finishes all builds, then runs two warmups and nine alternating execution
pairs. Every result is checked against an independently specified checksum. Runtime
timings include process startup, printing, and cleanup. No builds or tests from this
investigation overlapped the paired benchmark. The runtime cache is workspace-local
unless `FOSTER_NATIVE_CACHE_DIR` is supplied.

Allocation censuses use the existing ignored
`native::runtime::profiling::profile_native_runtime` test at each revision, retaining
`target/native-runtime-profile/results.json` before the next run. The report keeps its
counters separately from normal runtime measurements. Binaries, caches, full profiling
logs, and generated inputs remain under ignored `target/`.

[Raw paired samples](record-scalar-replacement.json) retain hardware, toolchain,
checksums, source hashes, executable sizes, local artifact paths, and compiler hashes:

- Before: `4416a65988279f6fdc64e45629d1de6e0fb793378c2938458f3610326b3ddd2a`
- After: `34c157ce757c4e746407222fe523366dcd7ca5b7050e4e15de2512d49b45ecee`

These results apply to the selected microbenchmarks on this machine. The first pass
does not perform interprocedural escape analysis, scalarize records across CFG edges,
or replace records containing managed fields or destructors.
