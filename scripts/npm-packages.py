#!/usr/bin/env python3
"""Pack the npm package `servo-agent-sdk` with a `servo` for each platform, and publish them.

Usage:
  npm-packages.py pack VERSION ARCHIVES OUT_DIR
  npm-packages.py publish VERSION DIR

All of it is one package of many versions: `1.2.3` is the SDK, and `1.2.3-linux-x64` is the
program for that platform. `1.2.3` names the others as optional dependencies under names of their
own, so npm installs the one that fits, and there is a single name to hold. `pack` takes the
programs from the archives of a release, and expects `npm run build` in `sdk/typescript`.
`publish` skips what npm has, so it can be run again.
"""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "sdk/typescript"
NAME = "servo-agent-sdk"
# What Rust calls a target, and what Node calls the same system and processor.
PLATFORMS = {
    "aarch64-apple-darwin": ("darwin", "arm64"),
    "x86_64-apple-darwin": ("darwin", "x64"),
    "aarch64-unknown-linux-musl": ("linux", "arm64"),
    "x86_64-unknown-linux-musl": ("linux", "x64"),
}
# What only somebody who works on the package needs.
OURS = ("devDependencies", "scripts")
VERSION = re.compile(r"\d+\.\d+\.\d+(?:-rc\.\d+)?")


class NpmError(Exception):
    """A package that cannot be made or published."""


def npm(*args: str, cwd: Path | None = None) -> str:
    done = subprocess.run(["npm", *args], cwd=cwd, capture_output=True, text=True, check=False)
    if done.returncode != 0:
        raise NpmError(f"npm {args[0]} failed:\n{done.stdout}{done.stderr}")
    return done.stdout


def sdk_manifest(manifest: dict[str, Any], version: str) -> dict[str, Any]:
    """The manifest of the SDK as it is published."""
    if manifest["version"] != version:
        raise NpmError(f"{PACKAGE.name} has version {manifest['version']}, not {version}")
    kept = {key: value for key, value in manifest.items() if key not in OURS}
    platforms = (f"{system}-{processor}" for system, processor in PLATFORMS.values())
    kept["optionalDependencies"] = {
        f"{NAME}-{platform}": f"npm:{NAME}@{version}-{platform}" for platform in platforms
    }
    return kept


def program_manifest(
    manifest: dict[str, Any], version: str, system: str, processor: str
) -> dict[str, Any]:
    """The manifest of the program for one platform."""
    return {
        "name": NAME,
        "version": f"{version}-{system}-{processor}",
        "description": f"The servo program for {NAME} on {system}-{processor}",
        "homepage": manifest["homepage"],
        "repository": manifest["repository"],
        "license": "SEE LICENSE IN LICENSE.md",
        "os": [system],
        "cpu": [processor],
        "files": ["bin"],
        # Yarn would otherwise leave it in an archive, where nothing can start it.
        "preferUnplugged": True,
    }


def make(folder: Path, manifest: dict[str, Any], out: Path) -> Path:
    (folder / "package.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    name = f"{NAME}-{manifest['version']}.tgz"
    npm("pack", "--ignore-scripts", "--pack-destination", str(out.resolve()), cwd=folder)
    return out / name


def pack(version: str, archives: Path, out: Path) -> list[Path]:
    if VERSION.fullmatch(version) is None:
        raise NpmError(f"{version!r} is not a release version")
    manifest = json.loads((PACKAGE / "package.json").read_text(encoding="utf-8"))
    if not (PACKAGE / "dist/index.js").is_file():
        raise NpmError("sdk/typescript is not built")
    out.mkdir(parents=True, exist_ok=True)
    made = []
    with tempfile.TemporaryDirectory() as temporary:
        folder = Path(temporary) / "sdk"
        shutil.copytree(PACKAGE / "dist", folder / "dist")
        for name in ("README.md", "LICENSE-MIT"):
            shutil.copy(PACKAGE / name, folder)
        made.append(make(folder, sdk_manifest(manifest, version), out))
        for target, (system, processor) in PLATFORMS.items():
            folder = Path(temporary) / target
            (folder / "bin").mkdir(parents=True)
            with tarfile.open(archives / f"servo-{version}-{target}.tar.gz") as archive:
                archive.extract("servo", folder / "bin", filter="data")
                archive.extract("LICENSE.md", folder, filter="data")
            text = f"# {NAME}\n\nThe `servo` program for [`{NAME}`]({manifest['homepage']}).\n"
            (folder / "README.md").write_text(text, encoding="utf-8")
            made.append(make(folder, program_manifest(manifest, version, system, processor), out))
    return made


def numbers(version: str) -> tuple[int, ...]:
    return tuple(int(number) for number in version.split("-")[0].split("."))


def tag_of(version: str, latest: str | None) -> str:
    """What `version` is found by. What `npm install` takes must not go back to an older one."""
    if "-" in version:
        return "next"
    if latest and "-" not in latest and numbers(latest) > numbers(version):
        return "stable-" + ".".join(version.split(".")[:2])
    return "latest"


def view(what: str) -> str | None:
    """The version that npm has for `what`."""
    done = subprocess.run(
        ["npm", "view", what, "version", "--json"], capture_output=True, text=True, check=False
    )
    if done.returncode == 0:
        return json.loads(done.stdout) if done.stdout.strip() else None
    if "E404" in done.stdout + done.stderr:
        return None
    raise NpmError(f"npm view {what} failed:\n{done.stdout}{done.stderr}")


def publish(version: str, packages: Path) -> list[str]:
    # The SDK last, since it names the others.
    platforms = [f"{system}-{processor}" for system, processor in PLATFORMS.values()]
    tags = {f"{version}-{platform}": platform for platform in platforms}
    tags[version] = tag_of(version, view(f"{NAME}@latest"))
    missing = [one for one in tags if not (packages / f"{NAME}-{one}.tgz").is_file()]
    if missing:
        raise NpmError(f"these are not packed: {', '.join(missing)}")
    published = []
    for one, tag in tags.items():
        if view(f"{NAME}@{one}") is not None:
            continue
        package = (packages / f"{NAME}-{one}.tgz").resolve()
        npm("publish", str(package), "--access", "public", "--tag", tag)
        published.append(f"{one} as {tag}")
    return published


def main(argv: list[str]) -> int:
    try:
        match argv[1:]:
            case ["pack", version, archives, out]:
                for package in pack(version, Path(archives), Path(out)):
                    print(f"{package.name} {package.stat().st_size / 1024 / 1024:.2f} MiB")
            case ["publish", version, packages]:
                print("\n".join(publish(version, Path(packages))) or "npm has all of them")
            case _:
                print(__doc__, file=sys.stderr)
                return 2
    except NpmError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
