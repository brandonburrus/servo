#!/usr/bin/env python3
"""Compile Servo for a Mac on Linux, and link it on a Mac.

Usage:
  mac-link.py compile TARGET PARTS_DIR
  mac-link.py link PARTS_DIR BINARY

The release workflow runs `compile` on Linux, because the Macs that GitHub gives take
twice as long and are few. Only Apple's linker and its SDK, which may not leave a Mac,
are missing there. So `rustc` gets this script as its linker, and it puts every file the
linker would read into PARTS_DIR, with the arguments it was given. `link` hands them to
the real linker on a Mac.
"""

from __future__ import annotations

import json
import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parents[1]
TARGETS = ("aarch64-apple-darwin", "x86_64-apple-darwin")
ARGUMENTS = "arguments.json"
# Set for the linker alone. It tells the script that `rustc` runs it, and where to.
PARTS = "SERVO_LINK_PARTS"
# Loaded at their first use, which saves every start their time. Only here: an older
# linker does not know the option, and `cargo install` has to work with one. macOS before
# 15 loads them at the start.
DELAYED = ("Security", "AudioToolbox", "CoreAudio", "Foundation", "CoreFoundation")
# `ring` is the only C in the build. It can do without the system's headers, but asks
# Apple's for the kind of system, and Clang's own for `malloc`, which it never calls.
HEADERS = {
    "TargetConditionals.h": "#define TARGET_OS_MAC 1\n"
    "#define TARGET_OS_OSX 1\n"
    "#define TARGET_OS_IPHONE 0\n"
}
C_FLAGS = ("-nostdlibinc", "-DRING_CORE_NOSTDLIBINC=1", "-D__MM_MALLOC_H")


class LinkError(Exception):
    """Something the linker needs that would not reach the Mac."""


def expand(arguments: list[str]) -> list[str]:
    """`rustc` puts the arguments in a file when there are too many for a command line."""
    expanded: list[str] = []
    for argument in arguments:
        if argument.startswith("@"):
            expanded += shlex.split(Path(argument[1:]).read_text(encoding="utf-8"))
        else:
            expanded.append(argument)
    return expanded


def collect(arguments: list[str], parts: Path) -> None:
    """Stand in for the linker: keep what it would read, and write an empty program."""
    kept: list[str | dict[str, str]] = []
    output: Path | None = None
    rest = iter(expand(arguments))
    for argument in rest:
        if argument == "-o":
            output = Path(next(rest))
        elif argument == "-L":
            # Folders of C libraries, which `rustc` has put into the `.rlib` files.
            next(rest)
        elif argument.startswith("/"):
            source = Path(argument)
            name = f"{len(kept):04}-{source.name}"
            shutil.copyfile(source, parts / name)
            kept.append({"file": name})
        elif "/" in argument:
            raise LinkError(f"the linker argument {argument!r} names a path on this machine")
        else:
            kept.append(argument)
    if output is None:
        raise LinkError("the linker was not told what to write")
    if (parts / ARGUMENTS).exists():
        raise LinkError("the linker ran twice, and one program was expected")
    (parts / ARGUMENTS).write_text(json.dumps(kept, indent=1), encoding="utf-8")
    output.touch()


def archiver() -> Path:
    """The `llvm-ar` of the toolchain, since not every Linux has one."""
    command = ["rustc", "--print", "target-libdir"]
    printed = subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout
    path = Path(printed.strip()).parent / "bin" / "llvm-ar"
    if not path.is_file():
        raise LinkError("llvm-ar is missing: run rustup component add llvm-tools")
    return path


def compile_environment(target: str, parts: Path, headers: Path) -> dict[str, str]:
    name = target.replace("-", "_")
    return {
        f"CC_{name}": "clang",
        f"AR_{name}": str(archiver()),
        f"CFLAGS_{name}": " ".join([*C_FLAGS, f"-I{headers}"]),
        f"CARGO_TARGET_{name.upper()}_LINKER": str(Path(__file__).resolve()),
        # The program here is empty. `link` strips the real one.
        "CARGO_PROFILE_DIST_STRIP": "none",
        # Keeps the C build from asking for an SDK. `rustc` warns that it found none, which
        # does not matter here.
        "SDKROOT": "/",
        PARTS: str(parts),
    }


def compile_command(target: str) -> list[str]:
    command = ["cargo", "rustc", "--profile", "dist", "--locked", "-p", "servo-agent"]
    command += ["--bin", "servo", "--target", target, "--"]
    for name in DELAYED:
        command += ["-C", f"link-arg=-Wl,-delay_framework,{name}"]
    return command


def compile_parts(target: str, parts: Path) -> None:
    if target not in TARGETS:
        raise LinkError(f"{target!r} is not a Mac target")
    parts = parts.resolve()
    parts.mkdir(parents=True)
    headers = ROOT / "target" / "mac-headers"
    headers.mkdir(parents=True, exist_ok=True)
    for name, text in HEADERS.items():
        (headers / name).write_text(text, encoding="utf-8")
    environment = os.environ | compile_environment(target, parts, headers)
    subprocess.run(compile_command(target), cwd=ROOT, env=environment, check=True)
    if not (parts / ARGUMENTS).is_file():
        raise LinkError("cargo linked nothing, so there are no parts")


def link_arguments(parts: Path) -> list[str]:
    kept = json.loads((parts / ARGUMENTS).read_text(encoding="utf-8"))
    return [str(parts / item["file"]) if isinstance(item, dict) else item for item in kept]


def link(parts: Path, binary: Path) -> None:
    binary.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["cc", *link_arguments(parts), "-o", str(binary)], check=True)
    subprocess.run(["strip", str(binary)], check=True)


def usage() -> NoReturn:
    print(__doc__.strip(), file=sys.stderr)
    raise SystemExit(2)


def main(arguments: list[str]) -> None:
    if parts := os.environ.get(PARTS):
        collect(arguments, Path(parts))
        return
    match arguments:
        case ["compile", target, parts]:
            compile_parts(target, Path(parts))
        case ["link", parts, binary]:
            link(Path(parts), Path(binary))
        case _:
            usage()


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (LinkError, OSError, subprocess.CalledProcessError) as error:
        print(f"error: {error}", file=sys.stderr)
        raise SystemExit(1) from error
