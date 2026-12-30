#!/usr/bin/env python3
"""Check every published crate as someone who installs it gets it.

Usage: check-packages.py PACKAGES_DIR PART/PARTS CRATE@VERSION...

A crate can compile in the workspace and not from its package: a file is left out, or it
uses a feature that only another crate turns on. `cargo package` finds that too, but it
builds one crate after another, and the SDK again for nearly each. This unpacks the
archives that `cargo package --no-verify` wrote, and runs `cargo check` on one crate at a
time, so each has only the features it asks for. PART/PARTS, such as `1/3`, takes a share
of the crates, for machines that work side by side.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class CheckError(Exception):
    """A package that is missing or does not compile."""


def share(crates: list[str], part: str) -> list[str]:
    """Every crate is in one part. Taken in turns, since neighbors are alike in size."""
    match = re.fullmatch(r"([1-9]\d*)/([1-9]\d*)", part)
    if match is None or int(match[1]) > int(match[2]):
        raise CheckError(f"{part!r} is not a part, such as 1/3")
    return crates[int(match[1]) - 1 :: int(match[2])]


def unpack(packages: Path, crates: list[str], workspace: Path) -> None:
    """Lay the packages out as one workspace, where they find each other and not crates.io."""
    shutil.rmtree(workspace, ignore_errors=True)
    workspace.mkdir(parents=True)
    members, patches = [], []
    for crate in crates:
        name, version = crate.split("@")
        folder = f"{name}-{version}"
        archive = packages / f"{folder}.crate"
        if not archive.is_file():
            raise CheckError(f"{archive} is missing")
        with tarfile.open(archive, "r:gz") as packed:
            packed.extractall(workspace, filter="data")
        members.append(f'"{folder}"')
        patches.append(f'{name} = {{ path = "{folder}" }}\n')
    (workspace / "Cargo.toml").write_text(
        f'[workspace]\nresolver = "3"\nmembers = [{", ".join(members)}]\n\n'
        f"[patch.crates-io]\n{''.join(patches)}",
        encoding="utf-8",
    )
    for name in ("Cargo.lock", "rust-toolchain.toml"):
        shutil.copyfile(ROOT / name, workspace / name)


def main(arguments: list[str]) -> None:
    if len(arguments) < 3:
        raise SystemExit((__doc__ or "").strip())
    packages, part, *crates = arguments
    chosen = share(crates, part)
    workspace = Path(packages).resolve().parent / "check-packages"
    unpack(Path(packages), crates, workspace)
    environment = os.environ | {"CARGO_TARGET_DIR": str(workspace / "target")}
    failed = []
    for crate in chosen:
        name = crate.split("@")[0]
        print(f"checking {name}", flush=True)
        command = ["cargo", "check", "--quiet", "--package", name]
        if subprocess.run(command, cwd=workspace, env=environment, check=False).returncode != 0:
            failed.append(name)
    if failed:
        raise CheckError(f"these do not compile from their package: {', '.join(failed)}")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except CheckError as error:
        print(f"error: {error}", file=sys.stderr)
        raise SystemExit(1) from error
