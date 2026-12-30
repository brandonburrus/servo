"""What the repository of the GitHub Action gets from this one."""

import importlib.util
import json
import re
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "action_repository", ROOT / "scripts/action-repository.py"
)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class ActionRepositoryTest(unittest.TestCase):
    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)

    def test_the_folder_is_the_action_of_this_version(self) -> None:
        (self.folder / ".github").mkdir()
        (self.folder / ".github/update.yml").write_text("own")
        (self.folder / "lib").mkdir()
        (self.folder / "lib/old.py").write_text("old")
        version = MODULE.write(self.folder)
        current = json.loads((ROOT / "docs/versions.json").read_text())["current"]
        self.assertEqual(version, current)
        self.assertEqual((self.folder / "VERSION").read_text().strip(), current)
        self.assertEqual((self.folder / ".github/update.yml").read_text(), "own")
        self.assertEqual(
            sorted(path.name for path in self.folder.iterdir()),
            [".github", "LICENSE.md", "README.md", "VERSION", "action.yml", "lib", "publish"],
        )
        self.assertFalse((self.folder / "lib/old.py").exists())
        self.assertTrue((self.folder / "lib/install.sh").is_file())
        self.assertTrue((self.folder / "lib/isolate.sh").is_file())

    def test_another_folder_is_left_alone(self) -> None:
        (self.folder / "Cargo.toml").write_text("mine")
        with self.assertRaisesRegex(SystemExit, "Cargo.toml"):
            MODULE.write(self.folder)
        self.assertEqual((self.folder / "Cargo.toml").read_text(), "mine")

    def test_every_file_that_the_action_starts_is_there(self) -> None:
        MODULE.write(self.folder)
        for name, up in (("action.yml", ""), ("publish/action.yml", "../")):
            text = (self.folder / name).read_text()
            started = re.findall(rf"\$GITHUB_ACTION_PATH/{re.escape(up)}([\w./-]+)", text)
            self.assertTrue(started)
            for path in started:
                self.assertTrue((self.folder / path).is_file(), path)

    def test_every_action_it_uses_is_pinned_to_a_commit(self) -> None:
        for name in ("action.yml", "publish/action.yml", "repository/update.yml"):
            for used in re.findall(r"uses: (\S+)", (ROOT / "action" / name).read_text()):
                self.assertRegex(used, r"@[0-9a-f]{40}\Z", name)


if __name__ == "__main__":
    unittest.main()
