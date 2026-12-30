import re
from typing import Any

TOKEN = re.compile(
    r"(?P<double>\{\{|\}\})"
    r"|(?P<line>(?<![^\n])[ \t]*\{[#^/][^{}\n]+\}[ \t]*(?:\n|\Z))"
    r"|\{(?P<tag>[^{}\n]+)\}|(?P<bad>[{}])"
)
NOTHING = object()


def _look(name: str, scopes: list[Any]) -> Any:
    if name == ".":
        return scopes[-1]
    first, *rest = name.split(".")
    here = next((s[first] for s in reversed(scopes) if isinstance(s, dict) and first in s), NOTHING)
    for part in rest:
        here = here.get(part, NOTHING) if isinstance(here, dict) else NOTHING
    return here


def _text(value: Any) -> str:
    if value is NOTHING or value is None:
        return ""
    if isinstance(value, bool):
        return "yes" if value else "no"
    if isinstance(value, float) and value.is_integer():
        return str(int(value))
    return str(value)


def _filter(text: str, name: str) -> str:
    word, _, rest = name.strip().partition(" ")
    if word in ("upper", "lower") and not rest:
        return getattr(text, word)()
    if word == "trim" and not rest:
        return text.strip()
    if word == "pad" and rest.strip().isdigit():
        return text.ljust(int(rest))
    if word == "or":
        return text or rest.strip()
    raise ValueError(f"no filter {name}")


def _out(value: Any) -> bool:
    return value is NOTHING or value is None or value is False or value in ("", [], {})


def _parse(text: str) -> list[Any]:
    top: list[Any] = []
    stack: list[tuple[str, list[Any]]] = [("", top)]
    at = 0
    for token in TOKEN.finditer(text):
        here = stack[-1][1]
        here.append(text[at : token.start()])
        at = token.end()
        if token["bad"]:
            raise ValueError("a single brace")
        if token["double"]:
            here.append(token["double"][0])
            continue
        tag = (token["tag"] or token["line"].strip()[1:-1]).strip()
        if tag[0] in "#^":
            name, inner = tag[1:].strip(), []
            here.append((tag[0], name, inner))
            stack.append((name, inner))
        elif tag[0] == "/":
            if len(stack) == 1 or stack.pop()[0] != tag[1:].strip():
                raise ValueError(f"{tag} closes nothing")
        else:
            here.append(("=", *tag.split("|")))
    if len(stack) > 1:
        raise ValueError(f"{stack[-1][0]} is not closed")
    top.append(text[at:])
    return top


def _write(parts: list[Any], scopes: list[Any]) -> str:
    out = []
    for part in parts:
        if isinstance(part, str):
            out.append(part)
            continue
        kind, name, *rest = part
        value = _look(name.strip(), scopes)
        if kind == "=":
            text = _text(value)
            for one in rest:
                text = _filter(text, one)
            out.append(text)
        elif kind == "^":
            out.append(_write(rest[0], scopes) if _out(value) else "")
        elif not _out(value):
            entries = value if isinstance(value, list) else [value]
            out.extend(_write(rest[0], [*scopes, entry]) for entry in entries)
    return "".join(out)


def render(text: str, values: dict[str, Any]) -> str:
    return _write(_parse(text), [values])
