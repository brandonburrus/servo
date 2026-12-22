"""Self-tests for scripts/check-coverage.py."""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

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
            crates = checker.read_lcov(lcov, owners)
            self.assertEqual(crates["servo-agent-core"].total, 2)
            self.assertEqual(crates["servo-agent-core"].covered, 1)
            self.assertEqual(crates["nested-crate"].total, 1)
            self.assertEqual(crates["nested-crate"].covered, 0)

    def test_table_marks_unenforced_crates(self) -> None:
        rendered = checker.table(
            [
                checker.Crate("servo-agent-core", total=10, covered=10),
                checker.Crate("servo-agent-fixture-plugin", total=10, covered=5),
            ]
        )
        self.assertIn("| `servo-agent-core` | 10 | 10 | 100.00% | 95% |", rendered)
        self.assertIn("| `servo-agent-fixture-plugin` | 10 | 5 | 50.00% | not gated |", rendered)


if __name__ == "__main__":
    unittest.main()
