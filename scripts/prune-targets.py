#!/usr/bin/env python3
"""Delete the build directories of idle linked worktrees.

Cargo never collects ``target/``, and every worktree builds its own, so finished
sessions and subagents leave tens of gigabytes each behind. This removes
``target/`` from a linked worktree that has not been built in for a while.

It never touches the main checkout, the worktree it is run from, a directory
Cargo did not write, or a build that holds Cargo's lock. The cost of a wrong
guess is one rebuild.
"""

from __future__ import annotations

import argparse
import fcntl
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

DEFAULT_IDLE_HOURS = 24


def worktrees(root: Path) -> list[Path]:
    """Return every checkout of the repository at ``root``, the main one first."""
    listing = subprocess.run(
        ["git", "worktree", "list", "--porcelain"],
        cwd=root,
        check=True,
        text=True,
        capture_output=True,
    ).stdout
    prefix = "worktree "
    return [
        Path(line.removeprefix(prefix)).resolve()
        for line in listing.splitlines()
        if line.startswith(prefix)
    ]


def lock_files(target: Path) -> list[Path]:
    """Return Cargo's lock files: one per profile, one level deeper for a triple."""
    return [*target.glob("*/.cargo-lock"), *target.glob("*/*/.cargo-lock")]


def is_locked(lock_file: Path) -> bool:
    with lock_file.open() as handle:
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return True
    return False


def last_built(target: Path) -> float:
    """Return the newest modification time down to the files in ``deps/``."""
    entries = [target]
    for pattern in ("*", "*/*", "*/*/*", "*/*/*/*"):
        entries.extend(target.glob(pattern))
    return max(entry.lstat().st_mtime for entry in entries)


def stale_targets(root: Path, keep: list[Path], idle_seconds: float, now: float) -> list[Path]:
    keep = [path.resolve() for path in keep]
    stale = []
    for worktree in worktrees(root)[1:]:
        target = worktree / "target"
        if target.is_symlink() or not target.is_dir():
            continue
        if any(path.is_relative_to(worktree) for path in keep):
            continue
        locks = lock_files(target)
        if not locks or any(is_locked(lock) for lock in locks):
            continue
        if now - last_built(target) >= idle_seconds:
            stale.append(target)
    return stale


def session_directory() -> list[Path]:
    """Return the ``cwd`` a Claude Code hook passes on stdin."""
    try:
        cwd = json.load(sys.stdin)["cwd"]
    except (OSError, ValueError, KeyError, TypeError):
        return []
    return [Path(cwd)]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd(), help="any checkout of the repo")
    parser.add_argument("--keep", type=Path, action="append", default=[], help="worktree to spare")
    parser.add_argument("--idle-hours", type=float, default=DEFAULT_IDLE_HOURS)
    parser.add_argument("--dry-run", action="store_true", help="list what would be deleted")
    parser.add_argument("--hook", action="store_true", help="read a Claude Code hook's stdin")
    args = parser.parse_args(argv)

    # Under a desktop session a hook runs from the main checkout, so the
    # session's own worktree arrives on stdin and not as the working directory.
    keep = [Path.cwd(), *args.keep, *(session_directory() if args.hook else [])]
    stale = stale_targets(args.root, keep, args.idle_hours * 3600, time.time())
    verb = "would delete" if args.dry_run else "deleting"
    for target in stale:
        print(f"{verb} {target}")
        if not args.dry_run:
            # A file that vanishes underneath us is not worth failing a session over.
            shutil.rmtree(target, ignore_errors=True)
    if not stale:
        print("no stale build directories")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
