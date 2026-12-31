#!/usr/bin/env python3
"""Name what the compiled dependencies of a commit are made of, for the caches of CI.

``.github/actions/rust`` puts this name in the key of each cache. A cache holds the
crates of others and never those of the workspace, so it is only worth saving again
when one of them would compile differently: another version, another feature, another
profile or compiler. The key that ``rust-cache`` makes by itself changes with every edit
to a dependency table, and each change saved some 6 GB of what was already there.

    scripts/dependency-key.py [--workspace app/shell] [--rev HEAD^1]
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import subprocess
import tarfile
import tomllib
from pathlib import PurePosixPath

TABLES = ("dependencies", "dev-dependencies", "build-dependencies")
# What else decides how a crate compiles.
ENVIRONMENT = ("CARGO_BUILD_", "CARGO_ENCODED_", "CARGO_INCREMENTAL", "CARGO_PROFILE_", "RUSTFLAGS")


def committed(rev: str) -> dict[str, str]:
    """The manifests, lockfiles, and settings of Cargo in a commit, by path."""
    names = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml")
    listed = subprocess.run(
        ["git", "ls-tree", "-r", "--name-only", "-z", rev],
        capture_output=True,
        check=True,
        text=True,
    ).stdout.split("\0")
    paths = [path for path in listed if path.endswith(names)]
    # One archive, because a process for each of some 40 manifests is slow.
    archive = subprocess.run(
        ["git", "archive", "--format=tar", rev, "--", *paths], capture_output=True, check=True
    ).stdout
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        return {
            member.name: tar.extractfile(member).read().decode()
            for member in tar.getmembers()
            if member.isfile()
        }


def of_workspace(files: dict[str, str], workspace: str) -> dict[str, str]:
    """The files that belong to a workspace: those below it, but not below another one."""
    roots = {str(PurePosixPath(path).parent) for path in files if path.endswith("Cargo.lock")}

    def root_of(path: str) -> str | None:
        return next((str(up) for up in PurePosixPath(path).parents if str(up) in roots), None)

    return {path: text for path, text in files.items() if root_of(path) == workspace}


def features(manifest: dict, external: set[str], found: dict[str, set[str]]) -> None:
    """Add the features that a manifest asks of the crates of others."""
    for name, value in manifest.items():
        if not isinstance(value, dict):
            continue
        if name not in TABLES:
            features(value, external, found)
            continue
        for alias, wanted in value.items():
            wanted = wanted if isinstance(wanted, dict) else {}
            crate = wanted.get("package", alias)
            if crate in external:
                asked = found.setdefault(crate, set())
                asked.update(wanted.get("features", ()))
                # A crate that inherits its version says nothing about the defaults.
                if wanted.get("default-features", "workspace" not in wanted):
                    asked.add("default")


def key(files: dict[str, str], workspace: str, environment: dict[str, str]) -> str:
    own = of_workspace(files, workspace)
    path = PurePosixPath(workspace)
    locked = tomllib.loads(own[str(path / "Cargo.lock")])["package"]
    external = [package for package in locked if "source" in package]
    asked: dict[str, set[str]] = {}
    for name, text in own.items():
        if name.endswith("Cargo.toml"):
            features(tomllib.loads(text), {package["name"] for package in external}, asked)
    root = tomllib.loads(own[str(path / "Cargo.toml")])
    parts = {
        "crates": sorted(
            (package["name"], package["version"], package["source"], package.get("checksum", ""))
            for package in external
        ),
        "features": {crate: sorted(names) for crate, names in sorted(asked.items())},
        "profile": root.get("profile"),
        "patch": root.get("patch"),
        # The toolchain file of the repository holds for the workspaces inside it too.
        "settings": {
            name: text
            for name, text in sorted(files.items())
            if name.endswith(("rust-toolchain.toml", ".cargo/config.toml"))
        },
        "environment": {
            name: value
            for name, value in sorted(environment.items())
            # The image decides which C library and compiler the C code in a crate meets.
            if name.startswith(ENVIRONMENT) or name == "ImageOS"
        },
    }
    return hashlib.sha256(json.dumps(parts, sort_keys=True).encode()).hexdigest()[:12]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--workspace", default=".", help="the folder of its Cargo.lock")
    parser.add_argument("--rev", default="HEAD")
    arguments = parser.parse_args()
    print(key(committed(arguments.rev), arguments.workspace, dict(os.environ)))


if __name__ == "__main__":
    main()
