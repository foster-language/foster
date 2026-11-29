# Uniqueness through control flow and owned calls

Measured November 27, 2026 on Windows x64, AMD Ryzen 5 4500 6-Core Processor.
[Raw samples and compiler/source fingerprints](uniqueness-flow-2026-11-27.json)
accompany this report.

## Proofs implemented

The native uniqueness pass now transports physical record-uniqueness facts
through owned block arguments and intersects them at reachable control-flow
joins. Fresh records and successful checked copy-on-write operations establish
facts. Proven moves preserve them. Retained copies, publication, captures,
borrows, managed-field accesses, and other unreviewed uses invalidate them.
Address-taken and mutable-parameter homes remain excluded.

This is a forward must-analysis with an explicit unknown entry edge. A fresh
record can remain unique around a loop, but a check on a back edge cannot prove
an unknown first iteration unique. Block arguments rename owners rather than
creating new owners; duplicate arguments do not supply uniqueness. Plans are
recorded only after convergence. Functions beyond 128 blocks or 2048 instructions
fall back to local proofs, without allocating unused CFG dataflow sets. An
incomplete fixed point authorizes nothing.

Bounded direct-call summaries describe either an independently unique result or
a result that remains unique when a particular owned argument is unique. The
latter requires the caller's actual ownership-transfer plan. Ordinary ownership
annotations alone never establish physical uniqueness. Summary inference starts
unknown, including recursion, and adds independently proven results over at most
eight rounds. Conditional summaries inspect the first four parameter positions.
Unknown and indirect callees provide no result proof.

This version preserves proofs across owned forwarding calls and proven-fresh
returns. It does not add unique-argument callee variants or grant exclusivity to
borrowed mutators. Existing entry/loop polls, failure cleanup, destructors, public
ABIs, allocation placement, and reference-count plans remain authoritative.

## Baseline and measurement

Started from a clean checkout at `dac5dd5cd2b41aefe2af1f69ab4fe014cf4c3022`,
including the previous uniqueness, collection-shape, storage-hint, and sealing
work. The preserved current-compiler driver has SHA-256
`e19fc18d74f4936966ae2b9a569ff0653bfd405da0fd337cac440b4bedeeacbe`.
The final driver has SHA-256
`ab3c9b84ca0a9d3b51d5b609932b7ec2fbd23a88d4aefb8d63538ff35a772cdd`.
Frozen drivers and inputs remain under `target/research/uniqueness-flow/`.

Both drivers link the same unchanged `tools/profiling/uniqueness_compiler.rs`
against release compiler libraries. The harness is
`benchmarks/harnesses/uniqueness_flow.cjs`; optional trailing case names select
individual workloads. Every result is checked. Each workload performs two
million iterations, with three alternating warmed build pairs and nine execution
pairs per batch, after two execution warmups. Three batches provide nine build
and 27 runtime samples per variant. All executable builds precede runtime timing;
no tests or other builds overlap timing. Measurements include process startup,
output, and cleanup. Build timings include Foster compilation/linking with a
warmed native runtime cache, not rebuilding the compiler's Rust implementation.

```text
node benchmarks/harnesses/uniqueness_flow.cjs target/research/uniqueness-flow/before.exe target/research/uniqueness-flow/after.exe target/research/uniqueness-flow/final-paired/run-N
```

## Results

| Workload | Baseline runtime | Final runtime | Runtime reduction | Build-time change |
| --- | ---: | ---: | ---: | ---: |
| Loop-carried record | 20.857 ms | 18.232 ms | 12.58% | +1.10% |
| Branch joins | 209.689 ms | 188.799 ms | 9.96% | -0.23% |
| Forwarding with allocation per iteration | 193.201 ms | 197.378 ms | **-2.16%** | -0.68% |
| Forwarding a long-lived record | 21.452 ms | 22.331 ms | **-4.10%** | +0.18% |
| Borrowed-alias control | 213.754 ms | 208.280 ms | 2.56% | +0.15% |
| Scalar control | 17.292 ms | 17.408 ms | -0.67% | +0.38% |

Loop improvements were 12.46%, 11.82%, and 12.91% by batch; branch improvements
were 10.07%, 12.17%, and 8.86%. Both forwarding cases regressed in every batch:
1.78-2.42% with allocation and 3.38-3.93% for the long-lived record. The pooled
long-lived result also reflects a slower third batch. These are measured
tradeoffs, not claimed speedups or an established explanation about register
allocation/code placement. Eliminating a check does not guarantee faster generated
machine code. Callee specialization or a reliable machine-level profitability
rule remains future work; this implementation does not claim a universal win.

The borrowed-alias control's batch reductions were 3.32%, 1.47%, and -0.88%, so
its pooled reduction should not be treated as a repeatable alias-specific gain.
The scalar control regressed 0.54-0.82% by batch. Build-time changes range from
-0.68% to +1.10% in these workloads; larger application compile-time impact has
not been established. Executable sizes are unchanged or shrink by 512-1024 bytes.

The final compiler includes an allocation-only correction that avoids allocating
CFG dataflow sets for functions already beyond the size limit. All results above
were rerun against that exact final release driver, after validation stopped.
Initial exploratory measurements remain under the preserved target directory;
they are not pooled into the final report.

## Validation

Fifteen targeted tests pass, including the existing uniqueness runtime tests.
New tests cover the bounded-size fallback, a fresh record carried around a loop,
an unknown owned parameter whose first iteration still needs a check, branch
joins, a borrowed alias on one incoming branch, conditional owned-result summaries,
and missing ownership-transfer evidence. The existing injected retained-alias
test continues to require detachment.

Native/VM comparisons cover aliases, callbacks, and whole-binding replacement;
allocation instrumentation checks cleanup. An embedding test checks optimized
and unoptimized execution, nested probe scopes, and cancellation while a private
owned record passes through polling and forwarding calls.

The full native suite passes: **229 passed, zero failed, five existing manual
profiling/census tests ignored**. After the allocation-only fallback correction,
the final focused uniqueness run passes **15 tests**. Both agent-documentation
tests pass. The rebuilt checkout CLI checks, runs (result `42`), and format-checks
`tests/fixtures/programs/native_uniqueness_flow.fos`; all benchmark programs also
pass format checks. Changed Rust implementation files pass `rustfmt --check`,
the harness passes `node --check`, and `git diff --check` passes. Native tests use
a workspace-local runtime cache to avoid the sandbox's AppData restriction.
