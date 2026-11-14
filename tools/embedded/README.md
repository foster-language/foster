# Embedded tool artifacts

Each subdirectory is a Cargo package producing one `BYTECODE` constant. The packages
share `build.rs` and `lib.rs`; each build script watches only its Foster source and
the library. They depend on compiler core without native generation or Cranelift.
A source change regenerates only its tool. Compiler core changes rebuild all tools.

The [driver sources](../driver/README.md) contain the implementation. The C bridge
source lives in [cbind](../cbind/README.md). The separate [native formatter](../native-formatter/README.md)
package builds the host formatter object from the same formatting policy.

The root driver has no compiler build dependency and consumes these artifacts as
ordinary dependencies. Cross builds keep the bytecode formatter fallback.

The dev, test, and release profiles optimize build dependencies at level 2. These
dependencies execute the host compiler during regeneration; this setting does not
change the optimization mode of the generated Foster bytecode or the requested
Rust executable. Cargo still tracks compiler and source dependencies normally.

VM register allocation accumulates interference between simultaneously live
registers. Consecutive live sets reuse the edges already added for their common
members, adding pairs only for newly live registers. This preserves the complete
interference graph and pinned storage rules while avoiding repeated quadratic
work on long sequences with large live sets.

In a local Windows test-profile measurement, C-bridge regeneration fell from
575 seconds to 83 seconds, with register allocation falling from 512 seconds to
13 seconds. The before/after `tool.fbc` files were byte-identical. These measure
artifact generation, excluding Rust compilation; elapsed times depend on the host
and concurrent work. Exhaustive small-set graph comparisons test equivalence
without relying on timing thresholds.

To measure regeneration, set `FOSTER_COMPILER_PROFILE=1` and build the affected
package with `cargo build -p foster-tool-c-bridge -vv`. On a rebuild, compiler JSON
reports include frontend checking, SSA sealing, storage refinement, and VM
optimization. A build-script summary also separates checking, VM generation, and
encoding/writing. Cargo may reuse a fresh artifact; setting the profiling variable
alone intentionally does not invalidate it. For a repeated measurement, run the
existing build-script executable with Cargo's `CARGO_MANIFEST_DIR`, `CARGO_PKG_NAME`,
and a separate `OUT_DIR` set, preserving the normal artifact directory.
