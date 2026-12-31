"""Self-tests for scripts/dependency-key.py: what must and must not make a new cache."""

from __future__ import annotations

import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "dependency-key.py"
spec = importlib.util.spec_from_file_location("dependency_key", SCRIPT)
dependency_key = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(dependency_key)

FILES = {
    "Cargo.toml": """
[workspace]
members = ["one", "two"]
[workspace.dependencies]
tokio = { version = "1", default-features = false }
one = { path = "one", version = "0.1.0" }
[profile.dev]
debug = 0
""",
    "Cargo.lock": """
[[package]]
name = "one"
version = "0.1.0"
[[package]]
name = "tokio"
version = "1.2.3"
source = "registry"
checksum = "aa"
""",
    "one/Cargo.toml": """
[package]
name = "one"
version = "0.1.0"
[dependencies]
tokio = { workspace = true, features = ["rt"] }
""",
    "two/Cargo.toml": '[package]\nname = "two"\nversion = "0.1.0"\n[dependencies]\n',
    "rust-toolchain.toml": '[toolchain]\nchannel = "1.94.0"\n',
    "app/shell/Cargo.toml": '[package]\nname = "shell"\n',
    "app/shell/Cargo.lock": '[[package]]\nname = "tauri"\nversion = "2.0.0"\nsource = "registry"\n',
}


class DependencyKeyTest(unittest.TestCase):
    def key(self, edits=(), workspace=".", environment=None) -> str:
        files = dict(FILES)
        for path, old, new in edits:
            self.assertIn(old, files[path])
            files[path] = files[path].replace(old, new)
        return dependency_key.key(files, workspace, environment or {})

    def test_edits_that_compile_the_same_dependencies_keep_the_key(self) -> None:
        same = {
            "a release": [
                (
                    "Cargo.lock",
                    'name = "one"\nversion = "0.1.0"',
                    'name = "one"\nversion = "0.2.0"',
                ),
                ("Cargo.toml", 'version = "0.1.0"', 'version = "0.2.0"'),
            ],
            "a feature of a crate of the workspace": [
                ("two/Cargo.toml", "[dependencies]", '[dependencies]\none = { features = ["x"] }')
            ],
            "a second crate that asks for what the first one does": [
                (
                    "two/Cargo.toml",
                    "[dependencies]",
                    '[dependencies]\ntokio = { workspace = true, features = ["rt"] }',
                )
            ],
            "another workspace": [("app/shell/Cargo.lock", "2.0.0", "2.0.1")],
        }
        for name, edits in same.items():
            with self.subTest(name):
                self.assertEqual(self.key(), self.key(edits))

    def test_what_compiles_a_dependency_differently_changes_the_key(self) -> None:
        different = {
            "a version": [("Cargo.lock", "1.2.3", "1.2.4")],
            "a feature": [("one/Cargo.toml", '["rt"]', '["rt", "net"]')],
            "the default features": [
                ("Cargo.toml", "default-features = false", "optional = false")
            ],
            "a feature for one platform": [
                (
                    "two/Cargo.toml",
                    "[dependencies]",
                    "[target.'cfg(unix)'.dependencies]\ntokio = { features = [\"net\"] }",
                )
            ],
            "the profile": [("Cargo.toml", "debug = 0", "debug = 1")],
            "the compiler": [("rust-toolchain.toml", "1.94.0", "1.95.0")],
        }
        for name, edits in different.items():
            with self.subTest(name):
                self.assertNotEqual(self.key(), self.key(edits))

    def test_the_environment_counts_where_it_reaches_the_compiler(self) -> None:
        self.assertEqual(self.key(), self.key(environment={"HOME": "/x", "CARGO_TERM_COLOR": "a"}))
        for name in ("CARGO_PROFILE_TEST_DEBUG", "RUSTFLAGS", "ImageOS"):
            with self.subTest(name):
                self.assertNotEqual(self.key(), self.key(environment={name: "0"}))

    def test_a_workspace_inside_the_repository_has_a_key_of_its_own(self) -> None:
        shell = self.key(workspace="app/shell")
        self.assertNotEqual(shell, self.key())
        self.assertEqual(shell, self.key([("Cargo.lock", "1.2.3", "1.2.4")], "app/shell"))
        self.assertNotEqual(
            shell, self.key([("app/shell/Cargo.lock", "2.0.0", "2.1.0")], "app/shell")
        )

    def test_it_reads_a_commit_and_not_the_working_tree(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)

            def git(*arguments: str) -> None:
                identity = [
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ]
                subprocess.run(
                    ["git", *identity, *arguments], cwd=root, check=True, capture_output=True
                )

            def key(rev: str) -> str:
                return subprocess.run(
                    ["python3", SCRIPT, "--rev", rev],
                    cwd=root,
                    check=True,
                    capture_output=True,
                    text=True,
                ).stdout.strip()

            git("init", "-q")
            for path, text in FILES.items():
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_text(text)
            git("add", ".")
            git("commit", "-qm", "one")
            (root / "Cargo.lock").write_text(FILES["Cargo.lock"].replace("1.2.3", "1.2.4"))
            first = key("HEAD")
            git("commit", "-qam", "two")
            self.assertEqual(first, key("HEAD^1"))
            self.assertNotEqual(first, key("HEAD"))


if __name__ == "__main__":
    unittest.main()
