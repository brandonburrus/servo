#!/usr/bin/env python3
"""Pack, sum, and check the files a GitHub release holds.

Usage:
  release-assets.py version
  release-assets.py pack VERSION TARGET BINARY OUT_DIR
  release-assets.py sums VERSION DIR
  release-assets.py immutable
  release-assets.py check VERSION COMMIT

The release workflow runs `version` and `pack` in each job that makes a binary, `sums`
before the upload, and `check` on the draft before anything final happens. The release
skill runs `immutable` before it starts: only an administrator may read that setting, so
the workflow cannot. `check` downloads the files
and passes only when the release is a draft that holds exactly the expected files,
each archive matches its checksum and holds what it should, and each file has an
attestation from the release workflow, run on this version's tag and commit.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path
from typing import NoReturn

REPOSITORY = "brandonburrus/servo"
WORKFLOW = ".github/workflows/release.yml"
ROOT = Path(__file__).resolve().parents[1]
TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-musl",
    "x86_64-unknown-linux-musl",
)
SUMS = "SHA256SUMS"
DOCUMENTS = ("LICENSE.md", "README.md")
MEMBERS = ("servo", *DOCUMENTS)
MAX_ARCHIVE_BYTES = 35 * 1024 * 1024
VERSION = re.compile(r"(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}(?:-rc\.(?:0|[1-9]\d*))?")


class AssetError(Exception):
    """A release file that is missing, unexpected, or not what it should be."""


def archive_name(version: str, target: str) -> str:
    return f"servo-{version}-{target}.tar.gz"


def archive_names(version: str) -> list[str]:
    return sorted(archive_name(version, target) for target in TARGETS)


def require_version(version: str) -> None:
    if VERSION.fullmatch(version) is None:
        raise AssetError(f"{version!r} is not a release version")


def workspace_version(root: Path = ROOT) -> str:
    """The version of the workspace, which a run on a tag has to be named after."""
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    version = manifest["workspace"]["package"]["version"]
    tag = os.environ.get("GITHUB_REF_NAME")
    if os.environ.get("GITHUB_REF_TYPE") == "tag" and tag != f"v{version}":
        raise AssetError(f"the tag is {tag} and the workspace version is {version}")
    return version


def require_exactly(what: str, found: list[str], expected: list[str]) -> None:
    missing = sorted(set(expected) - set(found))
    extra = sorted(set(found) - set(expected))
    if missing or extra or len(found) != len(expected):
        raise AssetError(
            f"{what} should hold {', '.join(sorted(expected))}; "
            f"missing: {', '.join(missing) or 'none'}; unexpected: {', '.join(extra) or 'none'}"
        )


def digest(path: Path) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def check_archive(path: Path) -> None:
    size = path.stat().st_size
    if size > MAX_ARCHIVE_BYTES:
        raise AssetError(f"{path.name} is {size} bytes, over the limit of {MAX_ARCHIVE_BYTES}")
    try:
        with tarfile.open(path, "r:gz") as archive:
            members = archive.getmembers()
    except (tarfile.TarError, EOFError, OSError) as error:
        raise AssetError(f"{path.name} cannot be read: {error}") from error
    require_exactly(path.name, [member.name for member in members], list(MEMBERS))
    for member in members:
        if not member.isfile():
            raise AssetError(f"{path.name} holds {member.name}, which is not a regular file")
        if member.name == "servo" and member.mode & 0o111 != 0o111:
            raise AssetError(f"{path.name} holds a servo that is not executable")


def pack(version: str, target: str, binary: Path, out_dir: Path, root: Path = ROOT) -> Path:
    if target not in TARGETS:
        raise AssetError(f"{target!r} is not a release target")
    out_dir.mkdir(parents=True, exist_ok=True)
    path = out_dir / archive_name(version, target)

    def normalize(info: tarfile.TarInfo) -> tarfile.TarInfo:
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        info.mode = 0o755 if info.name == "servo" else 0o644
        return info

    with tarfile.open(path, "w:gz", format=tarfile.USTAR_FORMAT) as archive:
        archive.add(binary, "servo", filter=normalize)
        for document in DOCUMENTS:
            archive.add(root / document, document, filter=normalize)
    check_archive(path)
    return path


def write_sums(version: str, directory: Path) -> None:
    names = archive_names(version)
    require_exactly(str(directory), [entry.name for entry in directory.iterdir()], names)
    # Two spaces between the digest and the name, as `sha256sum` prints it.
    lines = [f"{digest(directory / name)}  {name}\n" for name in names]
    (directory / SUMS).write_text("".join(lines), encoding="utf-8")


def read_sums(path: Path) -> dict[str, str]:
    sums: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  (\S+)", line)
        if match is None or match[2] in sums:
            raise AssetError(f"{SUMS} has a bad line: {line!r}")
        sums[match[2]] = match[1]
    return sums


def check_files(version: str, directory: Path) -> None:
    names = archive_names(version)
    require_exactly(str(directory), [entry.name for entry in directory.iterdir()], [*names, SUMS])
    sums = read_sums(directory / SUMS)
    require_exactly(SUMS, list(sums), names)
    for name in names:
        if digest(directory / name) != sums[name]:
            raise AssetError(f"{name} does not match its line in {SUMS}")
        check_archive(directory / name)


def gh(*arguments: str) -> str:
    try:
        result = subprocess.run(["gh", *arguments], capture_output=True, text=True, check=False)
    except OSError as error:
        raise AssetError(f"could not run gh: {error}") from error
    if result.returncode != 0:
        raise AssetError(f"gh {' '.join(arguments[:2])} failed: {result.stderr.strip()}")
    return result.stdout


def check_immutable() -> None:
    settings = json.loads(gh("api", f"repos/{REPOSITORY}/immutable-releases"))
    if settings.get("enabled") is not True:
        raise AssetError(
            "immutable releases are off; turn them on in the repository settings before releasing"
        )


def check_release(version: str, commit: str) -> None:
    if re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", commit) is None:
        raise AssetError(f"{commit!r} is not a full commit ID")
    tag = f"v{version}"
    release = json.loads(
        gh("release", "view", tag, "--repo", REPOSITORY, "--json", "isDraft,isPrerelease,assets")
    )
    if release["isDraft"] is not True:
        raise AssetError(f"{tag} is already published")
    if release["isPrerelease"] is not ("-rc." in version):
        raise AssetError(f"{tag} has the wrong prerelease mark")
    names = [*archive_names(version), SUMS]
    require_exactly(f"the draft of {tag}", [asset["name"] for asset in release["assets"]], names)
    with tempfile.TemporaryDirectory() as scratch:
        directory = Path(scratch)
        gh("release", "download", tag, "--repo", REPOSITORY, "--dir", scratch)
        check_files(version, directory)
        for name in names:
            gh(
                "attestation",
                "verify",
                str(directory / name),
                "--repo",
                REPOSITORY,
                "--signer-workflow",
                f"{REPOSITORY}/{WORKFLOW}",
                "--source-ref",
                f"refs/tags/{tag}",
                "--source-digest",
                commit,
                "--deny-self-hosted-runners",
            )


def usage() -> NoReturn:
    print(__doc__.split("\n\n")[1], file=sys.stderr)
    raise SystemExit(2)


def main(arguments: list[str]) -> int:
    try:
        match arguments:
            case ["version"]:
                print(f"VERSION={workspace_version()}")
            case ["immutable"]:
                check_immutable()
                print("immutable releases are on")
            case ["pack", version, target, binary, out_dir]:
                require_version(version)
                path = pack(version, target, Path(binary), Path(out_dir))
                print(f"{path} {path.stat().st_size}")
            case ["sums", version, directory]:
                require_version(version)
                write_sums(version, Path(directory))
                print((Path(directory) / SUMS).read_text(encoding="utf-8"), end="")
            case ["check", version, commit]:
                require_version(version)
                check_release(version, commit)
                print(f"the draft of v{version} holds its files, checked and attested")
            case _:
                usage()
    except AssetError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
