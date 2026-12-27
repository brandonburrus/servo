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


REQUIREMENTS = """## Loop
- Acceptance criteria:
  - One tool is offered.
  - The reply streams,
    even when it is long.
- Inputs: text.
  - Not a criterion.
- Edge cases: no reply; a long one.
"""
ACCEPTANCE = """## Loop

- "One tool"
  - `core/tests.rs::one_tool`
- "The reply streams"
  - Waiting on `F2`: long replies.
- "Edge cases"
  - `evals/test_run.py::test_no_reply`
"""
RUST_TESTS = """/// One tool.
#[tokio::test]
async fn one_tool() {
}

#[test]
#[ignore = "slow"]
fn ignored() {
}

fn helper() {
}
"""


class AcceptanceTests(unittest.TestCase):
    def setUp(self) -> None:
        tempdir = tempfile.TemporaryDirectory()
        self.addCleanup(tempdir.cleanup)
        self.root = Path(tempdir.name)
        self.write("spec/product/requirements.md", REQUIREMENTS)
        self.write("spec/product/acceptance-tests.md", ACCEPTANCE)
        self.write("spec/roadmap/open/e01.md", "- [ ] **F2 — Open.**\n")
        self.write("core/tests.rs", RUST_TESTS)
        self.write("evals/test_run.py", "def test_no_reply() -> None:\n    pass\n")

    def write(self, path: str, text: str) -> None:
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")

    def errors_with(self, old: str, new: str) -> str:
        self.assertIn(old, ACCEPTANCE)
        self.write("spec/product/acceptance-tests.md", ACCEPTANCE.replace(old, new))
        return "\n".join(self.errors())

    def errors(self) -> list[str]:
        return spec_lint.check_acceptance(self.root / "spec", self.root)

    def test_a_complete_list_passes(self) -> None:
        self.assertEqual(self.errors(), [])

    def test_a_criterion_without_an_entry_fails(self) -> None:
        errors = self.errors_with('- "One tool"\n  - `core/tests.rs::one_tool`\n', "")
        self.assertIn('0 entries in Loop for "One tool is offered."', errors)

    def test_edge_cases_without_an_entry_fail(self) -> None:
        errors = self.errors_with('- "Edge cases"\n  - `evals/test_run.py::test_no_reply`\n', "")
        self.assertIn('0 entries in Loop for "Edge cases', errors)

    def test_an_entry_that_matches_no_criterion_fails(self) -> None:
        self.assertIn('"Two tools" opens 0 criteria', self.errors_with('"One tool"', '"Two tools"'))

    def test_an_entry_without_a_test_fails(self) -> None:
        errors = self.errors_with("  - `core/tests.rs::one_tool`\n", "")
        self.assertIn('"One tool" names no test', errors)

    def test_a_test_that_is_gone_ignored_or_no_test_fails(self) -> None:
        for name in ("gone", "ignored", "helper"):
            with self.subTest(name):
                self.assertIn(f"no test {name}", self.errors_with("::one_tool", f"::{name}"))

    def test_a_file_that_is_gone_fails(self) -> None:
        self.assertIn("no file core/gone.rs", self.errors_with("core/tests.rs", "core/gone.rs"))

    def test_a_line_that_is_neither_a_test_nor_a_reason_fails(self) -> None:
        self.assertIn("expected a test", self.errors_with("`core/tests.rs::one_tool`", "Soon."))

    def test_waiting_on_a_delivered_feature_fails(self) -> None:
        self.write("spec/roadmap/delivered/e01.md", "- [x] **F2 — Done.**\n")
        self.assertIn("F2 is delivered", "\n".join(self.errors()))


if __name__ == "__main__":
    unittest.main()
