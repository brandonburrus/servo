#!/usr/bin/env python3
"""Keep the public SDK types open to additive change.

Every ``pub struct`` with a public field and every ``pub enum`` of the published libraries
carries ``#[non_exhaustive]``, so a later field or variant does not break a
plugin built outside the workspace (spec/adr/0052-sdk-contract-shape.md). A
type that is closed on purpose is named in ``ALLOW`` with the reason.

The scan reads source text rather than rustdoc output so it needs no nightly
toolchain. It does not follow re-exports: a ``pub`` item in a private module is
held to the rule too.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

# The libraries that programs outside the workspace build on.
CRATES = ("protocol", "plugin-sdk", "sdk")

ENVELOPE = "a JSON-RPC 2.0 envelope, whose members that specification fixes"
PAIR = "a host and an optional port are the whole of a network rule"
THEME = "a surface draws every member, so a new one must not compile unhandled"
PACKAGE = "a loader handles every form of a part, so a new one must not compile unhandled"

# Keyed by "<path>::<Name>"; an entry that no longer excuses anything fails.
ALLOW: dict[str, str] = {
    "protocol/src/dispatch.rs::Request": ENVELOPE,
    "protocol/src/dispatch.rs::Notification": ENVELOPE,
    "protocol/src/dispatch.rs::Response": ENVELOPE,
    "protocol/src/network.rs::HostPort": PAIR,
    "protocol/src/theme.rs::Role": THEME,
    "plugin-sdk/src/theme.rs::Code": THEME,
    "plugin-sdk/src/theme.rs::Tone": THEME,
    "plugin-sdk/src/theme.rs::Paint": THEME,
    "plugin-sdk/src/theme.rs::Ground": THEME,
    "plugin-sdk/src/packages.rs::PackageText": PACKAGE,
    "plugin-sdk/src/packages.rs::PackageTransport": PACKAGE,
    "plugin-sdk/src/packages.rs::PackageValue": PACKAGE,
    "plugin-sdk/src/packages.rs::PackagePiece": PACKAGE,
    "plugin-sdk/src/packages.rs::PackageEvent": PACKAGE,
    "plugin-sdk/src/packages.rs::PackageDialect": PACKAGE,
    "plugin-sdk/src/packages.rs::PackageProgram": PACKAGE,
}

ITEM = re.compile(r"\bpub\s+(struct|enum)\s+(\$?\w+)")
# Comments, raw strings, strings, then char literals. A lifetime has no closing
# quote, so it matches none of them.
NOISE = re.compile(
    r"//[^\n]*"
    r"|/\*.*?\*/"
    r'|b?r(?P<hashes>#*)".*?"(?P=hashes)'
    r'|b?"(?:\\.|[^"\\])*"'
    r"|b?'(?:\\[^']+|[^'\\\n])'",
    re.DOTALL,
)
TEST_MODULE = re.compile(r"#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{")
PAIRS = {"{": "}", "(": ")", "[": "]"}


def blank(text: str) -> str:
    """Spaces in place of ``text``, so offsets and line numbers survive."""
    return re.sub(r"[^\n]", " ", text)


def closing(code: str, start: int) -> int:
    """The index of the bracket that closes the one at ``start``."""
    opener, closer, depth = code[start], PAIRS[code[start]], 0
    for index in range(start, len(code)):
        if code[index] == opener:
            depth += 1
        elif code[index] == closer:
            depth -= 1
            if depth == 0:
                return index
    return len(code)


def strip(source: str) -> str:
    code = NOISE.sub(lambda match: blank(match.group()), source)
    while found := TEST_MODULE.search(code):
        end = closing(code, found.end() - 1) + 1
        code = code[: found.start()] + blank(code[found.start() : end]) + code[end:]
    return code


def attributes(code: str, start: int) -> list[str]:
    """The attributes stacked directly above the item at ``start``."""
    found = []
    head = code[:start].rstrip()
    while head.endswith("]"):
        depth = 0
        for index in range(len(head) - 1, -1, -1):
            depth += {"]": 1, "[": -1}.get(head[index], 0)
            if depth == 0:
                break
        if not head[:index].endswith("#"):
            break
        found.append(head[index + 1 : -1].strip())
        head = head[: index - 1].rstrip()
    return found


def body(code: str, start: int) -> str:
    """A struct's field list from just past its name, empty for a unit struct."""
    angle = 0
    index = start
    while index < len(code):
        char = code[index]
        if char == "<":
            angle += 1
        elif char == ">" and code[index - 1] != "-":
            angle -= 1
        elif angle == 0 and char == ";":
            return ""
        elif angle == 0 and char == "{":
            return code[index + 1 : closing(code, index)]
        elif angle == 0 and char == "(":
            # A tuple struct's fields, unless this is a bound in a where clause.
            end = closing(code, index)
            if not re.search(r"\bwhere\b|\bFn(Mut|Once)?\s*$", code[start:index]):
                return code[index + 1 : end]
            index = end
        index += 1
    return ""


def has_public_field(fields: str) -> bool:
    depth = 0
    top = []
    for char in fields:
        if char in PAIRS:
            depth += 1
        elif char in PAIRS.values():
            depth -= 1
        # Keep the opener of `pub(crate)` so it is told apart from `pub`.
        top.append(char if depth == 0 or (depth == 1 and char == "(") else " ")
    return re.search(r"\bpub\b(?!\s*\()", "".join(top)) is not None


def offenders(root: Path, allow: dict[str, str]) -> list[str]:
    sources = sorted(path for crate in CRATES for path in (root / crate / "src").rglob("*.rs"))
    if not sources:
        raise SystemExit(
            f"check-sdk-non-exhaustive: no sources under {root} in {', '.join(CRATES)}"
        )
    problems = []
    excused = set()
    for path in sources:
        relative = path.relative_to(root).as_posix()
        code = strip(path.read_text(encoding="utf-8"))
        for item in ITEM.finditer(code):
            kind, name = item.groups()
            if "non_exhaustive" in attributes(code, item.start()):
                continue
            if kind == "struct" and not has_public_field(body(code, item.end())):
                continue
            key = f"{relative}::{name}"
            if key in allow:
                excused.add(key)
                continue
            line = code.count("\n", 0, item.start()) + 1
            what = "has public fields and no" if kind == "struct" else "has no"
            problems.append(f"{relative}:{line}: pub {kind} {name} {what} #[non_exhaustive]")
    problems.extend(
        f"allow list entry {key} excuses nothing; remove it" for key in sorted(set(allow) - excused)
    )
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--root", type=Path, default=Path(__file__).resolve().parents[1], help="workspace root"
    )
    problems = offenders(parser.parse_args(argv).root, ALLOW)
    for problem in problems:
        print(problem)
    if problems:
        print(f"check-sdk-non-exhaustive: {len(problems)} problem(s)", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
