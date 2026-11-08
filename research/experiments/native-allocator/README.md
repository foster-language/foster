# Native allocator comparison

An isolated experiment, not a production allocator switch. The final Rust entry
shim selects either `std::alloc::System` or `mimalloc::MiMalloc`. Both link the
same cached runtime. Rust allocation requests, including native record zeroed
allocations, use that selection; foreign C allocation APIs are not overridden.

Pinned wrapper: mimalloc 0.1.52, libmimalloc-sys 0.1.49, bundled mimalloc 3.3.2
(`MI_MALLOC_VERSION=30302`). Default features only; no secure, debug, or C override.
See the [wrapper documentation](https://github.com/purpleprotocol/mimalloc_rust).
The local Cargo.lock pins its build dependencies without modifying Foster's lock.

From the Foster repository root, with the retained compiler and consumers:

```powershell
pwsh -NoProfile -File research/experiments/native-allocator/build.ps1
pwsh -NoProfile -File research/experiments/native-allocator/verify.ps1
node research/experiments/native-allocator/benchmark.cjs
pwsh -NoProfile -File research/experiments/native-allocator/memory.ps1
pwsh -NoProfile -File research/experiments/native-allocator/profile.ps1
node research/experiments/native-allocator/summarize.cjs
```

Build and correctness checks must finish before timing. The benchmark alternates
backend order over seven processes each, uses five measured batches per workload,
and validates all checksums. Java uses the retained classes and JDK 21. Summaries
are medians of process medians. System's saved Foster object is reused for the
mimalloc final link, despite nondeterministic symbols in independently generated
objects; original entry sources are identical. Link commands, original shims,
objects, maps, logs, and raw samples are under `target/research/taker-mimalloc`.

The memory pass runs separately: peak working set is an OS counter; private bytes
are sampled every 10 ms. Adaptive iteration counts differ with allocator speed,
so these are process footprints for this benchmark, not equal-work allocation
traffic, steady-state retention, or leak proofs. Timing binaries contain no
allocation counters. Low-level tests cover zeroing/alignment/reallocation and
freeing allocations after their allocating thread exits. Native checks cover
the eight Taker regression groups and the actor/virtual-thread fixture.

For instruction-pointer profiles, run the existing sampler separately for each
variant and its `native.map`:

```powershell
pwsh -NoProfile -File benchmarks/harnesses/native_sample.ps1 -Executable target/research/taker-mimalloc/mimalloc/benchmark.exe -MapFile target/research/taker-mimalloc/mimalloc/native.map -Output target/research/taker-mimalloc/mimalloc/profile.json
```

Profiles sample the main thread's current instruction, not inclusive stacks or
actor throughput. The experiment does not establish performance on other systems.

## Production default follow-up

The follow-up builds ordinary native executables with the retained pre-change
compiler (System) and the rebuilt compiler (mimalloc). It uses no allocator
injection shim. After freezing the new release compiler at the default script
path, and with all tests/builds complete:

```powershell
pwsh -NoProfile -File research/experiments/native-allocator/build-default.ps1
node research/experiments/native-allocator/benchmark.cjs target/research/mimalloc-default/comparison target/research/mimalloc-default/comparison/classes
node research/experiments/native-allocator/save-default.cjs
```

The runner accepts optional output-root and Java-class-directory arguments. The
original experiment's defaults and its frozen-object measurement remain intact.

For the production hotspot follow-up, build the same consumer with
`tools/profiling/native_link_map.rs` as the RUSTC forwarding wrapper, writing
`target/research/mimalloc-default/diagnostic/benchmark.exe`. Run
`tools/profiling/native_symbols.rs` (linked against a matching compiler library)
to `target/research/mimalloc-default/symbols.tsv`. Capture seven sampler outputs
at `diagnostic/profile-0.json` through `profile-6.json`, then aggregate:

```powershell
node research/experiments/native-allocator/hotspots.cjs
```

The aggregator checks all generated body IDs against the map, validates capture
exit/context status and benchmark checksums, and saves self-sample counts and
source names in `research/results/taker-mimalloc-hotspots.json`.
