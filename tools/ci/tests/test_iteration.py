"""Focused selection must fail closed; timing includes failed test binaries."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import integration_tests
from test_suites import GROUPS, ROOT, load_suites, select_iteration_targets, select_targets


class IterationTests(unittest.TestCase):
    def setUp(self):
        self.suites = load_suites()

    def test_every_group_names_registered_targets(self):
        for group in GROUPS:
            select_iteration_targets(self.suites, [group])

    def test_completion_adds_both_full_gates(self):
        for group in GROUPS:
            result = select_iteration_targets(self.suites, [group])
            self.assertTrue({"ownership_soundness", "backend_parity"} <= set(result))

    def test_iteration_is_narrow_and_groups_union(self):
        result = select_iteration_targets(self.suites, ["contracts", "parser"], stage="iteration")
        self.assertEqual(set(result), set(GROUPS["contracts"]) | set(GROUPS["parser"]))
        self.assertNotIn("backend_parity", result)

    def test_paths_union_and_windows_paths_work(self):
        result = select_iteration_targets(self.suites, paths=[
            r"compiler\src\typecheck\boundaries.rs", "compiler/src/parser/expressions.rs"],
            stage="iteration")
        self.assertEqual(set(result), set(GROUPS["contracts"]) | set(GROUPS["ownership"])
                         | set(GROUPS["parser"]))

    def test_unknown_shared_and_empty_selections_run_everything(self):
        for paths in [[], ["new/source.rs"], ["compiler/src/types.rs"],
                      ["compiler/src/codegen/ir.rs"], ["tests/fixtures/new.fos"],
                      ["compiler/src/parser/new.rs", "Cargo.toml"]]:
            self.assertEqual(select_iteration_targets(self.suites, paths=paths, stage="iteration"),
                             select_targets(self.suites))

    def test_each_allowlisted_component_selects_its_concerns(self):
        for path, groups in [
            ("compiler/src/types/permissions.rs", ["contracts", "ownership"]),
            ("compiler/src/ownership/regions.rs", ["ownership", "cleanup"]),
            ("compiler/src/codegen/shared/scalar_replacement.rs", ["optimization", "cleanup"]),
            ("compiler/src/parser/expressions.rs", ["parser"]),
        ]:
            with self.subTest(path=path):
                self.assertEqual(
                    select_iteration_targets(self.suites, paths=[path], stage="iteration"),
                    select_iteration_targets(self.suites, groups, stage="iteration"))

    def test_runner_combines_explicit_and_group_selections_without_building(self):
        output = io.StringIO()
        with patch.object(sys, "argv", ["runner", "--group", "parser", "--test", "cli",
                                        "--stage", "iteration", "--list"]), \
             patch.object(subprocess, "Popen") as build, contextlib.redirect_stdout(output):
            self.assertEqual(integration_tests.main(), 0)
            build.assert_not_called()
        self.assertEqual(set(output.getvalue().splitlines()), set(GROUPS["parser"]) | {"cli"})

    def test_invalid_group_or_stage_is_rejected(self):
        with self.assertRaises(ValueError):
            select_iteration_targets(self.suites, ["typo"])
        with self.assertRaises(ValueError):
            select_iteration_targets(self.suites, stage="typo")

    def test_runner_reports_build_and_failed_execution_separately(self):
        artifact = {"reason": "compiler-artifact", "executable": "fake-test",
                    "target": {"kind": ["test"], "name": "capability_contracts"},
                    "manifest_path": str(ROOT / "Cargo.toml")}

        class Build:
            stdout = [json.dumps(artifact)]
            def __enter__(self):
                return self
            def __exit__(self, *args):
                pass
            def wait(self):
                return 0

        with tempfile.TemporaryDirectory() as directory:
            argv = ["runner", "--test", "capability_contracts", "--target-dir", directory]
            with patch.object(sys, "argv", argv), patch.object(subprocess, "Popen", return_value=Build()), \
                 patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 1)), \
                 contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(integration_tests.main(), 1)
            report = json.loads(next(Path(directory).rglob("timings.json")).read_text())
            self.assertGreaterEqual(report["build_seconds"], 0)
            self.assertGreaterEqual(report["run_seconds"], 0)
            self.assertEqual(report["targets"][0]["exit_code"], 1)
            self.assertEqual(report["targets"][0]["target"], "capability_contracts")


if __name__ == "__main__":
    unittest.main()
