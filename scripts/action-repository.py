#!/usr/bin/env python3
"""Write what the repository getservo/servo-action holds for the version of this checkout.

Usage:
  action-repository.py FOLDER

The action is written and tested in `action/`, next to the Servo it installs. The other
repository's workflow runs this on the tag of each release, and publishes the result
under the same version. FOLDER is that repository's checkout. Its `.github` folder stays
as it is, since a workflow's own token may not change one.
"""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KEPT = {".git", ".github"}
WRITTEN = {"LICENSE.md", "README.md", "VERSION", "action.yml", "lib", "publish"}


def write(folder: Path, root: Path = ROOT) -> str:
    """Replace what `folder` holds. Returns the version."""
    version = str(json.loads((root / "docs/versions.json").read_text(encoding="utf-8"))["current"])
    strange = sorted({entry.name for entry in folder.iterdir()} - KEPT - WRITTEN)
    if strange:
        raise SystemExit(f"{folder} is not the action's repository: it holds {strange[0]}")
    for entry in folder.iterdir():
        if entry.name in KEPT:
            continue
        if entry.is_dir() and not entry.is_symlink():
            shutil.rmtree(entry)
        else:
            entry.unlink()
    source = root / "action"
    shutil.copy(source / "action.yml", folder / "action.yml")
    (folder / "publish").mkdir()
    shutil.copy(source / "publish/action.yml", folder / "publish/action.yml")
    (folder / "lib").mkdir()
    for path in sorted((source / "lib").iterdir()):
        if path.is_file():
            shutil.copy(path, folder / "lib" / path.name)
    shutil.copy(root / "docs/public/install.sh", folder / "lib/install.sh")
    shutil.copy(source / "repository/README.md", folder / "README.md")
    shutil.copy(root / "LICENSE.md", folder / "LICENSE.md")
    (folder / "VERSION").write_text(f"{version}\n", encoding="utf-8")
    return version


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_dir():
        print(__doc__, file=sys.stderr)
        return 2
    print(write(Path(sys.argv[1])))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
