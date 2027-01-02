#!/usr/bin/env python3
"""Set the workspace version from a release tag before publishing.

Usage: set-release-version.py <tag> [prerelease]

The release tag is the source of truth: `v1.2.3` sets every workspace crate to
`1.2.3`, and `v1.2.3-rc.1` sets them to `1.2.3-rc.1` when `prerelease` is
`true`. `prerelease` defaults to `false`. The workspace dependency constraints,
the Python packages, the TypeScript SDK, and the lockfile are rewritten in the same pass so
`cargo publish --locked` sees a consistent tree. It fails when `CHANGELOG.md`, which the CLI
embeds, has no `## [<version>]` section or an empty one. scripts/prepare-release.py runs this for
the release pull request; crates.io publishing happens after it merges.
"""

from __future__ import annotations

import re
import sys
import tomllib
from pathlib import Path
from typing import NoReturn

TAG = re.compile(
    r"^v(?P<version>(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"
    r"(?:-rc\.(?:0|[1-9]\d*))?)$"
)

# `servo-workflow`, the module that workflow scripts import, and `servo-agent-sdk` on PyPI.
PYTHON_PACKAGES = (
    Path("plugins/workflows/pyproject.toml"),
    Path("sdk/python/pyproject.toml"),
    Path("sdk/python/src/servo_agent_sdk/_version.py"),
)
# `servo-agent-sdk` on npm, and how many versions of its own each file has.
NPM_PACKAGE = {
    Path("sdk/typescript/package.json"): 1,
    Path("sdk/typescript/package-lock.json"): 2,
    Path("sdk/typescript/src/version.ts"): 1,
}


def fail(message: str) -> NoReturn:
    print(f"error: {message}", file=sys.stderr)
    raise SystemExit(1)


def replace_exactly(
    text: str, pattern: re.Pattern[str], replacement: str, count: int, what: str
) -> str:
    updated, changes = pattern.subn(replacement, text)
    if changes != count:
        fail(f"expected to rewrite {count} {what}, found {changes}")
    return updated


def rewrite_manifest(text: str, version: str) -> str:
    package = re.search(r"(?ms)^\[workspace\.package\]\n(?P<body>.*?)(?=^\[|\Z)", text)
    if package is None:
        fail("Cargo.toml has no [workspace.package] section")
    body, changes = re.subn(
        r'(?m)^version = "[^"]*"$',
        f'version = "{version}"',
        package.group("body"),
        count=1,
    )
    if changes != 1:
        fail("Cargo.toml [workspace.package] has no version field")
    text = text[: package.start("body")] + body + text[package.end("body") :]

    dependencies = re.search(r"(?ms)^\[workspace\.dependencies\]\n(?P<body>.*?)(?=^\[|\Z)", text)
    if dependencies is None:
        fail("Cargo.toml has no [workspace.dependencies] section")
    body = dependencies.group("body")

    def rewrite_dependency(match: re.Match[str]) -> str:
        line = match.group(0)
        updated, changes = re.subn(r'(?<=version = ")[^"]*(?=")', version, line, count=1)
        if changes != 1:
            fail(f"workspace dependency {line!r} has no inline version")
        return updated

    body, changes = re.subn(
        r"(?m)^servo-agent(?:-[A-Za-z0-9-]+)?\s*=\s*\{[^}\n]*\}$",
        rewrite_dependency,
        body,
    )
    if changes == 0:
        fail("Cargo.toml [workspace.dependencies] has no servo-agent dependencies")
    return text[: dependencies.start("body")] + body + text[dependencies.end("body") :]


def rewrite_python(text: str, version: str, what: str) -> str:
    # PyPI reads `1.2.3-rc.1` as `1.2.3rc1`.
    field = re.compile(r'(?m)^(version|VERSION) = "[^"]*"$')
    return replace_exactly(text, field, rf'\g<1> = "{version}"', 1, f"version in {what}")


def rewrite_npm(text: str, version: str, count: int, what: str) -> str:
    # The name stands right above it in the JSON, where other packages have versions too.
    field = re.compile(r'((?:"name": "servo-agent-sdk",\s+"version": |VERSION = )")[^"]*(?=")')
    return replace_exactly(text, field, rf"\g<1>{version}", count, f"versions in {what}")


def check_changelog(text: str, version: str) -> None:
    heading = re.compile(rf"^## \[{re.escape(version)}\](?:\s|$)")
    lines = text.splitlines()
    start = next((i for i, line in enumerate(lines) if heading.match(line)), None)
    if start is None:
        fail(f"CHANGELOG.md has no ## [{version}] section")
    end = next(
        (i for i in range(start + 1, len(lines)) if lines[i].startswith("## ")),
        len(lines),
    )
    if not any(line.strip() for line in lines[start + 1 : end]):
        fail(f"CHANGELOG.md section ## [{version}] is empty")


def workspace_members(root: Path) -> set[str]:
    manifest = tomllib.loads((root / "Cargo.toml").read_text())
    members = manifest.get("workspace", {}).get("members", [])
    names: set[str] = set()
    for member in members:
        package = tomllib.loads((root / member / "Cargo.toml").read_text())
        names.add(package["package"]["name"])
    return names


def rewrite_lock(text: str, members: set[str], version: str) -> str:
    updated_members: set[str] = set()

    def rewrite_package(match: re.Match[str]) -> str:
        block = match.group(0)
        name = re.search(r'(?m)^name = "([^"]+)"$', block)
        if name is None or name.group(1) not in members:
            return block
        updated, changes = re.subn(
            r'(?m)^version = "[^"]*"$', f'version = "{version}"', block, count=1
        )
        if changes != 1:
            fail(f"Cargo.lock package {name.group(1)} has no version field")
        updated_members.add(name.group(1))
        return updated

    text = re.sub(
        r"(?ms)^\[\[package\]\]\n.*?(?=^\[\[package\]\]\n|\Z)",
        rewrite_package,
        text,
    )
    missing = members - updated_members
    if missing:
        fail(f"Cargo.lock is missing workspace packages: {', '.join(sorted(missing))}")
    return text


def main(argv: list[str]) -> int:
    if len(argv) not in (2, 3):
        fail("usage: set-release-version.py <tag> [prerelease]")
    tag = argv[1]
    prerelease = argv[2] if len(argv) == 3 else "false"
    if prerelease not in ("true", "false"):
        fail(f"prerelease must be true or false, got {prerelease!r}")
    match = TAG.fullmatch(tag)
    if match is None:
        fail(f"release tag {tag!r} must look like v1.2.3 or v1.2.3-rc.1")
    version = match.group("version")
    is_prerelease = "-" in version
    if prerelease == "true" and not is_prerelease:
        fail(f"release tag {tag} is not an rc version; pass false for prerelease")
    if prerelease == "false" and is_prerelease:
        fail(f"release tag {tag} is an rc version; pass true for prerelease")

    root = Path(__file__).resolve().parent.parent
    manifest_path = root / "Cargo.toml"
    lock_path = root / "Cargo.lock"
    changelog_path = root / "CHANGELOG.md"
    manifest = rewrite_manifest(manifest_path.read_text(), version)
    members = workspace_members(root)
    lock = rewrite_lock(lock_path.read_text(), members, version)
    packages = {
        root / path: rewrite_python((root / path).read_text(), version, path.name)
        for path in PYTHON_PACKAGES
    }
    packages |= {
        root / path: rewrite_npm((root / path).read_text(), version, count, path.name)
        for path, count in NPM_PACKAGE.items()
    }
    check_changelog(changelog_path.read_text(), version)
    for path, text in packages.items():
        path.write_text(text)
    manifest_path.write_text(manifest)
    lock_path.write_text(lock)
    print(version)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
