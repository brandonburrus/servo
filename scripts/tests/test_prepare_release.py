"""Self-tests for scripts/prepare-release.py."""

from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "prepare-release.py"
spec = importlib.util.spec_from_file_location("prepare_release", SCRIPT)
assert spec is not None and spec.loader is not None
prepare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare)

LISTED = """\
const OTHER: &[u8] = &[
];
const RECORDED_LOGS: &[(&str, &[u8])] = &[
    (
        "1.2.2",
        include_bytes!("../../tests/fixtures/logs/1.2.2.jsonl"),
    ),
];
fn after() {}
"""


class RecordedLogTests(unittest.TestCase):
    def test_a_log_is_added_at_the_end_once(self) -> None:
        added = prepare.list_recorded_log(LISTED, "1.2.3")
        entry = '    (\n        "1.2.3",\n'
        self.assertEqual(added.count(entry), 1)
        self.assertLess(added.index('"1.2.2"'), added.index(entry))
        self.assertTrue(added.endswith("    ),\n];\nfn after() {}\n"))
        self.assertEqual(prepare.list_recorded_log(added, "1.2.3"), added)

    def test_the_store_tests_still_have_the_list(self) -> None:
        text = (prepare.ROOT / prepare.STORE_TESTS).read_text(encoding="utf-8")
        self.assertIn('"999.0.0"', prepare.list_recorded_log(text, "999.0.0"))

    def test_a_missing_list_is_an_error(self) -> None:
        with mock.patch("sys.stderr"), self.assertRaises(SystemExit):
            prepare.list_recorded_log("fn nothing() {}\n", "1.2.3")


class RunTests(unittest.TestCase):
    """The order of the steps, with the commands themselves left out."""

    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        (self.root / "docs/content/versions/1.2.2").mkdir(parents=True)
        (self.root / prepare.LOGS).mkdir(parents=True)
        (self.root / prepare.STORE_TESTS).parent.mkdir(parents=True)
        (self.root / prepare.STORE_TESTS).write_text(LISTED, encoding="utf-8")
        self.write([{"version": "1.2.2", "archived": False}])

    def write(self, releases: list[dict[str, object]]) -> None:
        manifest = {"current": releases[-1]["version"], "releases": releases}
        (self.root / "docs/versions.json").write_text(json.dumps(manifest))

    def main(self, version: str) -> list[str]:
        commands: list[str] = []

        def run(*command: str) -> None:
            commands.append(" ".join(command))
            if "docs/scripts/release.mjs" in command:
                before = {"version": "1.2.2", "archived": True}
                self.write([before, {"version": version, "archived": False}])

        with mock.patch.object(prepare, "ROOT", self.root), mock.patch.object(prepare, "run", run):
            self.assertEqual(prepare.main([version, "--date", "2027-01-02"]), 0)
        return commands

    def test_a_release_archives_the_docs_and_records_a_log(self) -> None:
        commands = self.main("1.3.0")
        order = ["notes", "git fetch", "archive.mjs 1.2.2", "release.mjs", "v1.3.0 false"]
        order += ["cargo build", "record-golden-log", "nextest", "UPDATE_SAID=1", "written_down"]
        order += ["git add", "git status"]
        self.assertEqual(len(commands), len(order))
        for command, part in zip(commands, order, strict=True):
            self.assertIn(part, command)
        for file in ("1-3-0.md", "1.3.0.jsonl", "said/1.3.0.txt", "docs/content/versions/1.2.2"):
            self.assertIn(file, commands[-2])

    def test_a_candidate_archives_nothing(self) -> None:
        commands = "\n".join(self.main("1.3.0-rc.1"))
        self.assertNotIn("archive.mjs", commands)
        self.assertIn("release.mjs 1.3.0-rc.1", commands)
        self.assertIn("v1.3.0-rc.1 true", commands)

    def test_the_archive_belongs_to_the_stable_release_before_a_candidate(self) -> None:
        names = ("1.2.2", "1.3.0-rc.1", "1.3.0")
        versions = {"releases": [{"version": name} for name in names]}
        self.assertEqual(prepare.previous(versions, "1.3.0"), "1.2.2")

    def test_run_again_it_skips_the_archive_and_the_log(self) -> None:
        self.main("1.3.0")
        (self.root / prepare.LOGS / "1.3.0.jsonl").touch()
        commands = "\n".join(self.main("1.3.0"))
        self.assertNotIn("archive.mjs", commands)
        self.assertNotIn("record-golden-log", commands)
        self.assertIn("v1.3.0 false", commands)
        self.assertIn("docs/content/versions/1.2.2", commands)

    def test_what_older_logs_say_is_not_written_again(self) -> None:
        said = self.root / prepare.SAID
        said.mkdir(parents=True)
        (said / "1.2.2.txt").write_text("user: hi\n")

        def run(*command: str) -> None:
            if "UPDATE_SAID=1" in command:
                (said / "1.2.2.txt").write_text("user: bye\n")
                (said / "1.3.0.txt").write_text("user: hi\n")

        with mock.patch.object(prepare, "ROOT", self.root), mock.patch.object(prepare, "run", run):
            prepare.write_said()
        self.assertEqual((said / "1.2.2.txt").read_text(), "user: hi\n")
        self.assertEqual((said / "1.3.0.txt").read_text(), "user: hi\n")

    def test_a_bad_version_is_refused(self) -> None:
        for version in ("v1.2.3", "1.2", "1.2.3/../x"):
            with (
                self.subTest(version=version),
                mock.patch("sys.stderr"),
                self.assertRaises(SystemExit),
            ):
                prepare.main([version])


if __name__ == "__main__":
    unittest.main()
