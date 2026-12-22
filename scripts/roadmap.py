"""Generate the tables in spec/ROADMAP.md from the files under spec/roadmap/.

Usage: roadmap.py [--check] [SPEC_DIR]

``ROADMAP.md`` is the index an agent reads first; the feature text lives in
``roadmap/open/`` and ``roadmap/delivered/``, one file per epic, and the
milestones in ``roadmap/milestones.md``. The index repeats names, milestones,
priorities, and dependencies, so it is written by this script rather than by
hand. ``--check`` writes nothing and fails when the tables are stale.

Both modes also refuse a roadmap that would mislead the reader of one file:
- an M, F, or S ID that is defined twice, in any two files;
- a checked feature in ``open/``, or anything unchecked in ``delivered/``;
- a feature line the index cannot read;
- a relative link that does not resolve.
"""

from __future__ import annotations

import re
import sys
from dataclasses import dataclass
from pathlib import Path

ITEM = re.compile(r"^\s*- \[([ x])\] \*\*([MFS])(\d+)\b")
FEATURE = re.compile(r"^- \[([ x])\] \*\*(F\d+) — (.+?)\*\*(.*)$")
MILESTONE = re.compile(
    r"^- \[([ x])\] \*\*(M\d+) — (.+?)\.\*\*.*?\*\*Requires:\*\* (.*)$"
)
EPIC = re.compile(r"^# (E\d+) — (.+): (?:open|delivered)$", re.MULTILINE)
AFTER = re.compile(r"after (`[FS]\d+`(?:, `[FS]\d+`)*)")
LINK = re.compile(r"\]\(([^)\s]+)\)")
NO_PRIORITY = 9


@dataclass(frozen=True)
class Feature:
    id: str
    name: str
    done: bool
    milestone: str
    priority: int
    after: str
    path: Path


def parse_feature(line: str, path: Path) -> Feature | None:
    match = FEATURE.match(line)
    if not match:
        return None
    box, item_id, name, rest = match.groups()
    milestone = re.search(r"\((M\d+)\)", rest)
    priority = re.search(r"\(P([1-5])\)", rest)
    after = AFTER.search(rest)
    return Feature(
        id=item_id,
        name=name,
        done=box == "x",
        milestone=milestone[1] if milestone else "",
        priority=int(priority[1]) if priority else NO_PRIORITY,
        after=after[1] if after else "",
        path=path,
    )


def epic_files(spec_dir: Path) -> list[Path]:
    return [
        path
        for state in ("open", "delivered")
        for path in sorted((spec_dir / "roadmap" / state).glob("*.md"))
    ]


def load_features(spec_dir: Path) -> list[Feature]:
    found = []
    for path in epic_files(spec_dir):
        for line in path.read_text(encoding="utf-8").splitlines():
            if feature := parse_feature(line, path.relative_to(spec_dir)):
                found.append(feature)
    return found


def problems(spec_dir: Path) -> list[str]:
    errors: list[str] = []
    seen: dict[str, str] = {}
    milestones = spec_dir / "roadmap" / "milestones.md"
    for path in [milestones, *epic_files(spec_dir)]:
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            where = f"{path.relative_to(spec_dir)}:{number}"
            for target in LINK.findall(line):
                target = target.split("#", 1)[0]
                if (
                    target
                    and "://" not in target
                    and not (path.parent / target).exists()
                ):
                    errors.append(f"{where}: broken link {target}")
            item = ITEM.match(line)
            if not item:
                continue
            box, kind, digits = item.groups()
            item_id = kind + digits
            if item_id in seen:
                errors.append(
                    f"{where}: {item_id} is already defined at {seen[item_id]}"
                )
            seen.setdefault(item_id, where)
            state = path.parent.name
            if state == "delivered" and box != "x":
                errors.append(f"{where}: {item_id} is unchecked in delivered/")
            if kind == "F" and state == "open" and box == "x":
                errors.append(f"{where}: {item_id} is complete; move it to delivered/")
            if kind == "F" and not FEATURE.match(line):
                errors.append(
                    f"{where}: {item_id} is not written as '- [ ] **F1 — Name**'"
                )
            if kind == "M" and not MILESTONE.match(line):
                errors.append(
                    f"{where}: {item_id} has no '**Requires:**' list on its line"
                )
    return errors


def table(header: str, rows: list[str]) -> str:
    rule = "|" + "---|" * (header.count("|") - 1)
    return "\n".join([header, rule, *rows])


def milestone_table(spec_dir: Path, features: list[Feature]) -> str:
    unfinished = {feature.id for feature in features if not feature.done}
    rows = []
    text = (spec_dir / "roadmap" / "milestones.md").read_text(encoding="utf-8")
    for line in text.splitlines():
        if not (match := MILESTONE.match(line)):
            continue
        box, item_id, name, requires = match.groups()
        waiting = [
            f"`{f}`" for f in re.findall(r"`(F\d+)`", requires) if f in unfinished
        ]
        status = "delivered" if box == "x" else "open"
        rows.append(
            f"| {item_id} | {name} | {status} | {', '.join(waiting) or 'none'} |"
        )
    return table("| ID | Milestone | Status | Required features still open |", rows)


def milestone_order(spec_dir: Path) -> dict[str, int]:
    """Rank milestones by where they appear, because their IDs do not follow the plan."""
    text = (spec_dir / "roadmap" / "milestones.md").read_text(encoding="utf-8")
    matches = (MILESTONE.match(line) for line in text.splitlines())
    return {match[2]: rank for rank, match in enumerate(filter(None, matches))}


def open_table(spec_dir: Path, features: list[Feature]) -> str:
    rank = milestone_order(spec_dir)
    waiting = [feature for feature in features if not feature.done]
    waiting.sort(
        key=lambda f: (f.priority, rank.get(f.milestone, len(rank)), int(f.id[1:]))
    )
    rows = []
    for feature in waiting:
        priority = "" if feature.priority == NO_PRIORITY else f"P{feature.priority}"
        rows.append(
            f"| [{feature.id}]({feature.path.as_posix()}) | {feature.name} | {priority} "
            f"| {feature.milestone} | {feature.after} |"
        )
    return table("| ID | Feature | Priority | Milestone | After |", rows)


def epic_table(spec_dir: Path, features: list[Feature]) -> str:
    epics: dict[str, dict[str, str]] = {}
    names: dict[str, str] = {}
    for path in epic_files(spec_dir):
        match = EPIC.search(path.read_text(encoding="utf-8"))
        if not match:
            raise SystemExit(
                f"roadmap: {path} has no '# E1 — Name: {path.parent.name}' heading"
            )
        names[match[1]] = match[2]
        relative = path.relative_to(spec_dir)
        count = sum(feature.path == relative for feature in features)
        cell = f"[{count}]({relative.as_posix()})"
        epics.setdefault(match[1], {})[path.parent.name] = cell
    rows = [
        f"| {epic} | {names[epic]} | {cells.get('open', '0')} | {cells.get('delivered', '0')} |"
        for epic, cells in sorted(epics.items(), key=lambda item: int(item[0][1:]))
    ]
    return table("| ID | Epic | Open features | Delivered features |", rows)


def render(spec_dir: Path, text: str) -> str:
    """Return the index text with each generated block replaced."""
    features = load_features(spec_dir)
    blocks = {
        "milestones": milestone_table(spec_dir, features),
        "open": open_table(spec_dir, features),
        "epics": epic_table(spec_dir, features),
    }
    for name, body in blocks.items():
        start, end = f"<!-- generated:{name} -->", f"<!-- /generated:{name} -->"
        before, found_start, rest = text.partition(start)
        _, found_end, after = rest.partition(end)
        if not (found_start and found_end):
            raise SystemExit(f"roadmap: ROADMAP.md has no {start} block")
        text = f"{before}{start}\n{body}\n{end}{after}"
    return text


def next_ids(spec_dir: Path) -> str:
    highest = {"F": 0, "S": 0}
    for path in epic_files(spec_dir):
        for line in path.read_text(encoding="utf-8").splitlines():
            if (item := ITEM.match(line)) and item[2] in highest:
                highest[item[2]] = max(highest[item[2]], int(item[3]))
    return ", ".join(f"{kind}{number + 1}" for kind, number in highest.items())


def main(argv: list[str]) -> int:
    check = "--check" in argv
    rest = [arg for arg in argv if arg != "--check"]
    spec_dir = Path(rest[0]) if rest else Path("spec")
    index = spec_dir / "ROADMAP.md"

    if errors := problems(spec_dir):
        print("\n".join(errors), file=sys.stderr)
        return 1
    current = index.read_text(encoding="utf-8")
    updated = render(spec_dir, current)
    if check and updated != current:
        print(f"{index} is stale; run `task spec:roadmap`", file=sys.stderr)
        return 1
    if not check:
        index.write_text(updated, encoding="utf-8")
    print(f"roadmap ok; next free IDs in this checkout: {next_ids(spec_dir)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
