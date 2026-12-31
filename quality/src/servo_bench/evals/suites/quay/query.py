import re
from typing import Any

VALUE = r'"(?:[^"\\]|\\["\\])*"|[^\s()",]+'
TERM = re.compile(
    rf"\s*(?:(?P<bracket>[()])"
    rf"|(?P<field>[\w.-]+)(?P<op>>=|<=|>|<|:)(?P<values>(?:{VALUE})(?:,(?:{VALUE}))*)?(?=[\s()]|$)"
    rf'|(?P<text>"(?:[^"\\]|\\["\\])*"|[^\s()":<>,]+)(?=[\s()]|$))'
)
Token = tuple[str, Any]


def _plain(value: str) -> tuple[str, bool]:
    """The text of a value, and whether it was in quotes."""
    if value.startswith('"'):
        return re.sub(r"\\(.)", r"\1", value[1:-1]), True
    return value, False


def _tokens(query: str) -> list[Token]:
    out: list[Token] = []
    at = 0
    query = query.rstrip()
    while at < len(query):
        found = TERM.match(query, at)
        if not found:
            raise ValueError(query[at:])
        at = found.end()
        if found["bracket"]:
            out.append((found["bracket"], None))
        elif found["text"]:
            text, quoted = _plain(found["text"])
            if not quoted and text.lower() in ("and", "or", "not"):
                out.append((text.lower(), None))
            else:
                out.append(("text", text.lower()))
        else:
            values = [_plain(value) for value in re.findall(VALUE, found["values"] or "")]
            if found["op"] != ":" and len(values) != 1:
                raise ValueError(found[0])
            out.append(("term", (found["field"], found["op"], values)))
    return out


def _number(value: Any) -> float | None:
    if isinstance(value, bool):
        return None
    try:
        return float(value)
    except (TypeError, ValueError):
        return None


def _is(value: Any, op: str, wanted: tuple[str, bool]) -> bool:
    text, quoted = str(value).lower(), wanted[1]
    asked = wanted[0].lower()
    if op == ":":
        if asked.endswith("*") and not quoted:
            return text.startswith(asked[:-1])
        return text == asked
    a, b = _number(value), _number(wanted[0])
    left, right = (text, asked) if a is None or b is None else (a, b)
    return {">": left > right, "<": left < right, ">=": left >= right, "<=": left <= right}[op]


def _term(field: str, op: str, values: list[tuple[str, bool]], record: Any) -> bool:
    here = record
    for part in field.split("."):
        here = here.get(part) if isinstance(here, dict) else None
    if not values:
        return here is None or here in ("", [])
    if here is None:
        return False
    entries = here if isinstance(here, list) else [here]
    return any(_is(entry, op, value) for entry in entries for value in values if entry is not None)


def _text(text: str, record: dict[str, Any]) -> bool:
    values = [
        e for value in record.values() for e in (value if isinstance(value, list) else [value])
    ]
    return any(text in value.lower() for value in values if isinstance(value, str))


class _Reader:
    def __init__(self, tokens: list[Token], record: dict[str, Any]) -> None:
        self.tokens = tokens
        self.record = record

    def next(self) -> str:
        return self.tokens[0][0] if self.tokens else ""

    def either(self) -> bool:
        value = self.both()
        while self.next() == "or":
            self.tokens.pop(0)
            value = self.both() or value
        return value

    def both(self) -> bool:
        value = self.one()
        while self.next() not in ("", "or", ")"):
            if self.next() == "and":
                self.tokens.pop(0)
            value = self.one() and value
        return value

    def one(self) -> bool:
        if not self.tokens:
            raise ValueError("something is missing at the end")
        kind, given = self.tokens.pop(0)
        if kind == "not":
            return not self.one()
        if kind == "text":
            return _text(given, self.record)
        if kind == "term":
            return _term(*given, self.record)
        if kind != "(":
            raise ValueError(kind)
        value = self.either()
        if not self.tokens or self.tokens.pop(0)[0] != ")":
            raise ValueError("a bracket is not closed")
        return value


def matches(query: str, record: dict[str, Any]) -> bool:
    reader = _Reader(_tokens(query), record)
    if not reader.tokens:
        return True
    value = reader.either()
    if reader.tokens:
        raise ValueError(query)
    return value
