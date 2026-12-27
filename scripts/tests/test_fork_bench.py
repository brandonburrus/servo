"""Self-tests for scripts/fork-bench.py."""

from __future__ import annotations

import importlib.util
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "fork-bench.py"
sys.path.insert(0, str(SCRIPT.parent))
spec = importlib.util.spec_from_file_location("fork_bench", SCRIPT)
bench = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(bench)


class ForkBenchTest(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = os.path.realpath(scratch.name)
        self.root = os.path.join(self.scratch, "project")
        os.mkdir(self.root)

    def record(self, files: object) -> None:
        folder = os.path.join(self.scratch, "sessions", "one", "plugins", "worktree")
        os.makedirs(folder)
        path = os.path.join(folder, "turns.json")
        with open(path, "w", encoding="utf-8") as handle:
            json.dump({"turns": [{"id": "t", "files": files}]}, handle)
        os.utime(path, (1_800_000_000.25, 1_800_000_000.25))

    def test_a_generated_repository_is_clean_and_has_every_file(self) -> None:
        bench.generate(self.root, 60)
        self.assertEqual(len(bench.git(self.root, "ls-files").splitlines()), 60)
        bench.expect(self.root, [])

    def test_a_file_that_should_have_changed_and_did_not_ends_the_run(self) -> None:
        bench.generate(self.root, 30)
        changed = bench.name_of(3)
        with self.assertRaises(SystemExit):
            bench.expect(self.root, [changed])
        bench.tui.output([sys.executable, "-c", bench.EDIT, changed], self.root, bench.tui.GIT)
        bench.expect(self.root, [changed])

    def test_only_linked_worktrees_are_listed(self) -> None:
        bench.generate(self.root, 1)
        self.assertEqual(bench.worktrees(self.root), [])
        linked = os.path.join(self.scratch, "linked")
        bench.git(self.root, "worktree", "add", "--quiet", "--detach", linked)
        self.assertEqual(bench.worktrees(self.root), [linked])

    def test_a_recording_is_timed_from_the_end_of_the_turn(self) -> None:
        self.record({"kept": {"head": "a", "commit": "b"}})
        events = [
            {"type": "turn.started", "ts": "2027-01-15T07:59:00.000Z"},
            {"type": "turn.finished", "ts": "2027-01-15T08:00:00.100Z"},
        ]
        self.assertAlmostEqual(bench.snapshot_ms(self.scratch, "one", events), 150, delta=0.01)

    def test_a_turn_whose_files_are_not_known_ends_the_run(self) -> None:
        self.record({"unknown": "it took too long"})
        events = [{"type": "turn.finished", "ts": "2027-01-15T08:00:00.100Z"}]
        with self.assertRaisesRegex(SystemExit, "it took too long"):
            bench.snapshot_ms(self.scratch, "one", events)

    def test_the_fork_of_a_session_is_found_among_others(self) -> None:
        for name, origin in (("one", None), ("two", "one"), ("three", "two")):
            folder = os.path.join(self.scratch, "sessions", name)
            os.makedirs(folder)
            with open(os.path.join(folder, "meta.json"), "w", encoding="utf-8") as handle:
                json.dump({"forked_from": origin and {"session_id": origin}}, handle)
        self.assertEqual(bench.fork_of(self.scratch, "one"), "two")
        with self.assertRaises(SystemExit):
            bench.fork_of(self.scratch, "three")

    def test_the_report_names_the_target_of_what_has_one(self) -> None:
        names = ("worktree_ms", "fork_ms", "beyond_ms", "snapshot_ms", "take_ms")
        result = {"runs": 2, "files": 10} | bench.summarize({name: [1.0, 3.0] for name in names})
        self.assertEqual(result["take_ms"]["p95"], 3.0)
        lines = bench.report(result)
        self.assertNotIn("target", lines[1] + lines[2])
        self.assertIn("(target 700ms median)", lines[3])
        self.assertIn("2ms median", lines[5])


if __name__ == "__main__":
    unittest.main()
