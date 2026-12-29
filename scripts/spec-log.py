#!/usr/bin/env python3
"""Print the spec's log, or move a branch's entries out of the old log file.

Usage: spec-log.py [--check] [SPEC_DIR]
       spec-log.py --move NAME [--base REF] [SPEC_DIR]

Each change adds a file of its own, ``log/<date>-<what-changed>.md``, so no two
branches edit the same one. Until 2026-12-29 every entry went at the top of
``log.md``, and each merge made the other open pull requests conflict there.

Without an option, it prints the entries by date, newest first, then the old file.
Links are printed as seen from SPEC_DIR.

``--check`` prints no log. It refuses a file name without a date and a name, front
matter without ``type: Log Entry``, text that is not a list, and an entry in
``log.md`` that is newer than the file's last day.

``--move`` takes the entries that this branch added to ``log.md``, compared with
where it left REF (``origin/main``), writes them to ``log/<date>-NAME.md``, and
gives ``log.md`` back the text it has there. It works in the middle of a merge that
conflicts in that file, and stages both files. It refuses when the branch also
changed or removed an older entry, because that edit would be lost.
"""

from __future__ import annotations

import argparse
import posixpath
import re
import subprocess
import sys
from collections import Counter
from datetime import date
from pathlib import Path

CLOSED = "2026-12-29"
NAME = re.compile(r"^(\d{4}-\d{2}-\d{2})-([a-z0-9]+(?:-[a-z0-9]+)*)\.md$")
FRONT_MATTER = "---\ntype: Log Entry\n---\n"
DAY = re.compile(r"^## (\d{4}-\d{2}-\d{2})$")
LINK = re.compile(r"(\]\()([^)\s]+)(?=[)\s])")

Entry = tuple[str, str]


class Refused(Exception):
    """What the person has to settle before the script can go on."""


def relink(text: str, start: str, *, inward: bool) -> str:
    """Rewrite relative links for text that moves into the folder `start`, or out of it."""

    def moved(match: re.Match[str]) -> str:
        target = match[2]
        if target.startswith("#") or re.match(r"[a-z]+:", target):
            return match[0]
        path = posixpath.relpath(target, start) if inward else posixpath.join(start, target)
        return match[1] + posixpath.normpath(path)

    return LINK.sub(moved, text)


def is_date(text: str) -> bool:
    try:
        date.fromisoformat(text)
    except ValueError:
        return False
    return True


def read_files(spec_dir: Path) -> tuple[list[Entry], list[str]]:
    """The day and the text of each file under log/, and what is wrong with them."""
    entries: list[Entry] = []
    errors: list[str] = []
    for path in sorted((spec_dir / "log").glob("*")):
        if path.name == "index.md":
            continue
        where = path.relative_to(spec_dir)
        name = NAME.match(path.name)
        if not name or not is_date(name[1]):
            errors.append(f"{where}: an entry is named {CLOSED}-what-changed.md")
            continue
        text = path.read_text(encoding="utf-8")
        body = text.removeprefix(FRONT_MATTER).strip()
        if not text.startswith(FRONT_MATTER):
            errors.append(f"{where}: an entry starts with the front matter 'type: Log Entry'")
        elif not body.startswith("- ") or re.search(r"^[^-\s]", body, re.MULTILINE):
            errors.append(f"{where}: an entry is a list, with '- ' before each change")
        entries.append((name[1], body))
    return entries, errors


def parse_old(text: str) -> list[Entry]:
    """Each list item of the old file with its day. Conflict markers are left out."""
    entries: list[tuple[str, list[str]]] = []
    day = ""
    for line in text.splitlines():
        if heading := DAY.match(line):
            day = heading[1]
        elif re.match(r"^(<{7}|={7}|>{7}|\|{7})", line):
            continue
        elif day and line.startswith("- "):
            entries.append((day, [line]))
        elif day and entries and entries[-1][0] == day:
            entries[-1][1].append(line)
    return [(day, "\n".join(lines).strip()) for day, lines in entries]


def render(spec_dir: Path, files: list[Entry]) -> str:
    days: dict[str, list[str]] = {}
    for day, body in files:
        days.setdefault(day, []).append(relink(body, "log", inward=False))
    text = (spec_dir / "log.md").read_text(encoding="utf-8")
    for section in re.split(r"^## ", text, flags=re.MULTILINE)[1:]:
        day, _, body = section.partition("\n")
        days.setdefault(day.strip(), []).append(body.strip())
    parts = [f"## {day}\n\n" + "\n".join(days[day]) for day in sorted(days, reverse=True)]
    return "\n\n".join(["# Log", *parts])


def check(spec_dir: Path) -> list[str]:
    errors = read_files(spec_dir)[1]
    for number, line in enumerate(
        (spec_dir / "log.md").read_text(encoding="utf-8").splitlines(), 1
    ):
        if (heading := DAY.match(line)) and heading[1] > CLOSED:
            errors.append(
                f"log.md:{number}: this file is closed; "
                "move the entry with `task spec:log:move -- <what-changed>`"
            )
    return errors


def git(root: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(root), *args], capture_output=True, text=True, encoding="utf-8"
    )
    if done.returncode:
        raise Refused(f"git {args[0]} failed: {done.stderr.strip()}")
    return done.stdout


def move(spec_dir: Path, name: str, base: str) -> list[Path]:
    if not NAME.match(f"{CLOSED}-{name}.md"):
        raise Refused(f"{name!r} is not a name such as git-over-ssh")
    old = spec_dir / "log.md"
    fork = git(spec_dir, "merge-base", "HEAD", base).strip()
    # In a merge the working file holds both sides, so the branch's own side is in HEAD.
    merging = Path(git(spec_dir, "rev-parse", "--absolute-git-dir").strip(), "MERGE_HEAD").exists()
    before = git(spec_dir, "show", f"{fork}:./log.md")
    mine = git(spec_dir, "show", "HEAD:./log.md") if merging else old.read_text(encoding="utf-8")
    ours, theirs = Counter(parse_old(mine)), Counter(parse_old(before))
    if lost := theirs - ours:
        listed = "\n".join(f"  {day}: {text.splitlines()[0]}" for day, text in lost)
        raise Refused(
            f"this branch also changed or removed older entries; undo that first:\n{listed}"
        )
    days: dict[str, list[str]] = {}
    for day, text in (ours - theirs).elements():
        days.setdefault(day, []).append(relink(text, "log", inward=True))
    if not days:
        raise Refused(f"this branch adds nothing to log.md that {base} did not have")
    files = {spec_dir / "log" / f"{day}-{name}.md": texts for day, texts in days.items()}
    if taken := [str(path) for path in files if path.exists()]:
        raise Refused(f"{', '.join(taken)} exists already; choose another name")
    (spec_dir / "log").mkdir(exist_ok=True)
    for path, texts in files.items():
        path.write_text(f"{FRONT_MATTER}\n" + "\n".join(texts) + "\n", encoding="utf-8")
    source = "MERGE_HEAD" if merging else fork
    old.write_text(git(spec_dir, "show", f"{source}:./log.md"), encoding="utf-8")
    git(spec_dir, "add", "--", "log.md", *(f"log/{path.name}" for path in files))
    return list(files)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Print or check the spec's log.")
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--move", metavar="NAME")
    parser.add_argument("--base", metavar="REF", default="origin/main")
    parser.add_argument("spec_dir", nargs="?", type=Path, default=Path("spec"))
    args = parser.parse_args(argv)
    if args.move is not None:
        try:
            written = move(args.spec_dir, args.move, args.base)
        except Refused as refused:
            print(f"error: {refused}", file=sys.stderr)
            return 1
        print(f"moved to {', '.join(map(str, written))}")
        return 0
    if errors := check(args.spec_dir):
        print("\n".join(errors), file=sys.stderr)
        return 1
    if not args.check:
        print(render(args.spec_dir, read_files(args.spec_dir)[0]))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
