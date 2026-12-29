"""Self-tests for scripts/spec-adrs.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "spec-adrs.py"
spec = importlib.util.spec_from_file_location("spec_adrs", SCRIPT)
assert spec is not None and spec.loader is not None
spec_adrs = importlib.util.module_from_spec(spec)
sys.modules["spec_adrs"] = spec_adrs
spec.loader.exec_module(spec_adrs)


def record(number: str, title: str, *header: str, status: str = "Accepted") -> str:
    lines = [f"# ADR-{number}: {title}", "", f"**Status**: {status}", "**Date**: 2026-12-29"]
    return "\n".join([*lines, *header, "", "## Context", "", "Amends [ADR-0009](x.md)."])


class SpecAdrsTests(unittest.TestCase):
    def setUp(self) -> None:
        tempdir = tempfile.TemporaryDirectory()
        self.addCleanup(tempdir.cleanup)
        self.spec_dir = Path(tempdir.name)
        (self.spec_dir / "adr").mkdir()
        self.write("index.md", "# Records\n")
        self.write("0001-one-tool.md", record("0001", "One `bash` tool"))
        self.write("0002-two.md", record("0002", "Two", "**Amends**: [ADR-0001](0001-one-tool.md)"))

    def write(self, name: str, text: str) -> None:
        (self.spec_dir / "adr" / name).write_text(text, encoding="utf-8")

    def run_script(self, *args: str) -> tuple[int, str]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = spec_adrs.main([*args, str(self.spec_dir)])
        return code, output.getvalue()

    def test_lists_each_record_and_both_sides_of_an_amendment(self) -> None:
        code, output = self.run_script()
        self.assertEqual(code, 0)
        self.assertIn(
            "| 0001 | [One `bash` tool](adr/0001-one-tool.md) "
            "| Accepted, amended by 0002 | 2026-12-29 |",
            output,
        )
        self.assertIn("| Accepted, amends 0001 | 2026-12-29 |", output)
        self.assertIn("next free number in this checkout: 0003", output)

    def test_a_replaced_record_says_by_which(self) -> None:
        status = "Superseded by [ADR-0002](0002-two.md)"
        self.write("0001-one-tool.md", record("0001", "One", status=status))
        self.write("0002-two.md", record("0002", "Two"))
        output = self.run_script()[1]
        self.assertIn("| Superseded by 0002 |", output)
        self.assertIn("| Accepted, supersedes 0001 |", output)

    def test_check_prints_no_list(self) -> None:
        code, output = self.run_script("--check")
        self.assertEqual(code, 0)
        self.assertNotIn("|", output)

    def assert_refused(self, message: str) -> None:
        for args in ((), ("--check",)):
            code, output = self.run_script(*args)
            self.assertEqual(code, 1)
            self.assertIn(message, output)

    def test_refuses_two_records_with_one_number(self) -> None:
        self.write("0002-another.md", record("0002", "Another"))
        self.assert_refused("adr/0002-two.md: ADR-0002 is already adr/0002-another.md")

    def test_refuses_a_header_that_does_not_fit(self) -> None:
        self.write("0003-three.md", record("0004", "Three"))
        self.assert_refused("the heading is not '# ADR-0003: Title'")
        self.write("0003-three.md", "# ADR-0003: Three\n")
        self.assert_refused("no **Status** line")
        self.assert_refused("no **Date** line")

    def test_refuses_a_file_without_a_number(self) -> None:
        self.write("three.md", record("0003", "Three"))
        self.assert_refused("adr/three.md: a record is named")


if __name__ == "__main__":
    unittest.main()
