#!/usr/bin/env python3
"""Write the README of each published crate, which crates.io shows, from the root one.

A crate's README is the root ``README.md`` without its design philosophy, with the
license of that crate alone, and with images that load from outside the repository.
A placeholder crate also says that it is one. ``--check`` writes nothing and fails
when a README is out of date; ``scripts/tests/test_crate_readmes.py`` runs it.
"""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPOSITORY = "https://github.com/brandonburrus/servo"
LICENSE_FILES = {"MIT": "LICENSE-MIT", "FSL-1.1-MIT": "LICENSE.md"}
PLACEHOLDER = "This crate only reserves a name. It has no functionality yet.\n\n"


def replace_section(text: str, heading: str, body: str | None) -> str:
    """Give the section a new body, or drop it when there is none.

    A dropped section leaves its notes behind: they are about Servo as a whole.
    """
    section = re.compile(rf"^## {re.escape(heading)}\n(.*?)(?=^## |\Z)", re.DOTALL | re.MULTILINE)
    found = section.search(text)
    if found is None:
        raise SystemExit(f"error: README.md has no section named {heading}")
    if body is None:
        notes = "".join(re.findall(r"(?:^>.*\n)+", found[1], re.MULTILINE))
        new = f"{notes}\n" if notes else ""
    else:
        new = f"## {heading}\n\n{body}\n"
    return text[: found.start()] + new + text[found.end() :]


def render(base: str, package: dict[str, str]) -> str:
    name, license_id = package["name"], package["license"]
    if license_id not in LICENSE_FILES:
        raise SystemExit(f"error: {name} has a license with no known file: {license_id}")
    link = f"{REPOSITORY}/blob/main/{LICENSE_FILES[license_id]}"
    text = replace_section(base, "Design Philosophy", None)
    text = replace_section(text, "License", f"`{name}` is [{license_id}]({link}).")
    text = text.replace('".github/', f'"{REPOSITORY}/raw/HEAD/.github/')
    if package["description"].startswith("Placeholder"):
        text = text.replace("## ", f"{PLACEHOLDER}## ", 1)
    return text


def readmes(root: Path) -> dict[Path, str]:
    """What the README of each published crate should hold, by its path."""
    base = (root / "README.md").read_text(encoding="utf-8")
    workspace = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    wanted = {}
    for member in workspace["members"]:
        manifest = (root / member / "Cargo.toml").read_text(encoding="utf-8")
        package = tomllib.loads(manifest)["package"]
        publish = package.get("publish", True)
        if isinstance(publish, dict):
            publish = workspace["package"]["publish"]
        if publish:
            wanted[root / member / "README.md"] = render(base, package)
    return wanted


def main(argv: list[str] | None = None, root: Path = ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail when a README is out of date")
    arguments = parser.parse_args(argv)
    stale = [
        (path, text)
        for path, text in readmes(root).items()
        if not path.is_file() or path.read_text(encoding="utf-8") != text
    ]
    for path, text in stale:
        print(f"{'out of date' if arguments.check else 'wrote'}: {path.relative_to(root)}")
        if not arguments.check:
            path.write_text(text, encoding="utf-8")
    if arguments.check and stale:
        print("error: run `task readmes` and commit what it writes", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
