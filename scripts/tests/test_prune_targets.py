"""Self-tests for scripts/prune-targets.py."""

from __future__ import annotations

import contextlib
import fcntl
import importlib.util
import io
import json
import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "prune-targets.py"
spec = importlib.util.spec_from_file_location("prune_targets", SCRIPT)
pruner = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(pruner)

DAY = 24 * 60 * 60


class PruneTargetsTest(unittest.TestCase):
    """A main checkout with two linked worktrees, each holding a day-old build."""

    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        base = Path(self._temporary.name).resolve()
        self.main = base / "main"
        self.idle = base / "idle"
        self.other = base / "other"
        self.main.mkdir()
        self.git("init", "-q", "-b", "main")
        identity = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]
        self.git(*identity, "commit", "-q", "--allow-empty", "-m", "root")
        for worktree in (self.idle, self.other):
            self.git("worktree", "add", "-q", "--detach", str(worktree))
        for checkout in (self.main, self.idle, self.other):
            self.build(checkout)

    def tearDown(self) -> None:
        self._temporary.cleanup()

    def git(self, *arguments: str) -> None:
        subprocess.run(["git", *arguments], cwd=self.main, check=True, capture_output=True)

    def build(self, checkout: Path, age: float = 2 * DAY) -> None:
        deps = checkout / "target" / "debug" / "deps"
        deps.mkdir(parents=True)
        (deps.parent / ".cargo-lock").touch()
        self.age(checkout / "target", age)

    def age(self, target: Path, seconds: float) -> None:
        then = time.time() - seconds
        for path in (target, *target.rglob("*")):
            os.utime(path, (then, then))

    def stale(self, *keep: Path) -> list[Path]:
        return pruner.stale_targets(self.main, list(keep), DAY, time.time())

    def test_idle_worktree_builds_are_stale(self) -> None:
        self.assertEqual(sorted(self.stale()), [self.idle / "target", self.other / "target"])

    def test_the_main_checkout_is_never_pruned(self) -> None:
        self.assertNotIn(self.main / "target", self.stale())

    def test_a_kept_path_protects_the_worktree_holding_it(self) -> None:
        self.assertEqual(self.stale(self.idle / "core"), [self.other / "target"])

    def test_a_recent_build_is_kept(self) -> None:
        (self.idle / "target" / "debug" / "deps" / "fresh").touch()
        self.assertEqual(self.stale(), [self.other / "target"])

    def test_a_build_in_progress_is_kept(self) -> None:
        with (self.idle / "target" / "debug" / ".cargo-lock").open() as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertEqual(self.stale(), [self.other / "target"])

    def test_a_directory_cargo_did_not_write_is_kept(self) -> None:
        (self.idle / "target" / "debug" / ".cargo-lock").unlink()
        self.assertEqual(self.stale(), [self.other / "target"])

    def test_a_symlinked_target_is_kept(self) -> None:
        shared = self.main.parent / "shared"
        (self.idle / "target").rename(shared)
        (self.idle / "target").symlink_to(shared)
        self.assertEqual(self.stale(), [self.other / "target"])

    def prune(self, *arguments: str, stdin: str = "") -> None:
        with mock.patch("sys.stdin", io.StringIO(stdin)), contextlib.redirect_stdout(io.StringIO()):
            pruner.main(["--root", str(self.main), *arguments])

    def test_prune_deletes_only_stale_builds(self) -> None:
        self.prune("--keep", str(self.other))
        self.assertFalse((self.idle / "target").exists())
        self.assertTrue((self.other / "target").exists())
        self.assertTrue((self.main / "target").exists())

    def test_dry_run_deletes_nothing(self) -> None:
        self.prune("--dry-run")
        self.assertTrue((self.idle / "target").exists())

    def test_a_hook_spares_the_session_it_was_started_for(self) -> None:
        self.prune("--hook", stdin=json.dumps({"cwd": str(self.idle)}))
        self.assertTrue((self.idle / "target").exists())
        self.assertFalse((self.other / "target").exists())

    def test_a_hook_with_unreadable_input_still_prunes(self) -> None:
        self.prune("--hook", stdin="not json")
        self.assertFalse((self.idle / "target").exists())


if __name__ == "__main__":
    unittest.main()
