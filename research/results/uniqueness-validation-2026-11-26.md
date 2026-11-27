# Uniqueness validation follow-up — 2026-11-26

This investigation follows the two validation limitations in
[the uniqueness report](uniqueness-2026-11-26.md). Existing native compiler
changes and benchmark samples were preserved.
[Recorded counts and timings](uniqueness-validation-2026-11-26.json) accompany
this follow-up.

## Storage hints

The baseline failure in
`native_lowering_uses_shared_places_independently_of_allocation_hints`
came from counting allocation hints when deciding whether a shared place had
only one definition. Erasing or colliding hints changed `MoveOut` selection.
Native legalization now counts authoritative shared place identities instead.
The regression tests both erased hints and all hints colliding at `u16::MAX`,
in both optimization modes.

## Embedded C bridge

The build was spending time analyzing large SSA graphs, rather than waiting
on an external C compiler. Conservative previous-binding liveness propagated
unavailable temporary homes through basic blocks. Sealing now computes
may-initialized homes and omits block parameters only when no reachable incoming
path can contain a value. Surviving loop values and references remain; unreachable
blocks and layouts exceeding the 24 MiB analysis budget keep conservative parameters.

Empty sentinels preserve edges into joins that also receive initialized values.
Cleanup must not drop a shared empty sentinel: an intermediate implementation
did so, and broader core tests caught unavailable reads on subsequent edges.
The corrected implementation includes a specific regression for this case.

For the actual C bridge, `Contract.validate` fell from 428,151 to 97,892 SSA
values and `Contract.c_extended` from 433,982 to 39,202. These are structural
counts, not a compiler-speedup claim. Timing runs overlapped Rust rebuilds and
validation, so they are unsuitable for an isolated before/after comparison.
`FOSTER_COMPILER_PROFILE=1` now also identifies embedded check, bytecode and
encoding stages, making future stalls easier to locate.
The corrected diagnostic run completed checking, bytecode generation and
encoding in 227.895 seconds and wrote 3,761,672 bytes. This records completion
under concurrent validation load, not an isolated performance comparison.
The Cargo embedded-tool build also completed: check 94.437 s, bytecode 51.951 s,
encoding/write 11.361 s, total 157.748 s, as recorded by its build-script stderr.

Seven targeted tests cover first writes, surviving and dropped loop homes,
joins, differential CFG analysis, conservative budget fallback, empty cleanup,
and linear SSA growth for independent branches. The CFG oracle independently
propagates sets instruction by instruction across 96 generated graphs.

## Validation

- Core: 328 passed, one ignored, with the filesystem-junction test run separately
  outside the sandbox (passed). Its initial sandbox run failed with Windows
  `Access is denied` while creating the test junction.
- Foster package: all 59 tests in `tests/foster` passed with and without
  optimization through the rebuilt checkout CLI. The uniqueness fixture also
  passed CLI checking and formatting checks.
- `agent_documentation`: both tests passed, including execution of all 31 guide
  examples in both optimization modes and CLI checks of repository examples.
- Bytecode: all 56 library tests passed.
- Native: 216 passed, five manual profiling/census tests ignored. This includes
  the strengthened storage-hint regression, uniqueness proofs, counter-pair
  barriers, ownership checks, destructor order, failure cleanup and cancellation.
- C bridge: all 32 tests passed across `c_borrowed_buffers` (2), `c_callbacks`
  (2), `c_header_tool` (7), `c_integration` (7), and `c_pointer_contracts` (14).

Native runs used `FOSTER_NATIVE_CACHE_DIR=target/uniqueness-runtime-cache`.
The C header, integration and pointer targets run with `--test-threads=1` so
their missing native `cbind` tool is built once and subsequently reused, rather
than starting seven equivalent compiler processes on a cold cache.
Rust formatting and `git diff --check` passed.
