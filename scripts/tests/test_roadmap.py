"""Self-tests for scripts/roadmap.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "roadmap.py"
spec = importlib.util.spec_from_file_location("roadmap", SCRIPT)
assert spec is not None and spec.loader is not None
roadmap = importlib.util.module_from_spec(spec)
sys.modules["roadmap"] = roadmap
spec.loader.exec_module(roadmap)

OPEN = """# E1 — Core: open

- [ ] **F2 — Later** (M2) (P3) (after `F1`, `S1`) ([spec](../../ROADMAP.md))
  - [x] **S2** — A finished slice of an unfinished feature.
  - [ ] **S3** — A slice.
- [ ] **F3 — Sooner** (M2) (P1)
- [ ] **F4 — Someday (deferred)** (M1)
"""
DELIVERED = """# E1 — Core: delivered

- [x] **F1 — Shipped** (M1)
  - [x] **S1** — A slice.
"""
MILESTONES = """# Milestones

- [x] **M1 — First.** Text. **Requires:** `F1`.
- [ ] **M2 — Second (proposed).** Text. **Requires:** `F1`, `F2`.
"""


class RoadmapTests(unittest.TestCase):
    def setUp(self) -> None:
        tempdir = tempfile.TemporaryDirectory()
        self.addCleanup(tempdir.cleanup)
        self.spec_dir = Path(tempdir.name)
        self.index = self.spec_dir / "ROADMAP.md"
        self.index.write_text("# Roadmap\n", encoding="utf-8")
        self.write("milestones.md", MILESTONES)
        self.write("open/e01-core.md", OPEN)
        self.write("delivered/e01-core.md", DELIVERED)

    def write(self, name: str, text: str) -> None:
        path = self.spec_dir / "roadmap" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def run_script(self, *args: str) -> tuple[int, str]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = roadmap.main([*args, str(self.spec_dir)])
        return code, output.getvalue()

    def assert_refused(self, message: str) -> None:
        for args in ((), ("--check",)):
            code, output = self.run_script(*args)
            self.assertEqual(code, 1)
            self.assertIn(message, output)

    def test_prints_every_table_and_changes_no_file(self) -> None:
        code, text = self.run_script()
        self.assertEqual(code, 0)
        self.assertIn("| [F2](roadmap/open/e01-core.md) | Later | P3 | M2 | `F1`, `S1` |", text)
        self.assertIn("| M1 | First | delivered | none |", text)
        self.assertIn("| M2 | Second (proposed) | open | `F2` |", text)
        self.assertIn(
            "| E1 | Core | [3](roadmap/open/e01-core.md) | [1](roadmap/delivered/e01-core.md) |",
            text,
        )
        self.assertNotIn("Shipped", text)
        self.assertEqual(self.index.read_text(encoding="utf-8"), "# Roadmap\n")

    def test_open_features_sort_by_priority_with_unprioritized_last(self) -> None:
        text = self.run_script()[1]
        self.assertLess(text.index("[F3]"), text.index("[F2]"))
        self.assertLess(text.index("[F2]"), text.index("[F4]"))

    def test_an_epic_with_nothing_open_shows_zero(self) -> None:
        (self.spec_dir / "roadmap/open/e01-core.md").unlink()
        self.write("milestones.md", MILESTONES.replace("`F1`, `F2`", "`F1`"))
        code, text = self.run_script()
        self.assertEqual(code, 0)
        self.assertIn("| E1 | Core | 0 | [1]", text)

    def test_check_prints_no_table(self) -> None:
        code, output = self.run_script("--check")
        self.assertEqual(code, 0)
        self.assertNotIn("|", output)

    def test_prints_the_next_free_ids(self) -> None:
        self.assertIn("F5, S4", self.run_script()[1])

    def test_never_offers_an_id_the_index_lists_as_retired(self) -> None:
        self.index.write_text("Retired: `F9` and `S20` to `S22`.\n", encoding="utf-8")
        self.assertIn("F10, S23", self.run_script()[1])

    def test_refuses_a_milestone_that_requires_an_undefined_feature(self) -> None:
        self.write("milestones.md", MILESTONES.replace("`F1`, `F2`", "`F1`, `F999`"))
        self.assert_refused("roadmap/milestones.md:4: F999 is not defined")

    def test_refuses_a_feature_that_waits_for_an_undefined_item(self) -> None:
        self.write("open/e01-core.md", OPEN.replace("`F1`, `S1`", "`F1`, `S999`"))
        self.assert_refused("roadmap/open/e01-core.md:3: S999 is not defined")

    def test_refuses_an_epic_with_two_files_in_one_state(self) -> None:
        self.write("delivered/e01-more.md", "# E1 — Core: delivered\n\n- [x] **F7 — Other** (M1)\n")
        self.assert_refused(
            "roadmap/delivered/e01-more.md: E1 already has roadmap/delivered/e01-core.md"
        )

    def test_refuses_an_id_defined_in_two_files(self) -> None:
        self.write("delivered/e01-core.md", DELIVERED.replace("S1", "S3"))
        self.assert_refused("S3 is already defined at roadmap/open/e01-core.md:5")

    def test_refuses_a_complete_feature_left_in_open(self) -> None:
        self.write("open/e01-core.md", OPEN.replace("[ ] **F3", "[x] **F3"))
        self.assert_refused("F3 is complete; move it to delivered/")

    def test_refuses_an_unchecked_slice_in_delivered(self) -> None:
        self.write("delivered/e01-core.md", DELIVERED.replace("[x] **S1", "[ ] **S1"))
        self.assert_refused("S1 is unchecked in delivered/")

    def test_refuses_a_feature_line_the_index_cannot_read(self) -> None:
        self.write("open/e01-core.md", OPEN.replace("F3 — Sooner", "F3: Sooner"))
        self.assert_refused("F3 is not written as")

    def test_refuses_a_milestone_without_requires(self) -> None:
        self.write("milestones.md", MILESTONES.replace("**Requires:** `F1`.", ""))
        self.assert_refused("M1 has no '**Requires:**' list")

    def test_refuses_a_broken_link_on_an_indented_line(self) -> None:
        self.write("open/e01-core.md", OPEN + "  - [ ] **S9** — See [x](../gone.md#part).\n")
        self.assert_refused("broken link ../gone.md")

    def test_ignores_urls_and_anchors(self) -> None:
        self.write("open/e01-core.md", OPEN + "[a](https://example.com/x) [b](#here)\n")
        self.assertEqual(self.run_script()[0], 0)

    def test_refuses_an_epic_file_without_its_heading(self) -> None:
        self.write("open/e01-core.md", OPEN.replace("# E1 — Core: open", "# Core"))
        with self.assertRaisesRegex(SystemExit, "has no '# E1"):
            self.run_script()


if __name__ == "__main__":
    unittest.main()
