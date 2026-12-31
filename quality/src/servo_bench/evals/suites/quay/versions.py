import re
from collections.abc import Callable
from typing import Any

NUMBER = r"(?:0|[1-9]\d*)"
OFFERED = re.compile(rf"({NUMBER})\.({NUMBER})\.({NUMBER})(?:-([\w.-]+))?(?:\+([\w.-]+))?(!)?")
WANTED = re.compile(
    rf"(>=|<=|>|<|~|\^|)({NUMBER})(?:\.({NUMBER}|x)(?:\.({NUMBER}|x))?)?"
    r"(?:-([\w.-]+))?(?:\+[\w.-]+)?"
)
Key = tuple[Any, ...]


def _key(numbers: tuple[int, ...], preview: str | None) -> Key:
    if preview is None:
        return (*numbers, 1)
    parts = tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in preview.split("."))
    return (*numbers, 0, parts)


def _condition(text: str) -> tuple[Callable[[Key], bool], tuple[int, ...] | None, bool]:
    """What it lets in, the numbers whose previews it names, and whether it is one version."""
    if text == "*":
        return (lambda key: True), None, False
    found = WANTED.fullmatch(text)
    if not found:
        raise ValueError(text)
    op, *given, preview = found.groups()
    numbers = [int(n) for n in given if n not in (None, "x")]
    if (op and "x" in given) or (preview and len(numbers) < 3):
        raise ValueError(text)
    if given[1] == "x" and given[2] not in (None, "x"):
        raise ValueError(text)
    whole = (*numbers, 0, 0)[:3]
    low = _key(whole, preview)
    named = whole if preview else None
    if op in (">", ">=", "<", "<="):
        compare = {
            ">": lambda key: key > low,
            ">=": lambda key: key >= low,
            "<": lambda key: key < low,
            "<=": lambda key: key <= low,
        }
        return compare[op], named, False
    if op == "" and len(numbers) == 3:
        return (lambda key: key == low), named, True
    if op == "~":
        hold = min(2, len(numbers))
    elif op == "^":
        hold = next((at for at, n in enumerate(numbers, 1) if n), len(numbers))
    else:
        hold = len(numbers)
    same = whole[:hold]
    if op == "":
        return (lambda key: key[:hold] == same), None, False
    return (lambda key: key >= low and key[:hold] == same), named, False


def best(wanted: str, offered: list[str]) -> str | None:
    groups = [[_condition(text) for text in group.split()] for group in wanted.split("||")]
    if not all(groups):
        raise ValueError(wanted)
    highest: tuple[Key, str] | None = None
    for text in offered:
        found = OFFERED.fullmatch(text)
        if not found:
            raise ValueError(text)
        numbers = tuple(int(n) for n in found.groups()[:3])
        key = _key(numbers, found[4])
        for group in groups:
            if (
                all(lets(key) for lets, _, _ in group)
                and (found[4] is None or any(named == numbers for _, named, _ in group))
                and (not found[6] or any(exact for _, _, exact in group))
            ):
                if highest is None or key >= highest[0]:
                    highest = (key, text)
                break
    return highest[1] if highest else None
