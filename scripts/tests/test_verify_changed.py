"""Self-tests for scripts/verify-changed.py."""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "verify-changed.py"
sys.path.insert(0, str(SCRIPT.parent))
import affected  # noqa: E402

spec = importlib.util.spec_from_file_location("verify_changed", SCRIPT)
checker = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(checker)


class VerifyChangedTest(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.root = Path(self._temporary.name).resolve()
        dirs = {
            "servo-agent-core": self.root / "core",
            "servo-agent-plugin-context": self.root / "plugins" / "context",
            "servo-agent-plugin-mcp": self.root / "plugins" / "mcp",
        }
        self.crates = affected.Workspace(dirs, {name: set() for name in dirs})

    def tearDown(self) -> None:
        self._temporary.cleanup()

    def test_file_selects_nested_crate(self) -> None:
        global_change, selected = checker.select(
            self.root,
            [Path("plugins/context/src/lib.rs")],
            self.crates,
        )
        self.assertFalse(global_change)
        self.assertEqual(selected, {"servo-agent-plugin-context"})

    def test_each_gate_input_is_a_global_change(self) -> None:
        for path in (
            Path("Cargo.toml"),
            Path("Cargo.lock"),
            Path("Taskfile.yml"),
            Path("scripts/verify-changed.py"),
            Path(".github/workflows/ci.yml"),
            Path("ruff.toml"),
            Path("a-new-folder/of-unknown.use"),
        ):
            with self.subTest(path=path):
                global_change, selected = checker.select(self.root, [path], self.crates)
                self.assertTrue(global_change)
                self.assertEqual(selected, set())

    def test_member_manifest_is_a_gate_input_and_its_crates_business(self) -> None:
        global_change, selected = checker.select(
            self.root, [Path("plugins/context/Cargo.toml")], self.crates
        )
        self.assertTrue(global_change)
        self.assertEqual(selected, {"servo-agent-plugin-context"})

    def test_non_workspace_paths_are_ignored(self) -> None:
        global_change, selected = checker.select(
            self.root, [Path("docs/src/lib/nav.ts")], self.crates
        )
        self.assertFalse(global_change)
        self.assertEqual(selected, set())

    def test_embedded_docs_select_the_crate_that_embeds_them(self) -> None:
        for path in (
            Path("docs/content/latest/use/sessions.mdx"),
            Path("testing/docs-markdown/components.md"),
        ):
            with self.subTest(path=path):
                global_change, selected = checker.select(self.root, [path], self.crates)
                self.assertFalse(global_change)
                self.assertEqual(selected, {"servo-agent"})


class PlanTest(unittest.TestCase):
    def plan(self, *direct: str, also: tuple[str, ...] = ()) -> list[list[str]]:
        return checker.plan(False, set(direct), {*direct, *also})

    def test_changed_e2e_crate_runs_the_suite_the_way_ci_does(self) -> None:
        commands = self.plan("servo-agent-e2e")
        self.assertEqual(commands[-1], ["task", "test:e2e", "--", "--no-fail-fast"])
        # One build of both packages would compile the fixtures feature into `servo`.
        self.assertNotIn("build", [command[1] for command in commands])

    def test_binary_change_leaves_the_suite_to_ci(self) -> None:
        commands = self.plan("servo-agent", also=("servo-agent-e2e",))
        self.assertNotIn(["task", "test:e2e", "--", "--no-fail-fast"], commands)

    def test_e2e_crate_alone_has_no_unit_run(self) -> None:
        commands = self.plan("servo-agent-e2e")
        self.assertEqual(
            [command[:2] for command in commands],
            [["cargo", "fmt"], ["task", "spec:lint"], ["cargo", "clippy"], ["task", "test:e2e"]],
        )

    def test_no_affected_crate_only_checks_formatting(self) -> None:
        self.assertEqual(self.plan(), [*checker.ALWAYS])

    def test_gate_input_adds_the_audits_and_leaves_the_workspace_to_ci(self) -> None:
        gates = [["task", name] for name in ("deny", "machete", "deps:rule", "invariants")]
        self.assertEqual(checker.plan(True, set(), set()), [*checker.ALWAYS, *gates])

    def test_a_crate_that_the_invariants_read_adds_them_alone(self) -> None:
        crate = {"servo-agent-protocol"}
        commands = checker.plan(False, crate, crate, invariants=True)
        self.assertIn(["task", "invariants"], commands)
        self.assertNotIn(["task", "deny"], commands)
        for path in ("protocol/src/event.rs", "cli/src/lib.rs", "action/lib/run.py"):
            self.assertTrue(path.startswith(checker.INVARIANT_PATHS), path)

    def test_gate_input_still_verifies_the_changed_crates(self) -> None:
        crate = {"servo-agent-plugin-context"}
        commands = checker.plan(True, crate, crate)
        self.assertIn(["task", "invariants"], commands)
        self.assertEqual(
            [command[:4] for command in commands[-2:]],
            [
                ["cargo", "clippy", "-p", "servo-agent-plugin-context"],
                ["cargo", "nextest", "run", "-p"],
            ],
        )


class ChangedPathsTest(unittest.TestCase):
    """``feature`` and ``main`` each gain a file after forking."""

    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.root = Path(self._temporary.name).resolve()
        self.git("init", "-q", "-b", "main")
        self.commit("shared")
        self.git("switch", "-qc", "feature")
        self.commit("mine")
        self.git("switch", "-q", "main")
        self.commit("theirs")
        self.git("switch", "-q", "feature")

    def tearDown(self) -> None:
        self._temporary.cleanup()

    def git(self, *arguments: str) -> None:
        identity = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]
        subprocess.run(
            ["git", *identity, *arguments], cwd=self.root, check=True, capture_output=True
        )

    def commit(self, name: str, text: str = "") -> None:
        (self.root / name).write_text(text or name)
        self.git("add", "-A")
        self.git("commit", "-qm", name)

    def changed(self) -> list[str]:
        return [path.as_posix() for path in checker.changed_paths(self.root, "main")]

    def test_branch_reports_only_its_own_files(self) -> None:
        self.assertEqual(self.changed(), ["mine"])

    def test_a_moved_file_counts_where_it_was_and_where_it_is(self) -> None:
        self.git("mv", "shared", "moved")
        self.assertEqual(self.changed(), ["mine", "moved", "shared"])

    def test_uncommitted_merge_does_not_report_what_it_brought_in(self) -> None:
        self.git("merge", "--no-commit", "--no-ff", "main")
        self.assertEqual(self.changed(), ["mine"])

    def test_conflict_resolution_that_differs_from_the_base_is_reported(self) -> None:
        self.commit("theirs", "my version")
        with self.assertRaises(subprocess.CalledProcessError):
            self.git("merge", "--no-commit", "--no-ff", "main")
        (self.root / "theirs").write_text("resolved")
        self.assertEqual(self.changed(), ["mine", "theirs"])

    def test_uncommitted_merge_of_an_unlanded_branch_reports_its_files(self) -> None:
        self.git("switch", "-qc", "side", "main")
        self.commit("unlanded")
        self.git("switch", "-q", "feature")
        self.git("merge", "--no-commit", "--no-ff", "side")
        self.assertEqual(self.changed(), ["mine", "unlanded"])


if __name__ == "__main__":
    unittest.main()
