#!/usr/bin/env python3
"""Pack the Python package `servo-agent-sdk` with a `servo` for each platform.

Usage: python-packages.py VERSION ARCHIVES OUT_DIR

A wheel names the platform that it is for, and pip takes the one that fits. So all of them are the
same but for the program, which comes from the archives of a release. There is no source
distribution, because pip would take that where no wheel fits, and it has no program.
"""

from __future__ import annotations

import base64
import hashlib
import re
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "sdk/python"
# What Rust calls a target, and the tags of the systems that its program runs on. Those for Linux
# are linked with musl and need no library, so they run with glibc too.
PLATFORMS = {
    "aarch64-apple-darwin": ("macosx_11_0_arm64",),
    "x86_64-apple-darwin": ("macosx_10_12_x86_64",),
    "aarch64-unknown-linux-musl": ("manylinux_2_17_aarch64", "musllinux_1_1_aarch64"),
    "x86_64-unknown-linux-musl": ("manylinux_2_17_x86_64", "musllinux_1_1_x86_64"),
}
VERSION = re.compile(r"\d+\.\d+\.\d+(?:-rc\.\d+)?")
ANY = "py3-none-any"
# The same whenever it is packed.
WHEN = (1980, 1, 1, 0, 0, 0)


class PackError(Exception):
    """A package that cannot be made."""


def build(out: Path) -> Path:
    """The package without a program."""
    subprocess.run(["uv", "build", "--wheel", str(PACKAGE), "--out-dir", str(out)], check=True)
    [wheel] = out.glob(f"*-{ANY}.whl")
    return wheel


def program_of(archive: Path) -> tuple[bytes, bytes]:
    """The program in the archive of a release, and its license."""
    with tarfile.open(archive) as files:
        found = [files.extractfile(name) for name in ("servo", "LICENSE.md")]
        program, license = (one.read() for one in found if one is not None)
    return program, license


def tagged(wheel: Path, tags: tuple[str, ...], program: bytes, license: bytes, out: Path) -> Path:
    """`wheel` for the platform of `tags`, with its program."""
    files: dict[str, tuple[bytes, int]] = {}
    with zipfile.ZipFile(wheel) as source:
        for one in source.infolist():
            files[one.filename] = (source.read(one), 0o644)
    info = next(name for name in files if name.endswith(".dist-info/WHEEL")).rpartition("/")[0]
    about = files[f"{info}/WHEEL"][0].decode()
    about = about.replace("Root-Is-Purelib: true", "Root-Is-Purelib: false")
    lines = "".join(f"Tag: py3-none-{tag}\n" for tag in tags)
    if f"Tag: {ANY}\n" not in about or "Purelib: false" not in about:
        raise PackError(f"{wheel.name} is not as this expects it:\n{about}")
    files[f"{info}/WHEEL"] = (about.replace(f"Tag: {ANY}\n", lines).encode(), 0o644)
    files["servo_agent_sdk/bin/servo"] = (program, 0o755)
    files["servo_agent_sdk/bin/LICENSE.md"] = (license, 0o644)
    del files[f"{info}/RECORD"]
    record = ""
    for name, (content, _) in files.items():
        digest = base64.urlsafe_b64encode(hashlib.sha256(content).digest()).rstrip(b"=").decode()
        record += f"{name},sha256={digest},{len(content)}\n"
    files[f"{info}/RECORD"] = (f"{record}{info}/RECORD,,\n".encode(), 0o644)

    made = out / wheel.name.replace(ANY, f"py3-none-{'.'.join(tags)}")
    with zipfile.ZipFile(made, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as target:
        for name, (content, mode) in files.items():
            entry = zipfile.ZipInfo(name, WHEN)
            entry.compress_type = zipfile.ZIP_DEFLATED
            # A file, as Unix says it, and who may do what with it.
            entry.external_attr = (0o100000 | mode) << 16
            target.writestr(entry, content)
    return made


def pack(version: str, archives: Path, out: Path) -> list[Path]:
    if VERSION.fullmatch(version) is None:
        raise PackError(f"{version!r} is not a release version")
    if f'\nversion = "{version}"\n' not in (PACKAGE / "pyproject.toml").read_text():
        raise PackError(f"sdk/python does not have the version {version}")
    out.mkdir(parents=True, exist_ok=True)
    made = []
    with tempfile.TemporaryDirectory() as temporary:
        wheel = build(Path(temporary))
        for target, tags in PLATFORMS.items():
            program, license = program_of(archives / f"servo-{version}-{target}.tar.gz")
            made.append(tagged(wheel, tags, program, license, out))
    return made


def main(argv: list[str]) -> int:
    if len(argv) != 4:
        print(__doc__, file=sys.stderr)
        return 2
    try:
        for package in pack(argv[1], Path(argv[2]), Path(argv[3])):
            print(f"{package.name} {package.stat().st_size / 1024 / 1024:.2f} MiB")
    except PackError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
