#!/usr/bin/env python3
"""List the decision records under spec/adr/, with what each amends or replaces.

Usage: spec-adrs.py [--check] [SPEC_DIR]

The list is printed and not kept in a file, because two branches that each add a
record would both add a row at its end, and conflict. The header of each record
holds its status and date. A record that another one amends or supersedes is
listed as such even where only the newer header says so.

``--check`` prints no list. Both modes refuse:
- a number that two records have, which git merges without a conflict;
- a heading that names another number than the file;
- a record without a **Status** or a **Date**.
"""

from __future__ import annotations

import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

NAME = re.compile(r"^(\d{4})-.+\.md$")
HEADING = re.compile(r"^# ADR-(\d{4}): (.+)$", re.MULTILINE)
STATUS = re.compile(r"^\*\*Status\*\*: *(.+)$", re.MULTILINE)
DATE = re.compile(r"^\*\*Date\*\*: *(\d{4}-\d{2}-\d{2})", re.MULTILINE)
RELATION = re.compile(r"\b(superseded by|supersedes|amended by|amends)\b", re.IGNORECASE)
CITED = re.compile(r"\[ADR-(\d{4})\]")
OPPOSITE = {
    "superseded by": "supersedes",
    "supersedes": "superseded by",
    "amended by": "amends",
    "amends": "amended by",
}


@dataclass
class Record:
    number: str
    title: str
    file: str
    status: str
    date: str
    relations: dict[str, set[str]] = field(
        default_factory=lambda: {name: set() for name in OPPOSITE}
    )

    def state(self) -> str:
        parts = [] if self.relations["superseded by"] else [self.status]
        for name, numbers in self.relations.items():
            if numbers:
                parts.append(f"{name} {', '.join(sorted(numbers))}")
        text = ", ".join(parts)
        return text[0].upper() + text[1:]


def relations(header: str) -> list[tuple[str, str]]:
    """Each relation that the lines above the first section state, with the number it names."""
    found = []
    for line in header.splitlines():
        if not line.startswith("**"):
            continue
        parts = RELATION.split(line)
        for name, text in zip(parts[1::2], parts[2::2], strict=True):
            found += [(name.lower(), number) for number in CITED.findall(text)]
    return found


def load(spec_dir: Path) -> tuple[list[Record], list[str]]:
    records: dict[str, Record] = {}
    stated: list[tuple[str, str, str]] = []
    errors: list[str] = []
    for path in sorted((spec_dir / "adr").glob("*.md")):
        if path.name == "index.md":
            continue
        where = path.relative_to(spec_dir)
        name = NAME.match(path.name)
        if not name:
            errors.append(f"{where}: a record is named 0001-what-was-decided.md")
            continue
        number = name[1]
        if number in records:
            errors.append(f"{where}: ADR-{number} is already adr/{records[number].file}")
            continue
        header = path.read_text(encoding="utf-8").split("\n## ", 1)[0]
        heading, status, date = (find.search(header) for find in (HEADING, STATUS, DATE))
        if not heading or heading[1] != number:
            errors.append(f"{where}: the heading is not '# ADR-{number}: Title'")
        if not status:
            errors.append(f"{where}: no **Status** line")
        if not date:
            errors.append(f"{where}: no **Date** line with a date")
        records[number] = Record(
            number=number,
            title=heading[2] if heading else "",
            file=path.name,
            status=re.split(r"[ ,.(]", status[1])[0] if status else "",
            date=date[1] if date else "",
        )
        stated += [(number, relation, other) for relation, other in relations(header)]
    for number, relation, other in stated:
        records[number].relations[relation].add(other)
        if other in records:
            records[other].relations[OPPOSITE[relation]].add(number)
    return list(records.values()), errors


def table(records: list[Record]) -> str:
    rows = [f"| {r.number} | [{r.title}](adr/{r.file}) | {r.state()} | {r.date} |" for r in records]
    return "\n".join(["| # | Title | Status | Date |", "|---|---|---|---|", *rows])


def main(argv: list[str]) -> int:
    check = "--check" in argv
    rest = [arg for arg in argv if arg != "--check"]
    spec_dir = Path(rest[0]) if rest else Path("spec")
    records, errors = load(spec_dir)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    if not check:
        print(table(records))
    following = max((int(r.number) for r in records), default=0) + 1
    print(f"decision records ok; next free number in this checkout: {following:04}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
