"""Self-tests for scripts/release-assets.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import shutil
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "release-assets.py"
spec = importlib.util.spec_from_file_location("release_assets", SCRIPT)
assert spec is not None and spec.loader is not None
assets = importlib.util.module_from_spec(spec)
spec.loader.exec_module(assets)

VERSION = "1.2.3"
COMMIT = "a" * 40


class FilesTestCase(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)
        self.binary = self.scratch / "built"
        self.binary.write_bytes(b"a program")
        self.dist = self.scratch / "dist"

    def pack_all(self, version: str = VERSION) -> None:
        for target in assets.TARGETS:
            assets.pack(version, target, self.binary, self.dist)

    def release(self) -> None:
        self.pack_all()
        assets.write_sums(VERSION, self.dist)

    def first_archive(self) -> Path:
        return self.dist / assets.archive_names(VERSION)[0]


class VersionTests(FilesTestCase):
    def version(self, ref_type: str, ref: str) -> str:
        (self.scratch / "Cargo.toml").write_text('[workspace.package]\nversion = "1.2.3"\n')
        run = {"GITHUB_REF_TYPE": ref_type, "GITHUB_REF_NAME": ref}
        with mock.patch.dict(os.environ, run):
            return assets.workspace_version(self.scratch)

    def test_a_branch_builds_the_version_of_the_workspace(self) -> None:
        self.assertEqual(self.version("branch", "release/v9.9.9"), VERSION)

    def test_a_tag_is_named_after_the_version(self) -> None:
        self.assertEqual(self.version("tag", "v1.2.3"), VERSION)
        with self.assertRaisesRegex(assets.AssetError, "the tag is v1.2.4"):
            self.version("tag", "v1.2.4")


class PackTests(FilesTestCase):
    def test_an_archive_holds_the_program_and_its_documents(self) -> None:
        path = assets.pack(VERSION, "x86_64-apple-darwin", self.binary, self.dist)
        self.assertEqual(path.name, "servo-1.2.3-x86_64-apple-darwin.tar.gz")
        with tarfile.open(path) as archive:
            modes = {member.name: member.mode for member in archive.getmembers()}
            program = archive.extractfile("servo")
            assert program is not None
            self.assertEqual(program.read(), b"a program")
        self.assertEqual(modes, {"servo": 0o755, "LICENSE.md": 0o644, "README.md": 0o644})

    def test_an_unknown_target_is_refused(self) -> None:
        with self.assertRaisesRegex(assets.AssetError, "not a release target"):
            assets.pack(VERSION, "x86_64-pc-windows-msvc", self.binary, self.dist)

    def test_an_archive_over_the_limit_is_refused(self) -> None:
        with (
            mock.patch.object(assets, "MAX_ARCHIVE_BYTES", 10),
            self.assertRaisesRegex(assets.AssetError, "over the limit"),
        ):
            assets.pack(VERSION, assets.TARGETS[0], self.binary, self.dist)


class CheckFilesTests(FilesTestCase):
    def test_a_whole_release_passes(self) -> None:
        self.release()
        assets.check_files(VERSION, self.dist)
        lines = (self.dist / "SHA256SUMS").read_text(encoding="utf-8").splitlines()
        self.assertEqual([line.split("  ")[1] for line in lines], assets.archive_names(VERSION))

    def test_sums_need_every_archive(self) -> None:
        self.pack_all()
        self.first_archive().unlink()
        with self.assertRaisesRegex(assets.AssetError, "missing: servo-1.2.3-aarch64-apple"):
            assets.write_sums(VERSION, self.dist)

    def test_archives_of_another_version_are_refused(self) -> None:
        self.pack_all("1.2.4")
        with self.assertRaisesRegex(assets.AssetError, "unexpected: servo-1.2.4"):
            assets.write_sums(VERSION, self.dist)

    def test_a_changed_archive_is_refused(self) -> None:
        self.release()
        self.binary.write_bytes(b"another program")
        assets.pack(VERSION, "aarch64-apple-darwin", self.binary, self.dist)
        with self.assertRaisesRegex(assets.AssetError, "does not match its line"):
            assets.check_files(VERSION, self.dist)

    def test_an_extra_file_is_refused(self) -> None:
        self.release()
        (self.dist / "notes.txt").touch()
        with self.assertRaisesRegex(assets.AssetError, "unexpected: notes.txt"):
            assets.check_files(VERSION, self.dist)

    def test_bad_checksum_lines_are_refused(self) -> None:
        self.release()
        sums = self.dist / "SHA256SUMS"
        good = sums.read_text(encoding="utf-8")
        repeated = good + good.splitlines(keepends=True)[0]
        for text in ("nothing\n", good.replace("  ", " "), repeated):
            with self.subTest(text=text):
                sums.write_text(text, encoding="utf-8")
                with self.assertRaisesRegex(assets.AssetError, "bad line"):
                    assets.check_files(VERSION, self.dist)

    def write_archive(self, members: list[tarfile.TarInfo]) -> None:
        with tarfile.open(self.first_archive(), "w:gz") as archive:
            for member in members:
                archive.addfile(member)

    def test_an_archive_with_the_wrong_members_is_refused(self) -> None:
        self.dist.mkdir()

        def member(name: str, mode: int = 0o755, kind: bytes = tarfile.REGTYPE) -> tarfile.TarInfo:
            info = tarfile.TarInfo(name)
            info.mode, info.type, info.linkname = mode, kind, "elsewhere"
            return info

        documents = [member("LICENSE.md"), member("README.md")]
        cases = {
            "missing: servo": documents,
            "unexpected: ../servo": [member("servo"), member("../servo"), *documents],
            "should hold": [member("servo"), member("servo"), *documents],
            "not a regular file": [member("servo", kind=tarfile.SYMTYPE), *documents],
            "not executable": [member("servo", mode=0o644), *documents],
        }
        for message, members in cases.items():
            with self.subTest(message=message):
                self.write_archive(members)
                with self.assertRaisesRegex(assets.AssetError, message):
                    assets.check_archive(self.first_archive())

    def test_a_file_that_is_no_archive_is_refused(self) -> None:
        self.dist.mkdir()
        self.first_archive().write_bytes(b"not an archive")
        with self.assertRaisesRegex(assets.AssetError, "cannot be read"):
            assets.check_archive(self.first_archive())


class CheckReleaseTests(FilesTestCase):
    def setUp(self) -> None:
        super().setUp()
        self.release()
        self.view = {
            "isDraft": True,
            "isPrerelease": False,
            "assets": [{"name": entry.name} for entry in self.dist.iterdir()],
        }
        self.calls: list[tuple[str, ...]] = []

    def gh(self, *arguments: str) -> str:
        self.calls.append(arguments)
        if arguments[:2] == ("release", "view"):
            return json.dumps(self.view)
        if arguments[:2] == ("release", "download"):
            target = arguments[arguments.index("--dir") + 1]
            shutil.copytree(self.dist, target, dirs_exist_ok=True)
        return ""

    def check(self, version: str = VERSION, commit: str = COMMIT) -> None:
        with mock.patch.object(assets, "gh", self.gh):
            assets.check_release(version, commit)

    def test_every_file_is_checked_against_the_tag_and_commit(self) -> None:
        self.check()
        verified = [call for call in self.calls if call[0] == "attestation"]
        self.assertEqual(
            sorted(Path(call[2]).name for call in verified),
            sorted([*assets.archive_names(VERSION), "SHA256SUMS"]),
        )
        for call in verified:
            self.assertEqual(call[call.index("--source-digest") + 1], COMMIT)
            self.assertEqual(call[call.index("--source-ref") + 1], "refs/tags/v1.2.3")

    def test_a_published_release_is_refused(self) -> None:
        self.view["isDraft"] = False
        with self.assertRaisesRegex(assets.AssetError, "already published"):
            self.check()

    def test_a_wrong_prerelease_mark_is_refused(self) -> None:
        self.view["isPrerelease"] = True
        with self.assertRaisesRegex(assets.AssetError, "prerelease mark"):
            self.check()

    def test_a_draft_that_lacks_a_file_is_refused_before_a_download(self) -> None:
        self.view["assets"] = self.view["assets"][1:]
        with self.assertRaisesRegex(assets.AssetError, "missing: "):
            self.check()
        self.assertEqual(len(self.calls), 1)

    def test_a_short_commit_is_refused(self) -> None:
        with self.assertRaisesRegex(assets.AssetError, "full commit ID"):
            self.check(commit="abc1234")


class CommandTests(unittest.TestCase):
    def run_main(self, *arguments: str) -> tuple[int, str]:
        errors = io.StringIO()
        with contextlib.redirect_stderr(errors), contextlib.redirect_stdout(io.StringIO()):
            try:
                status = assets.main(list(arguments))
            except SystemExit as exit_:
                status = int(exit_.code or 0)
        return status, errors.getvalue()

    def test_immutable_releases_must_be_on(self) -> None:
        for answer, status in (('{"enabled": true}', 0), ('{"enabled": false}', 1), ("{}", 1)):
            with self.subTest(answer=answer), mock.patch.object(assets, "gh", return_value=answer):
                self.assertEqual(self.run_main("immutable")[0], status)

    def test_a_bad_version_is_refused(self) -> None:
        for version in ("v1.2.3", "1.2", "1.2.3-beta.1", "01.2.3", "1.2.3/../x"):
            with self.subTest(version=version):
                status, errors = self.run_main("check", version, COMMIT)
                self.assertEqual(status, 1)
                self.assertIn("not a release version", errors)

    def test_a_failing_gh_is_reported(self) -> None:
        failed = mock.Mock(returncode=1, stderr="no such release\n")
        with mock.patch.object(assets.subprocess, "run", return_value=failed):
            status, errors = self.run_main("check", VERSION, COMMIT)
        self.assertEqual(status, 1)
        self.assertIn("gh release view failed: no such release", errors)

    def test_bad_usage_prints_the_commands(self) -> None:
        status, errors = self.run_main("publish")
        self.assertEqual(status, 2)
        self.assertIn("release-assets.py check VERSION COMMIT", errors)


if __name__ == "__main__":
    unittest.main()
