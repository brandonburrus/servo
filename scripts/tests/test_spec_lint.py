"""Self-tests for scripts/spec-lint.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "spec-lint.py"
spec = importlib.util.spec_from_file_location("spec_lint", SCRIPT)
assert spec is not None and spec.loader is not None
spec_lint = importlib.util.module_from_spec(spec)
spec.loader.exec_module(spec_lint)


class SpecLintTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tempdir = tempfile.TemporaryDirectory()
        self.spec_dir = Path(self.tempdir.name)
        (self.spec_dir / "sub").mkdir()
        (self.spec_dir / "sub" / "target.md").write_text("# Target\n", encoding="utf-8")
        self.roadmap = self.spec_dir / "ROADMAP.md"

    def tearDown(self) -> None:
        self.tempdir.cleanup()

    def write_roadmap(self, body: str) -> None:
        self.roadmap.write_text(body, encoding="utf-8")

    def errors(self) -> list[str]:
        return spec_lint.check_roadmap(self.roadmap) + spec_lint.check_links(self.spec_dir)

    def test_clean_roadmap_and_links_pass(self) -> None:
        self.write_roadmap(
            "- [x] **M1 — Done.**\n"
            "  - [x] **F1 — Feature.** ([link](sub/target.md))\n"
            "    - [x] **S1** — Slice.\n"
            "- [ ] **F2 — Empty.**\n"
        )
        self.assertEqual(self.errors(), [])

    def test_duplicate_ids_fail(self) -> None:
        self.write_roadmap(
            "- [ ] **F1 — Feature.**\n  - [ ] **S1** — One.\n  - [ ] **S1** — Two.\n"
        )
        self.assertTrue(any("duplicate ID S1" in error for error in self.errors()))

    def test_checkbox_consistency_fails_both_directions(self) -> None:
        self.write_roadmap(
            "- [x] **F1 — Checked with open child.**\n"
            "  - [ ] **S1** — Open.\n"
            "- [ ] **F2 — Unchecked with checked child.**\n"
            "  - [x] **S2** — Done.\n"
        )
        errors = self.errors()
        self.assertTrue(
            any("F1 is checked but children are unchecked" in error for error in errors)
        )
        self.assertTrue(
            any("F2 is unchecked but all children are checked" in error for error in errors)
        )

    def test_milestone_checkbox_is_not_parent_derived(self) -> None:
        self.write_roadmap(
            "- [ ] **M1 — Milestone.**\n  - [x] **F1 — Feature.**\n    - [x] **S1** — Slice.\n"
        )
        self.assertEqual(self.errors(), [])

    def test_split_roadmap_files_are_checked(self) -> None:
        self.write_roadmap("# Roadmap\n")
        epic = self.spec_dir / "roadmap" / "open" / "e01-core.md"
        epic.parent.mkdir(parents=True)
        epic.write_text("- [x] **F1 — Feature.**\n  - [ ] **S1** — Slice.\n", encoding="utf-8")
        output = io.StringIO()
        with contextlib.redirect_stderr(output):
            code = spec_lint.main(["spec-lint.py", str(self.spec_dir)])
        self.assertEqual(code, 1)
        self.assertIn("F1 is checked but children are unchecked: S1", output.getvalue())

    def test_broken_relative_link_fails(self) -> None:
        self.write_roadmap(
            "- [ ] **F1 — Feature.** ([missing](sub/missing.md), "
            "[site](https://example.com), [anchor](#top))\n"
        )
        errors = self.errors()
        self.assertEqual(len(errors), 1)
        self.assertIn("broken link sub/missing.md", errors[0])

    def test_links_in_fenced_code_are_ignored(self) -> None:
        self.write_roadmap("- [ ] **F1 — Feature.**\n\n```md\n[missing](missing.md)\n```\n")
        self.assertEqual(self.errors(), [])

    def test_overlong_roadmap_line_fails(self) -> None:
        self.write_roadmap("- [ ] **F1 — Feature.** " + "x" * spec_lint.ROADMAP_LINE_LIMIT + "\n")
        self.assertTrue(any("limit 1000" in error for error in self.errors()))


if __name__ == "__main__":
    unittest.main()
