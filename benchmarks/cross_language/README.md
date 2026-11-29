# Cross-language native workloads

Four equivalent computations, each with 20,000,000 iterations and a runtime seed
of `41 + number_of_user_arguments`:

- `scalar`: Park–Miller recurrence `(state * 48271) % 2147483647`, summing states.
- `borrow_branch`: the same recurrence determines the branch in a borrowed
  record read; sum `seed + 1` for even states and `seed` for odd states.
- `owned_update`: perform the scalar recurrence through an owned record
  argument/result, preserving a text field, and sum updated values.
- `vector_update`: initialize 64 elements to 0–63. Read `state % 64`, replace it
  with `(old + state) % 2147483647`, advance the recurrence, and sum old values.

Foster uses its normal owned records and `List<Int>`, Rust uses structs and
`Vec<i64>`, Swift uses structs and `Array<Int64>`, and Koka uses records and
`vector<int64>`. Koka's loops use tail recursion; its vector uses the standard local-variable
indexing assignment API. `vector-while.kk` retains the equivalent higher-order
while formulation as a separately measured control. Borrowed Koka record reads
use `^` parameters. No compiler is denied inlining, scalar replacement, bounds
check elimination or storage reuse. Allocation counts and representations are
not artificially forced to match.

All tested values are nonnegative and fit signed 64-bit arithmetic: the maximum
product is below 104 trillion, and checksums are below 43 quadrillion. Rust's
build enables overflow checks; Swift and Foster retain their normal arithmetic
checks. Koka's `int64` wraps and its `%` is Euclidean with a zero-divisor rule;
these differences are outside the tested domain. Foster retains normal
cancellation polling; this harness does not add matching cancellation support
to the other languages. This compares normal native implementations, not
identical runtime guarantees.

Run `benchmarks/harnesses/cross_language.py` inside one Linux environment with
`--source`, `--work`, `--foster`, `--rust`, `--swift`, and `--koka` paths. Toolchains,
sources, output and caches should be on its native filesystem. Build Foster from
a native source checkout too: the compiler retains source-tree paths for library
metadata lookup. The harness uses native-only PATH lookup so WSL does not probe
Windows directories for missing tool aliases. Compiler flags:

- Foster: release-built compiler library driver, optimized native compilation.
- Rust: `--edition=2024 -C opt-level=3 -C overflow-checks=yes`.
- Swift: `-O -whole-module-optimization`.
- Koka: `-O2 --no-debug --cc=gcc` (including its C backend and linking).

`--prepare-only` builds and checks every workload for 0, 1 and 3 user arguments
against an independent Python implementation. `--measure-only` resumes after
preparation. Five timed builds per compiler/workload use fresh entry module
filenames containing a new run ID so Koka cannot reuse the benchmark's compiled module. Installed
standard libraries, SDK imports and Foster's runtime cache are warmed; toolchain
installation, rebuilding the compilers and first-time runtime compilation are
excluded. Compile timing includes native code generation and linking.

All timed builds finish before runtime measurements. Two warmups precede 12
runtime samples per compiler/workload. Language order rotates to balance run
position. Every execution checksum is checked. Runtime includes process startup,
output and cleanup. The JSON retains individual timings, source/compiler hashes,
versions, commands and expected outputs. No application-wide ranking follows
from these four focused workloads.

API references: [Koka manual](https://koka-lang.github.io/koka/doc/manual.html),
[Swift Linux toolchains](https://www.swift.org/install/linux/tarball/).
