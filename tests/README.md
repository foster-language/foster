# Correctness suites

Rust integration targets are grouped by component. Their Cargo names are
registered explicitly in the root `Cargo.toml`, so `cargo test --test native`
and other individual target commands keep the same names.

| Directory / suite | Responsibility |
| --- | --- |
| [language](language/README.md) | Syntax, types, effects, ownership, diagnostics, semantic witnesses |
| [runtime](runtime/README.md) | VM/native parity, memory, actors, host services, buffers, and collections |
| [library](library/README.md) | Library algorithms/contracts, bundled library, Foster suites, optional packages |
| [tooling](tooling/README.md) | CLI, projects, compiled libraries, debugger, documentation, workspace boundaries |
| [cbridge](cbridge/README.md) | C imports, bindings, callbacks, borrowed buffers, pointer contracts |
| `foster/` | Portable language tests written in Foster |
| `fixtures/` | Shared input programs, projects, and foreign source used by integration tests |

From the repository root, using Python 3.11+:

```text
python tools/integration_tests.py --suite language --jobs 2
python tools/integration_tests.py --suite runtime cbridge --jobs 2
python tools/integration_tests.py --test cli --test workspace
python tools/integration_tests.py --suite tooling --list
python tools/integration_tests.py --jobs 2
```

For compiler iteration, select overlapping concerns or provide every changed
repository path (repeat `--changed-file` for multiple files):

```text
python tools/integration_tests.py --group contracts --stage iteration --list
python tools/integration_tests.py --group contracts --group ownership --stage iteration
python tools/integration_tests.py --changed-file compiler/src/typecheck/boundaries.rs --stage iteration
python tools/integration_tests.py --group optimization
```

Groups are `contracts`, `ownership`, `optimization`, `parser`, and `cleanup`.
The default stage is `completion`: group/path selections add the complete
`ownership_soundness` and `backend_parity` targets. Only explicit `--stage iteration`
permits narrower selections. Unknown or shared paths select every integration
target, even during iteration. Group, path, suite, and individual selections combine.
Path selection uses an explicit allowlist; it does not infer transitive dependencies
or discover the worktree diff. Include both paths of a rename. Existing explicit
`--suite`/`--test` commands retain their behavior.

These commands select integration tests only. Run relevant component unit tests
alongside them. CI retains broad compiler coverage and its release ownership/parity
gates; local completion selections do not replace that release matrix.

The runner builds selected targets once, then runs binaries with bounded
concurrency. `--threads N` controls threads per binary and `--target-dir PATH`
reuses a build directory. Logs go under that directory's `integration-logs/`.
Suite and individual selections are combined. A failed target does not cancel
the other selected targets.

Each completed run writes `timings.json` beside its logs, including build wall
time, execution wall time, concurrency settings, and each target's duration and
exit code. Failed test binaries are included. Build failures print elapsed build
time and stop before execution. Compare build and execution costs separately;
per-target durations overlap when binaries run concurrently.

Add a Rust integration file under its component directory and a matching
`[[test]]` name/path in `Cargo.toml`. CI rejects unregistered, duplicate, or
missing targets. Keep compile-time fixture paths relative to the test file;
runtime paths use the repository root (`CARGO_MANIFEST_DIR`).

Portable behavior belongs in Foster declarations under `foster/` or beside its
library implementation. Reader examples live under `examples/`. Timing harnesses
and application workloads live under [benchmarks](../benchmarks/README.md), and
investigation reports under [research](../research/README.md).

See [testing semantics](../documentation/testing.md) and
[CI selection](../tools/ci/README.md) for coverage rules.
