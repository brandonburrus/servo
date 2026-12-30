from copy import deepcopy
from typing import Any

GONE: Any = object()


def _same(a: Any, b: Any) -> bool:
    if type(a) is not type(b):
        return False
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(_same(a[key], b[key]) for key in a)
    if isinstance(a, list):
        return len(a) == len(b) and all(map(_same, a, b))
    return a is b or a == b


def _by_id(entries: list[dict[str, Any]]) -> dict[Any, Any]:
    return {entry["id"]: entry for entry in entries}


def _both(base: Any, mine: Any, theirs: Any, path: str, conflicts: list[str]) -> Any:
    if _same(mine, theirs) or _same(base, theirs):
        return mine
    if _same(base, mine):
        return theirs
    if mine is GONE or theirs is GONE:
        conflicts.append(path)
        return theirs if mine is GONE else mine
    if isinstance(mine, dict) and isinstance(theirs, dict):
        return _dicts(base if isinstance(base, dict) else {}, mine, theirs, path, conflicts)
    old = [] if base is GONE else base
    if all(isinstance(side, list) for side in (old, mine, theirs)):
        entries = [*old, *mine, *theirs]
        if all(isinstance(entry, str) for entry in entries):
            kept = [e for e in mine if e in theirs or e not in old]
            added = [e for e in theirs if e not in old]
            return list(dict.fromkeys(kept + added))
        if all(isinstance(entry, dict) and "id" in entry for entry in entries):
            sides = (_by_id(old), _by_id(mine), _by_id(theirs))
            return list(_dicts(*sides, path, conflicts).values())
    conflicts.append(path)
    return mine


def _dicts(
    base: dict[Any, Any],
    mine: dict[Any, Any],
    theirs: dict[Any, Any],
    path: str,
    conflicts: list[str],
) -> dict[Any, Any]:
    out = {}
    for key in dict.fromkeys([*mine, *theirs]):
        sides = (side.get(key, GONE) for side in (base, mine, theirs))
        value = _both(*sides, f"{path}/{key}" if path else str(key), conflicts)
        if value is not GONE:
            out[key] = value
    return out


def merge(
    base: dict[str, Any], mine: dict[str, Any], theirs: dict[str, Any]
) -> tuple[dict[str, Any], list[str]]:
    conflicts: list[str] = []
    out = _dicts(base, mine, theirs, "", conflicts)
    return deepcopy(out), sorted(conflicts)
