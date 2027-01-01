"""Self-tests for scripts/npm-packages.py."""

from __future__ import annotations

import importlib.util
import json
import re
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "npm-packages.py"
spec = importlib.util.spec_from_file_location("npm_packages", SCRIPT)
packages = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(packages)

MANIFEST = json.loads((packages.PACKAGE / "package.json").read_text())


class ManifestTests(unittest.TestCase):
    def test_the_sdk_names_the_program_for_each_platform(self) -> None:
        version = MANIFEST["version"]
        made = packages.sdk_manifest(MANIFEST, version)
        self.assertNotIn("scripts", made)
        self.assertNotIn("dependencies", made, "it needs nothing else at run time")
        wanted = f"npm:servo-agent-sdk@{version}-linux-x64"
        self.assertEqual(made["optionalDependencies"]["servo-agent-sdk-linux-x64"], wanted)
        with self.assertRaises(packages.NpmError):
            packages.sdk_manifest(MANIFEST, "0.0.1")

    def test_the_program_is_only_for_its_platform(self) -> None:
        made = packages.program_manifest(MANIFEST, "1.2.3", "darwin", "arm64")
        self.assertEqual(made["version"], "1.2.3-darwin-arm64")
        self.assertEqual((made["os"], made["cpu"]), (["darwin"], ["arm64"]))

    def test_there_is_a_program_for_each_archive_of_a_release(self) -> None:
        text = (packages.ROOT / "scripts/release-assets.py").read_text()
        targets = re.search(r"TARGETS = \((.*?)\)", text, re.S)
        assert targets is not None
        self.assertEqual(set(re.findall(r'"(.*?)"', targets[1])), set(packages.PLATFORMS))

    def test_what_is_installed_never_goes_back(self) -> None:
        for version, latest, tag in (
            ("0.36.0", "0.35.0", "latest"),
            ("0.36.0", None, "latest"),
            ("0.10.0", "0.9.9", "latest"),
            ("0.35.1", "0.36.0", "stable-0.35"),
            ("0.36.0-rc.1", "0.35.0", "next"),
        ):
            with self.subTest(version=version):
                self.assertEqual(packages.tag_of(version, latest), tag)


class PublishTests(unittest.TestCase):
    def publish(self, there: set[str]) -> list[str]:
        sent: list[str] = []
        with tempfile.TemporaryDirectory() as temporary:
            for name in ("", "-darwin-arm64", "-darwin-x64", "-linux-arm64", "-linux-x64"):
                (Path(temporary) / f"servo-agent-sdk-1.2.3{name}.tgz").touch()
            with (
                mock.patch.object(
                    packages, "view", lambda what: "1.2.3" if what in there else None
                ),
                mock.patch.object(packages, "npm", lambda *args: sent.append(" ".join(args[3:]))),
            ):
                packages.publish("1.2.3", Path(temporary))
        return sent

    def test_the_sdk_goes_last(self) -> None:
        sent = self.publish(set())
        self.assertEqual(len(sent), 5)
        self.assertEqual(sent[-1], "public --tag latest")
        self.assertIn("public --tag linux-x64", sent[:-1])

    def test_what_is_there_is_skipped(self) -> None:
        self.assertEqual(len(self.publish({"servo-agent-sdk@1.2.3-linux-x64"})), 4)

    def test_nothing_goes_out_when_one_is_missing(self) -> None:
        with (
            tempfile.TemporaryDirectory() as temporary,
            mock.patch.object(packages, "view", lambda _: None),
            self.assertRaisesRegex(packages.NpmError, "not packed"),
        ):
            packages.publish("1.2.3", Path(temporary))


if __name__ == "__main__":
    unittest.main()
