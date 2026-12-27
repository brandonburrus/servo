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
  outcome and evidence rather than a second copy of its tech spec;
- every acceptance criterion in product/requirements.md, and the edge cases of
  each area, has one entry in product/acceptance-tests.md, and every entry names
  tests that exist and are not ignored, or an unfinished feature it waits on.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROADMAP_LINE_LIMIT = 1000
BULLET = re.compile(r"^(\s*)- \[([ x])\] \*\*([MEFS]\d+)\b")
LINK = re.compile(r"!?\[[^\]]*\]\(([^)]+)\)")
FENCE = re.compile(r"^\s*(`{3,}|~{3,})")
ENTRY = re.compile(r'^- "(.+)"$')
CITATION = re.compile(r"^  - `([^`]+)::(\w+)`$")
WAITING = re.compile(r"^  - Waiting on `(F\d+)`")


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


def acceptance_criteria(text: str) -> dict[str, list[str]]:
    """The first line of each criterion by area. An area's edge cases count as one."""
    areas: dict[str, list[str]] = {}
    area = ""
    listing = False
    for line in text.splitlines():
        if line.startswith("## "):
            area = line[3:].strip()
            listing = False
        elif line.startswith("- "):
            listing = line.startswith("- Acceptance criteria:")
            if area and line.startswith("- Edge cases:"):
                areas.setdefault(area, []).append(line[2:])
        elif listing and line.startswith("  - "):
            areas.setdefault(area, []).append(line[4:])
    return areas


def is_live_test(source: str, name: str) -> bool:
    """Whether `source` defines the test `name`, and does not ignore it."""
    lines = source.splitlines()
    definition = re.compile(rf"^\s*(?:(?:pub )?(?:async )?fn|def) {re.escape(name)}\(")
    for number, line in enumerate(lines):
        if not definition.match(line):
            continue
        if line.lstrip().startswith("def "):
            return True
        attributes: list[str] = []
        for above in reversed(lines[:number]):
            if not above.strip() or above.strip() == "}":
                break
            attributes.append(above.strip())
        is_test = any(re.match(r"#\[(?:\w+::)?test\b", above) for above in attributes)
        if is_test and not any(above.startswith("#[ignore") for above in attributes):
            return True
    return False


def check_acceptance(spec_dir: Path, root: Path) -> list[str]:
    requirements = spec_dir / "product" / "requirements.md"
    tests = spec_dir / "product" / "acceptance-tests.md"
    if not requirements.is_file():
        return []
    if not tests.is_file():
        return [f"{tests}: not found"]
    criteria = acceptance_criteria(requirements.read_text(encoding="utf-8"))
    finished = {
        item_id
        for path in sorted((spec_dir / "roadmap").rglob("*.md"))
        for _, _, checked, item_id in roadmap_items(path.read_text(encoding="utf-8").splitlines())
        if checked
    }

    errors: list[str] = []
    entries: list[tuple[int, str, str]] = []
    proven: set[int] = set()
    area = ""
    for number, line in enumerate(tests.read_text(encoding="utf-8").splitlines(), 1):
        if line.startswith("## "):
            area = line[3:].strip()
        elif entry := ENTRY.match(line):
            entries.append((number, area, entry.group(1)))
        elif entries and line.startswith("  - "):
            proven.add(entries[-1][0])
            if citation := CITATION.match(line):
                path, name = citation.groups()
                source = root / path
                if not source.is_file():
                    errors.append(f"{tests}:{number}: no file {path}")
                elif not is_live_test(source.read_text(encoding="utf-8"), name):
                    errors.append(f"{tests}:{number}: no test {name} that runs in {path}")
            elif waiting := WAITING.match(line):
                if waiting.group(1) in finished:
                    errors.append(
                        f"{tests}:{number}: {waiting.group(1)} is delivered, so name its tests"
                    )
            elif not line.startswith("  - Held by "):
                errors.append(f"{tests}:{number}: expected a test, `Waiting on`, or `Held by`")

    for number, area, opening in entries:
        matches = [text for text in criteria.get(area, []) if text.startswith(opening)]
        if len(matches) != 1:
            errors.append(f'{tests}:{number}: "{opening}" opens {len(matches)} criteria of {area}')
        if number not in proven:
            errors.append(f'{tests}:{number}: "{opening}" names no test')
    for area, texts in criteria.items():
        openings = [opening for _, of, opening in entries if of == area]
        for text in texts:
            count = sum(text.startswith(opening) for opening in openings)
            if count != 1:
                errors.append(f'{tests}: {count} entries in {area} for "{text[:60]}"')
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
    ]
    errors += check_links(spec_dir) + check_acceptance(spec_dir, spec_dir.resolve().parent)
    for error in errors:
        print(error, file=sys.stderr)
    if errors:
        print(f"{len(errors)} spec lint error(s)", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
