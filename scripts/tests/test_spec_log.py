"""Self-tests for scripts/spec-log.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "spec-log.py"
spec = importlib.util.spec_from_file_location("spec_log", SCRIPT)
assert spec is not None and spec.loader is not None
spec_log = importlib.util.module_from_spec(spec)
sys.modules["spec_log"] = spec_log
spec.loader.exec_module(spec_log)

OLD = """# Log

## 2026-12-29

- Old [one](DESIGN.md).

## 2026-12-28

- Older,
  on two lines.
"""
MATTER = "---\ntype: Log Entry\n---\n\n"


class SpecLogTests(unittest.TestCase):
    def setUp(self) -> None:
        tempdir = tempfile.TemporaryDirectory()
        self.addCleanup(tempdir.cleanup)
        self.root = Path(tempdir.name)
        self.spec_dir = self.root / "spec"
        self.write("log.md", OLD)
        self.write("log/index.md", "# Log entries\n")

    def write(self, name: str, text: str) -> None:
        path = self.spec_dir / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def read(self, name: str) -> str:
        return (self.spec_dir / name).read_text(encoding="utf-8")

    def run_script(self, *args: str) -> tuple[int, str]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = spec_log.main([str(self.spec_dir), *args])
        return code, output.getvalue()

    def git(self, *args: str, ok: bool = True) -> None:
        identity = ("-c", "user.name=t", "-c", "user.email=t@example.com")
        command = ["git", *identity, "-c", "commit.gpgsign=false", *args]
        done = subprocess.run(command, cwd=self.root, capture_output=True, text=True)
        self.assertEqual(done.returncode == 0, ok, done.stdout + done.stderr)

    def commit(self) -> None:
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "change")

    def branch_with(self, text: str) -> None:
        """A branch that changed the old file, made from a `main` that has it."""
        self.git("init", "-q", "-b", "main")
        self.commit()
        self.git("checkout", "-q", "-b", "work")
        self.write("log.md", text)
        self.commit()

    def move(self, name: str = "my-change") -> tuple[int, str]:
        return self.run_script("--move", name, "--base", "main")

    def test_prints_every_entry_by_day_with_links_that_work_from_the_spec(self) -> None:
        links = "[a](../tech/a.md#b) [c](#d) [e](https://example.com) [f](index.md)"
        self.write("log/2026-12-30-new.md", f"{MATTER}- New {links}.\n")
        self.write("log/2026-12-29-same-day.md", f"{MATTER}- Same day.\n")
        self.write("log/2026-12-28-late.md", f"{MATTER}- Late.\n")
        code, output = self.run_script()
        self.assertEqual(code, 0)
        shown = "[a](tech/a.md#b) [c](#d) [e](https://example.com) [f](log/index.md)"
        self.assertEqual(
            output,
            f"# Log\n\n## 2026-12-30\n\n- New {shown}.\n\n"
            "## 2026-12-29\n\n- Same day.\n- Old [one](DESIGN.md).\n\n"
            "## 2026-12-28\n\n- Late.\n- Older,\n  on two lines.\n",
        )

    def test_check_refuses_what_is_not_an_entry(self) -> None:
        for name, text, message in (
            ("new.md", f"{MATTER}- New.\n", "is named"),
            ("2026-13-01-new.md", f"{MATTER}- New.\n", "is named"),
            ("2026-12-30-new.md", "- New.\n", "front matter"),
            ("2026-12-30-new.md", f"{MATTER}New.\n", "is a list"),
            ("2026-12-30-new.md", MATTER, "is a list"),
        ):
            with self.subTest(name=name, text=text):
                self.write(f"log/{name}", text)
                code, output = self.run_script("--check")
                self.assertEqual(code, 1)
                self.assertIn(message, output)
                (self.spec_dir / "log" / name).unlink()
        self.assertEqual(self.run_script("--check"), (0, ""))

    def test_check_refuses_a_new_day_in_the_old_file(self) -> None:
        self.write("log.md", OLD.replace("# Log\n", "# Log\n\n## 2026-12-30\n\n- New.\n", 1))
        code, output = self.run_script("--check")
        self.assertEqual(code, 1)
        self.assertIn("log.md:3: this file is closed", output)

    def test_moves_what_the_branch_added(self) -> None:
        added = "- Mine [a](tech/a.md),\n  and more.\n"
        self.branch_with(OLD.replace("- Old", f"{added}- Old"))
        self.assertEqual(self.move()[0], 0)
        self.assertEqual(self.read("log.md"), OLD)
        self.assertEqual(
            self.read("log/2026-12-29-my-change.md"),
            f"{MATTER}- Mine [a](../tech/a.md),\n  and more.\n",
        )

    def test_settles_a_conflicting_merge(self) -> None:
        self.branch_with(OLD.replace("- Old", "- Mine.\n- Old"))
        self.git("checkout", "-q", "main")
        theirs = OLD.replace("- Old", "- Theirs.\n- Old").replace("# Log\n", "# Log\n\nClosed.\n")
        self.write("log.md", theirs)
        self.commit()
        self.git("checkout", "-q", "work")
        self.git("merge", "main", ok=False)
        self.assertEqual(self.move()[0], 0)
        self.assertEqual(self.read("log.md"), theirs)
        self.assertEqual(self.read("log/2026-12-29-my-change.md"), f"{MATTER}- Mine.\n")
        self.git("commit", "-q", "-m", "merge")

    def test_refuses_to_lose_a_change_to_an_older_entry(self) -> None:
        text = OLD.replace("- Old ", "- Mine.\n- Reworded ")
        self.branch_with(text)
        code, output = self.move()
        self.assertEqual(code, 1)
        self.assertIn("2026-12-29: - Old [one](DESIGN.md).", output)
        self.assertEqual(self.read("log.md"), text)

    def test_refuses_a_bad_name_a_taken_one_and_nothing_to_move(self) -> None:
        self.branch_with(OLD.replace("- Old", "- Mine.\n- Old"))
        self.assertIn("is not a name", self.move("My change")[1])
        self.write("log/2026-12-29-my-change.md", f"{MATTER}- Taken.\n")
        self.assertIn("exists already", self.move()[1])
        self.assertEqual(self.move("other")[0], 0)
        self.assertIn("adds nothing", self.move("other")[1])


if __name__ == "__main__":
    unittest.main()
