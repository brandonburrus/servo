"""Self-tests for scripts/check-coverage.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "check-coverage.py"
spec = importlib.util.spec_from_file_location("check_coverage", SCRIPT)
checker = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = checker
assert spec.loader is not None
spec.loader.exec_module(checker)


class CoverageTest(unittest.TestCase):
    def test_floor_compares_exactly(self) -> None:
        self.assertTrue(checker.Crate("other", total=10000, covered=8500).passes)
        self.assertFalse(checker.Crate("other", total=10000, covered=8499).passes)
        self.assertTrue(checker.Crate("servo-agent-core", total=10000, covered=9500).passes)
        self.assertFalse(checker.Crate("servo-agent-core", total=10000, covered=9499).passes)

    def test_unenforced_crate_is_reported_but_passes(self) -> None:
        crate = checker.Crate("servo-agent-fixture-plugin", total=10, covered=0)
        self.assertFalse(crate.gated)
        self.assertTrue(crate.passes)

    def test_empty_crate_has_zero_percent(self) -> None:
        crate = checker.Crate("servo-agent-plugin-jobs")
        self.assertEqual(crate.total, 0)
        self.assertEqual(crate.percent, 0)

    def test_read_lcov_assigns_nested_file_to_deepest_manifest(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            nested = root / "core" / "tests" / "nested"
            nested.mkdir(parents=True)
            top = root / "core" / "src" / "lib.rs"
            top.parent.mkdir(parents=True)
            nested_source = nested / "mod.rs"
            nested_source.write_text("")
            outside = root.parent / "outside.rs"
            owners = {root / "core": "servo-agent-core", nested: "nested-crate"}
            lcov = root / "lcov.info"
            lcov.write_text(
                "SF:" + str(top.resolve()) + "\n"
                "DA:1,1\n"
                "DA:2,0\n"
                "end_of_record\n"
                "SF:" + str(nested_source.resolve()) + "\n"
                "DA:1,0\n"
                "end_of_record\n"
                "SF:" + str(outside.resolve()) + "\n"
                "DA:1,1\n"
                "end_of_record\n"
            )
            crates = checker.read_lcov([lcov], owners)
            self.assertEqual(crates["servo-agent-core"].total, 2)
            self.assertEqual(crates["servo-agent-core"].covered, 1)
            self.assertEqual(crates["nested-crate"].total, 1)
            self.assertEqual(crates["nested-crate"].covered, 0)

    def test_a_line_is_covered_when_one_part_of_the_run_covers_it(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            source = f"SF:{root / 'core' / 'src' / 'lib.rs'}\n"
            first, second = root / "1.info", root / "2.info"
            first.write_text(source + "DA:1,3\nDA:2,0\nDA:3,0\nend_of_record\n")
            second.write_text(source + "DA:1,0\nDA:2,1\nDA:3,0\nend_of_record\n")
            crates = checker.read_lcov([first, second], {root / "core": "servo-agent-core"})
            self.assertEqual(crates["servo-agent-core"].total, 3)
            self.assertEqual(crates["servo-agent-core"].covered, 2)

    def test_a_missing_part_fails(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            there = Path(temporary) / "1.info"
            there.write_text("")
            arguments = ["check-coverage.py", str(there), str(Path(temporary) / "2.info")]
            errors = io.StringIO()
            with mock.patch.object(sys, "argv", arguments), contextlib.redirect_stderr(errors):
                self.assertEqual(checker.main(), 1)
            self.assertIn("2.info does not exist", errors.getvalue())

    def test_table_marks_unenforced_crates(self) -> None:
        rendered = checker.table(
            [
                checker.Crate("servo-agent-core", total=10, covered=10),
                checker.Crate("servo-agent-fixture-plugin", total=10, covered=5),
            ]
        )
        self.assertIn("| `servo-agent-core` | 10 | 10 | 100.00% | 95% |", rendered)
        self.assertIn("| `servo-agent-fixture-plugin` | 10 | 5 | 50.00% | not gated |", rendered)

    def test_only_the_named_crates_are_held_to_their_floor(self) -> None:
        crates = {
            "servo-agent-core": checker.Crate("servo-agent-core", total=100, covered=10),
            "servo-agent-tui": checker.Crate("servo-agent-tui", total=100, covered=90),
        }
        for only, code in ((None, 1), ("servo-agent-tui", 0), ("servo-agent-core", 1)):
            arguments = [str(SCRIPT), str(SCRIPT), *(["--only", only] if only else [])]
            said = io.StringIO()
            with (
                self.subTest(only=only),
                mock.patch.object(sys, "argv", arguments),
                mock.patch.object(checker, "read_lcov", return_value=crates),
                contextlib.redirect_stdout(said),
                contextlib.redirect_stderr(said),
            ):
                self.assertEqual(checker.main(), code)
                self.assertEqual("servo-agent-core" in said.getvalue(), code == 1)


if __name__ == "__main__":
    unittest.main()
