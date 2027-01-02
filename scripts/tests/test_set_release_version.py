"""Self-tests for scripts/set-release-version.py."""

from __future__ import annotations

import importlib.util
import tempfile
import tomllib
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "set-release-version.py"
spec = importlib.util.spec_from_file_location("set_release_version", SCRIPT)
release = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(release)

MANIFEST = """[workspace]
members = ["core", "cli"]

[workspace.package]
version = "0.1.0"
edition = "2024"

[workspace.dependencies]
servo-agent-core = { path = "core", version = "0.1.0" }
servo-agent = { path = "cli", version = "0.1.0" }
serde = "1.0"
"""

LOCK = """version = 4

[[package]]
name = "serde"
version = "1.0.200"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "servo-agent-core"
version = "0.1.0"
dependencies = [
 "serde",
]

[[package]]
name = "servo-agent"
version = "0.1.0"
dependencies = [
 "servo-agent-core 0.1.0",
]
"""


class ReleaseVersionTest(unittest.TestCase):
    def test_tag_accepts_release_and_rc_only(self) -> None:
        self.assertIsNotNone(release.TAG.fullmatch("v1.2.3"))
        self.assertIsNotNone(release.TAG.fullmatch("v1.2.3-rc.1"))
        for bad in ("1.2.3", "v1.2", "v01.2.3", "v1.2.3-beta.1"):
            with self.subTest(tag=bad):
                self.assertIsNone(release.TAG.fullmatch(bad))

    def test_rewrite_manifest_updates_workspace_and_servo_versions(self) -> None:
        updated = release.rewrite_manifest(MANIFEST, "1.2.3")
        self.assertIn('version = "1.2.3"', updated)
        self.assertIn('servo-agent-core = { path = "core", version = "1.2.3" }', updated)
        self.assertIn('servo-agent = { path = "cli", version = "1.2.3" }', updated)
        self.assertIn('serde = "1.0"', updated)
        self.assertNotIn('version = "0.1.0"', updated)

    def test_the_python_packages_have_the_version_of_the_workspace(self) -> None:
        root = SCRIPT.parents[1]
        workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["package"]
        old = f' = "{workspace["version"]}"\n'
        for path in release.PYTHON_PACKAGES:
            with self.subTest(path=path):
                text = (root / path).read_text()
                self.assertEqual(text.count(old), 1)
                updated = release.rewrite_python(text, "1.2.3-rc.1", path.name)
                self.assertEqual(updated, text.replace(old, ' = "1.2.3-rc.1"\n'))

    def test_the_typescript_sdk_has_the_version_of_the_workspace(self) -> None:
        root = SCRIPT.parents[1]
        workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["package"]
        old = f'"{workspace["version"]}"'
        for path, count in release.NPM_PACKAGE.items():
            with self.subTest(path=path):
                text = (root / path).read_text()
                updated = release.rewrite_npm(text, "1.2.3-rc.1", count, path.name)
                self.assertEqual(updated, text.replace(old, '"1.2.3-rc.1"'))
                self.assertEqual(text.count(old), count)

    def test_rewrite_lock_updates_only_workspace_members(self) -> None:
        updated = release.rewrite_lock(LOCK, {"servo-agent-core", "servo-agent"}, "1.2.3")
        self.assertIn('name = "serde"\nversion = "1.0.200"', updated)
        self.assertIn('name = "servo-agent-core"\nversion = "1.2.3"', updated)
        self.assertIn('name = "servo-agent"\nversion = "1.2.3"', updated)
        self.assertIn('"servo-agent-core 0.1.0"', updated)

    def test_rewrite_lock_fails_when_member_is_missing(self) -> None:
        with self.assertRaises(SystemExit):
            release.rewrite_lock(LOCK, {"servo-agent-core", "servo-agent-missing"}, "1.2.3")

    def test_workspace_members_reads_manifests(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "Cargo.toml").write_text(MANIFEST)
            for directory, name in (("core", "servo-agent-core"), ("cli", "servo-agent")):
                (root / directory).mkdir()
                (root / directory / "Cargo.toml").write_text(
                    f'[package]\nname = "{name}"\nversion = "0.1.0"\n'
                )
            self.assertEqual(release.workspace_members(root), {"servo-agent-core", "servo-agent"})


if __name__ == "__main__":
    unittest.main()
