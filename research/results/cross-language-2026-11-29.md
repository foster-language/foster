# Foster, Rust, Swift and Koka native comparison

Measured November 29, 2026 on AMD Ryzen 5 4500 (6 cores), Ubuntu 22.04.5
under WSL2, Linux 6.18.58.1, x86-64, glibc 2.35.
[Raw samples, commands, source fingerprints and checksums](cross-language-2026-11-29.json).
[Workloads and reproduction instructions](../../benchmarks/cross_language/README.md).

## Findings

Rust and Swift execute all four selected workloads faster than Foster. Foster
executes these implementations faster than Koka, including its improved vector
formulation. These results compare complete native programs and their normal
representations and runtime policies; they do not establish a language-wide
ranking or isolate a particular reference-count optimization.

Foster takes 1.18â€“1.80 times Rust's elapsed runtime and 1.15â€“2.81 times Swift's.
Foster is 1.20â€“8.94 times faster than the selected Koka implementations. Warm
source-to-executable builds are 20.12â€“27.31 times Rust's build time, 5.99â€“7.49 times
Swift's and 1.43â€“1.75 times Koka's.

Earlier Foster-before/after improvements use different workloads and timing
conditions. They are not performance comparisons against these other compilers.

## Toolchains and preserved compiler

- Foster: the exact current checkout at `HEAD`, including all existing
  uncommitted ownership, uniqueness, forwarding, collection-shape, index-range
  and private-callee work. The optimized compiler-library driver was rebuilt
  from a native Linux source copy with Rust 1.96.1. No compiler source was edited
  for this comparison.
- Rust: `rustc 1.96.1 (31fca3adb 2026-06-26)`, the installed Linux toolchain.
- Swift: official Swift 6.4.3 release, `x86_64-unknown-linux-gnu`.
- Koka: official 3.2.9 release, C backend with GCC 11.4.0.

The Rust version is the installed toolchain, not a claim about the newest Rust
release. Toolchain versions, backend choices and host configuration matter.
Swift and Koka were obtained from their official distribution sites:
[Swift Linux installation](https://www.swift.org/install/linux/tarball/),
[Koka 3.2.9 release](https://github.com/koka-lang/koka/releases/tag/v3.2.9).

Foster source HEAD: `37645179fa5c50b3ae9058ba533490a123b104ff`.
Frozen Linux Foster driver SHA-256: `6c02a2eaa0de0d6b0589647afd40fd645097b3a61980998f1612353aaf03b93d`.
All 52 previously modified/untracked files retain their starting SHA-256 values.
The earlier benchmark reports and compiler changes are untouched. Only new
benchmark sources, harness, documentation and this result pair were added.

## Equivalent work

Every kernel performs 20 million iterations with a runtime seed of
`41 + number_of_user_arguments`. The recurrence is
`state = (state * 48271) % 2147483647`.

1. Scalar: sum successive recurrence values.
2. Borrowed record: use recurrence parity to select between a record's `value`
   and `value + 1`; sum results. The record also carries text.
3. Owned update: pass and return a record through an update function applying
   the recurrence to its numeric field, preserving text; sum updated values.
4. Indexed collection: initialize 64 elements to 0â€“63; read `state % 64`, replace
   it with `(old + state) % 2147483647`, advance state and sum old values.

Foster uses owned records and `List<Int>`; Rust uses structs and `Vec<i64>`;
Swift uses structs and `Array<Int64>`; Koka uses records and `vector<int64>`.
Koka uses tail-recursive accumulator loops and a local vector binding for
mutation. Its read-only record helper declares a borrowed `^` parameter.
No inlining barriers, black boxes, forced allocations or manual unchecked
indexing are added. Scalar replacement and other valid optimizations are allowed.

All tested values are nonnegative and fit signed 64-bit arithmetic. Rust enables
overflow checks; Swift and Foster retain normal arithmetic checks. Koka's machine
integers wrap, and its remainder operator has different behavior outside this
positive, nonzero-divisor domain. Those cases are not exercised. Foster retains
its normal cancellation polls; the other programs do not implement equivalent
cancellation. Representation, safety and runtime-policy costs are included.

## Protocol

The same physical machine, Linux environment and native Linux filesystem are
used for every language. The Windows-mounted workspace is not used for timed
compiler inputs, toolchains, caches or outputs. There are no comparison runs
mixing Windows programs with Linux programs.

The final harness uses a native-only PATH for all compiler subprocesses.
An untimed file-access audit found that an earlier Foster build still probed
its original mounted source tree, and inherited Windows PATH entries added
failed tool-alias searches. That setup and its timing batches were discarded.
The identical Foster sources were rebuilt from a native Linux copy, and PATH
lookup was restricted to native directories. Warmed `strace -f -e trace=file`
audits of all four Foster workloads then recorded **zero Windows-mounted path
operations**. No estimated
filesystem cost was subtracted from the published times: the final tables use
newly measured samples under the corrected environment. Compiler bootstrap
artifacts themselves may reside in the ignored workspace; they are not read
as timed user-build inputs or runtime caches.

Optimization flags:

- Foster: release-built library driver with native `optimize: true`.
- Rust: `--edition=2024 -C opt-level=3 -C overflow-checks=yes`.
- Swift: `-O -whole-module-optimization`.
- Koka: `-O2 --no-debug --cc=gcc`, including C compilation and linking.

Before timing, every program is built and checked for zero, one and three user
arguments against independent Python integer/vector models. All timed runs use
zero user arguments. Every execution output is checked.

Five fresh entry-module builds per compiler/workload provide compile medians.
Unique run IDs and filenames prevent Koka from reusing a previously compiled
benchmark module. Installed standard libraries, SDK imports and Foster's native
runtime cache are warmed. Compiler bootstrap, installation and first-use runtime
compilation are excluded. These are **warm compile-to-executable** times, not
cold-toolchain or incremental-cache-hit measurements of the user module.

All builds finish before runtime timing. Two execution warmups precede 12 samples
per compiler/workload. Compiler order rotates across samples. Runtime includes
process startup, output and cleanup. All samples are retained. Background builds,
reference calculation and validation do not overlap runtime measurements.

## Runtime medians

Milliseconds; lower is better.

| Workload | Foster | Rust | Swift | Koka |
| --- | ---: | ---: | ---: | ---: |
| Scalar recurrence | 88.489 | 74.998 | 77.096 | 115.543 |
| Borrowed record + branch | 224.707 | 129.987 | 79.958 | 324.594 |
| Owned record update | 136.574 | 76.047 | 78.447 | 163.319 |
| Indexed collection update | 140.051 | 95.654 | 97.548 | 1251.692 |

Rust and Swift are close on scalar, owned-update and indexed-update workloads;
the borrowed-record branch case shows a larger difference. This experiment does
not attribute their generated-code differences to a specific compiler pass.
The runtime distributions and individual samples are retained in JSON.

## Warm compile-to-executable medians

Seconds; lower is better. This includes frontend work, native code generation
and executable linking, using installed/warmed library artifacts.

| Workload | Foster | Rust | Swift | Koka |
| --- | ---: | ---: | ---: | ---: |
| Scalar recurrence | 2.769 | 0.101 | 0.370 | 1.586 |
| Borrowed record + branch | 2.816 | 0.112 | 0.387 | 1.629 |
| Owned record update | 2.791 | 0.111 | 0.379 | 1.610 |
| Indexed collection update | 2.788 | 0.139 | 0.465 | 1.945 |

Foster's nearly constant roughly 2.8-second build time suggests substantial fixed
per-invocation cost for these small modules. Phase profiling would be required
to attribute that cost. The standard-library import and compilation models differ
between languages, and are part of this end-to-end build measurement.

## Koka formulation control

An exploratory higher-order `while` vector implementation measured about
1724 ms. Its equivalent nested tail-recursive formulation passed the same
checksums and ran at about 1310 ms in untimed correctness trials. The final
balanced, native-only batch measured 1251.69 ms for that selected formulation.
The final table uses this faster version. The original source remains as
`benchmarks/cross_language/vector-while.kk`; its earlier samples and source
fingerprint are retained as an exploratory control. These cross-batch numbers
are not pooled and are not a paired statistical estimate of the formulation's
effect.

Inspection of the initial generated C found reference-cell and effect-continuation
machinery in the stateful vector loop; the tail-recursive scalar C had neither
reference-cell operations nor yield checks. This is code-structure evidence,
not a CPU-time attribution. The vector result is sensitive to collection
representation and local-state/effect lowering, and is not evidence that Koka's
reference-counting algorithm is generally slower by the table's factor.

The final batch was repeated after choosing the faster vector formulation,
formatting the Rust sources, rebuilding Foster from native sources and removing
Windows PATH lookup. The final source hashes and all main-table samples
come from that batch. Earlier exploratory timings are not pooled into it.

## Validation and artifacts

- All 16 final programs agree with independent checksums for three argument
  counts; all timed/warmup execution results are checked.
- Both Koka vector formulations were checked against the same reference.
- New Foster sources pass checkout-compiler checking and formatting checks.
- Rust sources pass `rustfmt --check`; Python harness syntax is checked.
- `cargo test --test agent_documentation`: 2 passed, 0 failed.
- Starting-file hashes confirm all 52 existing dirty files are unchanged.

Workspace logs, initial snapshots and downloaded toolchains are under ignored
`target/research/cross-language/`. Native Linux toolchains, executable files,
generated C and runtime/build caches and the native source snapshot remain in
`/home/jason/.cache/foster-cross-20261129/`. Installation and setup logs are not
benchmark measurements. These four kernels are focused microbenchmarks; larger
applications and additional toolchain/backend configurations require separate
measurements.
