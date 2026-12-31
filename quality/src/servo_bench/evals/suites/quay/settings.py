import re
from typing import Any

SECTION = re.compile(r"\[\s*([^\[\]:]+?)\s*(?::\s*([^\[\]:]+?)\s*)?\]")
SETTING = re.compile(r"([^=+\[\]]+?)\s*(\+?=)\s*(.*)", re.DOTALL)
PIECE = re.compile(r'"((?:[^"\\]|\\.)*)"|([^",]+)|(,)', re.DOTALL)


def _without_comment(line: str) -> str:
    quoted = False
    for at, char in enumerate(line):
        if char == '"' and (at == 0 or line[at - 1] != "\\"):
            quoted = not quoted
        if char == "#" and not quoted and (at == 0 or line[at - 1] in " \t"):
            return line[:at]
    return line


def _written(value: Any) -> str:
    if isinstance(value, bool):
        return "yes" if value else "no"
    return "" if value is None else str(value)


def _single(text: str, names: dict[str, Any]) -> Any:
    def look(found: re.Match[str]) -> Any:
        if found[1] not in names:
            raise ValueError(f"no {found[0]}")
        return names[found[1]]

    if whole := re.fullmatch(r"\$(\w+)", text):
        value = look(whole)
        return list(value) if isinstance(value, list) else value
    if not text:
        return None
    if text.lower() in ("yes", "no"):
        return text.lower() == "yes"
    if re.fullmatch(r"-?\d+", text):
        return int(text)
    if re.fullmatch(r"-?\d+\.\d+", text):
        return float(text)
    return re.sub(r"\$(\w+)", lambda found: _written(look(found)), text)


def _value(text: str, names: dict[str, Any]) -> Any:
    entries: list[list[tuple[bool, str]]] = [[]]
    at = 0
    while at < len(text):
        found = PIECE.match(text, at)
        if not found:
            raise ValueError(f"a quote is not closed: {text}")
        at = found.end()
        if found[3]:
            entries.append([])
        elif found[1] is not None:
            entries[-1].append((True, found[1].replace('\\"', '"')))
        elif found[2].strip():
            entries[-1].append((False, found[2].strip()))
    values = []
    for entry in entries:
        if len(entry) > 1:
            raise ValueError(f"quotes in the middle: {text}")
        quoted, piece = entry[0] if entry else (False, "")
        values.append(piece if quoted else _single(piece, names))
    if len(entries) == 1:
        return values[0]
    return values if entries[-1] else values[:-1]


def _as_list(value: Any) -> list[Any]:
    if value is None:
        return []
    return list(value) if isinstance(value, list) else [value]


def _lines(text: str) -> list[str]:
    """The lines with those that go on with them."""
    out: list[str] = []
    for raw in text.split("\n"):
        line = _without_comment(raw).rstrip()
        if not line.strip():
            continue
        if line[0] not in " \t":
            out.append(line)
        elif not out or out[-1].startswith("["):
            raise ValueError(f"nothing to go on with: {line}")
        else:
            out[-1] = f"{out[-1]} {line.strip()}"
    return out


def read(text: str) -> dict[str, dict[str, Any]]:
    out: dict[str, dict[str, Any]] = {}
    here: dict[str, Any] = {}
    top = here
    written: set[str] = set()
    for line in _lines(text):
        if found := SECTION.fullmatch(line):
            name, parent = found[1], found[2]
            if name in out or (parent is not None and parent not in out):
                raise ValueError(line)
            taken = out[parent] if parent else {}
            here = {k: list(v) if isinstance(v, list) else v for k, v in taken.items()}
            out[name] = here
            written = set()
            continue
        found = SETTING.fullmatch(line)
        if not found:
            raise ValueError(line)
        key, how, given = found.groups()
        value = _value(given, top | here)
        if how == "+=":
            here[key] = _as_list(here.get(key)) + _as_list(value)
        elif key in written:
            raise ValueError(f"{key} is there twice")
        else:
            here[key] = value
            written.add(key)
        if here is top:
            out[""] = top
    return out
