#!/usr/bin/env python3
"""Lint the spec bundle's roadmap structure and Markdown links.

Usage: spec-lint.py [SPEC_DIR]

Checks:
- every M/E/F/S deliverable ID is defined once in each roadmap file
  (`roadmap.py --check` compares them across files);
- a feature or epic checkbox is checked exactly when all its child
  deliverables are checked (milestones track Requires and exit gates
  instead of a parent checkbox);
- relative Markdown links under the spec directory resolve to an existing
  path;
- roadmap lines stay within 1000 characters, so a slice carries an
  outcome and evidence rather than a second copy of its tech spec.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROADMAP_LINE_LIMIT = 1000
BULLET = re.compile(r"^(\s*)- \[([ x])\] \*\*([MEFS]\d+)\b")
LINK = re.compile(r"!?\[[^\]]*\]\(([^)]+)\)")
FENCE = re.compile(r"^\s*(`{3,}|~{3,})")


def strip_fenced_code(text: str) -> list[str]:
    lines: list[str] = []
    fence: str | None = None
    for line in text.splitlines():
        match = FENCE.match(line)
        if match:
            marker = match.group(1)
            if fence is None:
                fence = marker
                lines.append("")
                continue
            if line.strip().startswith(fence):
                fence = None
                lines.append("")
                continue
        lines.append("" if fence is not None else line)
    return lines


def roadmap_items(lines: list[str]) -> list[tuple[int, int, bool, str]]:
    items: list[tuple[int, int, bool, str]] = []
    for number, line in enumerate(lines, 1):
        match = BULLET.match(line)
        if match:
            items.append((number, len(match.group(1)), match.group(2) == "x", match.group(3)))
    return items


def check_roadmap(roadmap: Path) -> list[str]:
    errors: list[str] = []
    text = roadmap.read_text(encoding="utf-8")
    lines = text.splitlines()
    items = roadmap_items(lines)

    seen: dict[str, int] = {}
    for number, _, _, item_id in items:
        if item_id in seen:
            errors.append(
                f"{roadmap}:{number}: duplicate ID {item_id} (first at line {seen[item_id]})"
            )
        else:
            seen[item_id] = number

    for number, indent, checked, item_id in items:
        if item_id[0] not in "EF":
            continue
        children: list[tuple[bool, str]] = []
        cursor = number
        while cursor < len(lines):
            child = BULLET.match(lines[cursor])
            cursor += 1
            if not child:
                continue
            if len(child.group(1)) <= indent:
                break
            children.append((child.group(2) == "x", child.group(3)))
        if not children:
            continue
        all_checked = all(state for state, _ in children)
        if checked and not all_checked:
            unchecked = ", ".join(child_id for state, child_id in children if not state)
            errors.append(
                f"{roadmap}:{number}: {item_id} is checked but children are unchecked: {unchecked}"
            )
        elif not checked and all_checked:
            errors.append(
                f"{roadmap}:{number}: {item_id} is unchecked but all children are checked"
            )

    for number, line in enumerate(lines, 1):
        if len(line) > ROADMAP_LINE_LIMIT:
            errors.append(
                f"{roadmap}:{number}: line is {len(line)} characters (limit {ROADMAP_LINE_LIMIT})"
            )
    return errors


def check_links(spec_dir: Path) -> list[str]:
    errors: list[str] = []
    for path in sorted(spec_dir.rglob("*.md")):
        text = path.read_text(encoding="utf-8")
        for number, line in enumerate(strip_fenced_code(text), 1):
            for match in LINK.finditer(line):
                raw_target = match.group(1).strip()
                if raw_target.startswith("<") and ">" in raw_target:
                    target = raw_target[1 : raw_target.index(">")]
                else:
                    target = raw_target.split()[0]
                if target.startswith(("http://", "https://", "mailto:")) or target.startswith("#"):
                    continue
                target = target.split("#", 1)[0].split("?", 1)[0]
                if not target:
                    continue
                resolved = (path.parent / target).resolve()
                if not resolved.exists():
                    errors.append(f"{path}:{number}: broken link {target}")
    return errors


def main(argv: list[str]) -> int:
    spec_dir = Path(argv[1]) if len(argv) > 1 else Path("spec")
    roadmap = spec_dir / "ROADMAP.md"
    if not roadmap.is_file():
        print(f"error: {roadmap} not found", file=sys.stderr)
        return 1
    errors = [
        error
        for path in (roadmap, *sorted((spec_dir / "roadmap").rglob("*.md")))
        for error in check_roadmap(path)
    ] + check_links(spec_dir)
    for error in errors:
        print(error, file=sys.stderr)
    if errors:
        print(f"{len(errors)} spec lint error(s)", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
