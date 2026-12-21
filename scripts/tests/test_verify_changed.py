"""Self-tests for scripts/verify-changed.py."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "verify-changed.py"
spec = importlib.util.spec_from_file_location("verify_changed", SCRIPT)
checker = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(checker)


class VerifyChangedTest(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.root = Path(self._temporary.name).resolve()
        self.dirs = {
            "servo-agent-core": self.root / "core",
            "servo-agent-plugin-context": self.root / "plugins" / "context",
            "servo-agent-plugin-mcp": self.root / "plugins" / "mcp",
        }
        self.manifests = {(directory / "Cargo.toml").resolve() for directory in self.dirs.values()}

    def tearDown(self) -> None:
        self._temporary.cleanup()

    def test_file_selects_nested_crate(self) -> None:
        global_change, selected = checker.select(
            self.root,
            [Path("plugins/context/src/lib.rs")],
            self.dirs,
            self.manifests,
        )
        self.assertFalse(global_change)
        self.assertEqual(selected, {"servo-agent-plugin-context"})

    def test_each_gate_input_forces_the_full_gate(self) -> None:
        for path in (
            Path("Cargo.toml"),
            Path("Cargo.lock"),
            Path("Taskfile.yml"),
            Path("scripts/verify-changed.py"),
            Path(".github/workflows/ci.yml"),
            Path("ruff.toml"),
            Path("plugins/context/Cargo.toml"),
        ):
            with self.subTest(path=path):
                global_change, selected = checker.select(
                    self.root, [path], self.dirs, self.manifests
                )
                self.assertTrue(global_change)
                self.assertEqual(selected, set())

    def test_non_workspace_paths_are_ignored(self) -> None:
        global_change, selected = checker.select(
            self.root, [Path("docs/content/latest/index.md")], self.dirs, self.manifests
        )
        self.assertFalse(global_change)
        self.assertEqual(selected, set())

    def test_dependents_are_transitive(self) -> None:
        dependents = {
            "servo-agent-core": {"servo-agent-plugin-context", "servo-agent-plugin-mcp"},
            "servo-agent-plugin-context": {"servo-agent-plugin-mcp"},
            "servo-agent-plugin-mcp": set(),
        }
        selected = checker.with_dependents({"servo-agent-core"}, dependents)
        self.assertEqual(
            selected,
            {"servo-agent-core", "servo-agent-plugin-context", "servo-agent-plugin-mcp"},
        )


if __name__ == "__main__":
    unittest.main()
