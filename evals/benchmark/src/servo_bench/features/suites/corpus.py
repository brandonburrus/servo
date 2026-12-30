"""A small library with planted bugs, for work that is wide: twelve modules, none about another.

Every function says in its docstring what it does. A planted bug makes one of them do something
else. The tests that show each bug stay here, where no model sees them.
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

from servo_bench.features.model import write_files

PACKAGE = "ledgerkit"


@dataclass(frozen=True)
class Bug:
    module: str
    function: str
    right: str
    wrong: str
    # An expression that is true only without the bug.
    shows: str


MODULES: dict[str, str] = {
    "money": '''"""Amounts in cents."""


def split_evenly(cents: int, people: int) -> list[int]:
    """Split an amount. The shares add up to it, and the first ones get the odd cents."""
    share, left = divmod(cents, people)
    return [share + 1 if i < left else share for i in range(people)]


def parse(text: str) -> int:
    """Cents of an amount such as "12.30", "12.3", "12", or "-0.50"."""
    negative = text.startswith("-")
    whole, _, part = text.lstrip("-").partition(".")
    cents = int(whole) * 100 + int(part.ljust(2, "0") or 0)
    return -cents if negative else cents


def with_fee(cents: int, basis_points: int, least: int) -> int:
    """Add a fee, rounded up to a cent, of at least `least` cents."""
    fee = -(-cents * basis_points // 10_000)
    return cents + max(fee, least)
''',
    "calendar": '''"""Days and periods."""

from datetime import date, timedelta


def month_end(day: date) -> date:
    """The last day of the month that `day` is in."""
    first_of_next = (day.replace(day=1) + timedelta(days=32)).replace(day=1)
    return first_of_next - timedelta(days=1)


def business_days(start: date, end: date) -> int:
    """How many days from Monday to Friday there are from `start` to `end`, both included."""
    days = (end - start).days + 1
    return sum((start + timedelta(days=i)).weekday() < 5 for i in range(days))


def overlaps(a: tuple[date, date], b: tuple[date, date]) -> bool:
    """Whether two periods share a day. Both ends belong to a period."""
    return a[0] <= b[1] and b[0] <= a[1]
''',
    "cache": '''"""A cache that forgets."""

from collections import OrderedDict


class Cache:
    """Keeps the `size` entries that were used last. Reading an entry is a use."""

    def __init__(self, size: int, max_age: float) -> None:
        self.size = size
        self.max_age = max_age
        self._kept: OrderedDict[str, tuple[float, object]] = OrderedDict()

    def put(self, key: str, value: object, now: float) -> None:
        """Keep a value from `now` on, in place of an older one."""
        self._kept[key] = (now, value)
        self._kept.move_to_end(key)
        while len(self._kept) > self.size:
            self._kept.popitem(last=False)

    def get(self, key: str, now: float) -> object | None:
        """The value, or None when it is older than `max_age`. Exactly `max_age` is still good."""
        found = self._kept.get(key)
        if found is None:
            return None
        if now - found[0] > self.max_age:
            del self._kept[key]
            return None
        self._kept.move_to_end(key)
        return found[1]
''',
    "retry": '''"""When to try again."""


def delay(attempt: int, base: float, most: float) -> float:
    """Seconds before try `attempt`. The first retry is attempt 1 and waits `base`; each
    later one waits twice as long, up to `most`."""
    return min(base * 2 ** (attempt - 1), most)


def should_retry(status: int, method: str) -> bool:
    """Whether to repeat a request: 429 always, 5xx only for GET, PUT, and DELETE."""
    if status == 429:
        return True
    return 500 <= status < 600 and method.upper() in {"GET", "PUT", "DELETE"}


def parse_retry_after(value: str) -> float | None:
    """Seconds from a header. None when it is not a number or is negative."""
    try:
        seconds = float(value)
    except ValueError:
        return None
    return seconds if seconds >= 0 else None
''',
    "tables": '''"""Text tables."""


def widths(rows: list[list[str]]) -> list[int]:
    """The width of each column: that of its longest cell. Rows can be of different lengths."""
    count = max((len(row) for row in rows), default=0)
    return [max(len(row[i]) for row in rows if i < len(row)) for i in range(count)]


def shorten(text: str, width: int) -> str:
    """Cut a text to `width` characters, the last one an ellipsis when it was cut."""
    if len(text) <= width:
        return text
    return text[: width - 1] + "\\u2026"


def sort_rows(rows: list[dict], key: str) -> list[dict]:
    """Rows from high to low by `key`. Rows without it come last, in the order they had."""
    having = [row for row in rows if row.get(key) is not None]
    without = [row for row in rows if row.get(key) is None]
    return sorted(having, key=lambda row: row[key], reverse=True) + without
''',
    "search": '''"""Finding things in sorted lists."""


def first_at_least(values: list[int], wanted: int) -> int:
    """The index of the first value that is `wanted` or more, or the length when none is."""
    low, high = 0, len(values)
    while low < high:
        middle = (low + high) // 2
        if values[middle] < wanted:
            low = middle + 1
        else:
            high = middle
    return low


def merge(a: list[int], b: list[int]) -> list[int]:
    """Two sorted lists as one sorted list, with equal values kept from both."""
    out, i, j = [], 0, 0
    while i < len(a) and j < len(b):
        if a[i] <= b[j]:
            out.append(a[i])
            i += 1
        else:
            out.append(b[j])
            j += 1
    return out + a[i:] + b[j:]


def page(items: list, number: int, size: int) -> list:
    """The items on a page. Pages are counted from 1."""
    start = (number - 1) * size
    return items[start : start + size]
''',
    "permissions": '''"""Who may do what."""

RANKS = {"viewer": 0, "editor": 1, "owner": 2}


def may_change(role: str, locked: bool) -> bool:
    """Editors and owners may change a document. A locked one only owners."""
    if locked:
        return role == "owner"
    return RANKS.get(role, -1) >= RANKS["editor"]


def effective(roles: list[str]) -> str | None:
    """The highest of several roles, or None without a known one."""
    known = [role for role in roles if role in RANKS]
    return max(known, key=RANKS.__getitem__, default=None)


def path_allowed(path: str, root: str) -> bool:
    """Whether `path` is `root` or inside it. `/data-old` is not inside `/data`."""
    root = root.rstrip("/")
    return path == root or path.startswith(root + "/")
''',
    "counters": '''"""Counting events."""

from collections import Counter, deque


class Window:
    """Counts events of the last `seconds`. One that is exactly that old no longer counts."""

    def __init__(self, seconds: float) -> None:
        self.seconds = seconds
        self._times: deque[float] = deque()

    def add(self, now: float) -> int:
        """Count an event and give back how many there are in the window."""
        self._times.append(now)
        while self._times and now - self._times[0] >= self.seconds:
            self._times.popleft()
        return len(self._times)


def top(words: list[str], count: int) -> list[str]:
    """The most frequent words. Of words that are equally frequent, the alphabet decides."""
    counted = Counter(words)
    return sorted(counted, key=lambda word: (-counted[word], word))[:count]


def percent(part: int, whole: int) -> int:
    """A share as a whole percentage, rounded down. Nothing out of nothing is 0."""
    return part * 100 // whole if whole else 0
''',
    "text": '''"""Names and slugs."""

import re


def slug(title: str) -> str:
    """Lower case, with every run of other characters than a-z and 0-9 as one dash, and none
    at the ends."""
    return re.sub(r"[^a-z0-9]+", "-", title.lower()).strip("-")


def unique(name: str, taken: set[str]) -> str:
    """The name, or with -2, -3, and so on when it is taken."""
    if name not in taken:
        return name
    number = 2
    while f"{name}-{number}" in taken:
        number += 1
    return f"{name}-{number}"


def initials(name: str) -> str:
    """The first letters of the first and last word, in capitals. One word gives one letter."""
    words = name.split()
    if not words:
        return ""
    letters = words[0][0] if len(words) == 1 else words[0][0] + words[-1][0]
    return letters.upper()
''',
    "config": '''"""Settings in layers."""


def merge(base: dict, over: dict) -> dict:
    """`over` on top of `base`. Objects are merged at every depth, and None removes a key.
    Neither argument is changed."""
    out = dict(base)
    for key, value in over.items():
        if value is None:
            out.pop(key, None)
        elif isinstance(value, dict) and isinstance(out.get(key), dict):
            out[key] = merge(out[key], value)
        else:
            out[key] = value
    return out


def parse_bool(text: str) -> bool:
    """True for "1", "true", "yes", and "on" in any case. Everything else is False."""
    return text.strip().lower() in {"1", "true", "yes", "on"}


def lookup(settings: dict, path: str, default: object = None) -> object:
    """A value by a path such as "tui.theme". A value that is there wins, even when it is
    false or empty."""
    here: object = settings
    for part in path.split("."):
        if not isinstance(here, dict) or part not in here:
            return default
        here = here[part]
    return here
''',
    "graph": '''"""Things that depend on each other."""


def order(needs: dict[str, list[str]]) -> list[str]:
    """Names so that each comes after what it needs. Raises ValueError for a circle."""
    out: list[str] = []
    state: dict[str, int] = {}

    def visit(name: str) -> None:
        if state.get(name) == 2:
            return
        if state.get(name) == 1:
            raise ValueError(f"{name} needs itself")
        state[name] = 1
        for other in needs.get(name, []):
            visit(other)
        state[name] = 2
        out.append(name)

    for name in needs:
        visit(name)
    return out


def reachable(links: dict[str, list[str]], start: str) -> set[str]:
    """Everything that `start` leads to, directly or not. `start` itself only when a link
    leads back to it."""
    seen: set[str] = set()
    waiting = list(links.get(start, []))
    while waiting:
        name = waiting.pop()
        if name not in seen:
            seen.add(name)
            waiting.extend(links.get(name, []))
    return seen
''',
    "ledger": '''"""Accounts and entries."""


def balance(entries: list[dict]) -> int:
    """Credits less debits. Entries that are void do not count."""
    total = 0
    for entry in entries:
        if entry.get("void"):
            continue
        sign = 1 if entry["kind"] == "credit" else -1
        total += sign * entry["cents"]
    return total


def running(cents: list[int], start: int = 0) -> list[int]:
    """The balance after each entry."""
    out = []
    for value in cents:
        start += value
        out.append(start)
    return out


def match(payments: list[dict], invoices: list[dict]) -> dict[str, str]:
    """Which invoice each payment pays: the oldest open one of the same customer and amount.
    An invoice is paid once. Invoices are given from old to new."""
    paid: set[str] = set()
    out: dict[str, str] = {}
    for payment in payments:
        for invoice in invoices:
            same = (invoice["customer"], invoice["cents"]) == (
                payment["customer"],
                payment["cents"],
            )
            if same and invoice["id"] not in paid:
                paid.add(invoice["id"])
                out[payment["id"]] = invoice["id"]
                break
    return out
''',
}

BUGS: tuple[Bug, ...] = (
    Bug("money", "parse", 'part.ljust(2, "0") or 0', "part or 0", 'parse("12.3") == 1230'),
    Bug(
        "money",
        "with_fee",
        "fee = -(-cents * basis_points // 10_000)",
        "fee = cents * basis_points // 10_000",
        "with_fee(1001, 100, 0) == 1012",
    ),
    Bug(
        "calendar",
        "business_days",
        "days = (end - start).days + 1",
        "days = (end - start).days",
        "business_days(date(2026, 1, 5), date(2026, 1, 9)) == 5",
    ),
    Bug(
        "calendar",
        "month_end",
        "timedelta(days=32)",
        "timedelta(days=30)",
        "month_end(date(2026, 1, 31)) == date(2026, 1, 31)"
        " and month_end(date(2026, 3, 9)) == date(2026, 3, 31)",
    ),
    Bug(
        "cache",
        "get",
        "now - found[0] > self.max_age",
        "now - found[0] >= self.max_age",
        "(lambda c: (c.put('a', 1, 0), c.get('a', 5))[1])(Cache(2, 5)) == 1",
    ),
    Bug(
        "cache",
        "get",
        "        self._kept.move_to_end(key)\n        return found[1]",
        "        return found[1]",
        "(lambda c: (c.put('a', 1, 0), c.put('b', 2, 0), c.get('a', 0), c.put('c', 3, 0),"
        " c.get('a', 0))[-1])(Cache(2, 5)) == 1",
    ),
    Bug(
        "retry",
        "delay",
        "base * 2 ** (attempt - 1)",
        "base * 2**attempt",
        "delay(1, 0.5, 60) == 0.5",
    ),
    Bug(
        "tables",
        "shorten",
        "text[: width - 1]",
        "text[:width]",
        'len(shorten("abcdefgh", 4)) == 4',
    ),
    Bug(
        "search",
        "page",
        "(number - 1) * size",
        "number * size",
        "page([1, 2, 3, 4], 1, 2) == [1, 2]",
    ),
    Bug(
        "permissions",
        "path_allowed",
        'path.startswith(root + "/")',
        "path.startswith(root)",
        'not path_allowed("/data-old/x", "/data")',
    ),
    Bug(
        "counters",
        "top",
        "(-counted[word], word)",
        "-counted[word]",
        'top(["b", "a", "c", "c"], 2) == ["c", "a"]',
    ),
    Bug(
        "config",
        "lookup",
        "        here = here[part]\n    return here",
        "        here = here[part]\n    return here or default",
        'lookup({"a": {"b": 0}}, "a.b", 7) == 0',
    ),
    Bug(
        "graph",
        "reachable",
        "seen: set[str] = set()",
        "seen: set[str] = {start}",
        'reachable({"a": ["b"], "b": ["c"]}, "a") == {"b", "c"}',
    ),
    Bug(
        "ledger",
        "match",
        'if same and invoice["id"] not in paid:',
        "if same:",
        'match([{"id": "p1", "customer": "x", "cents": 5}, {"id": "p2", "customer": "x",'
        ' "cents": 5}], [{"id": "i1", "customer": "x", "cents": 5}, {"id": "i2", "customer": "x",'
        ' "cents": 5}]) == {"p1": "i1", "p2": "i2"}',
    ),
)


def sources(bugs: tuple[Bug, ...] = BUGS) -> dict[str, str]:
    """The modules with ``bugs`` in them."""
    out = dict(MODULES)
    for bug in bugs:
        text = out[bug.module]
        if text.count(bug.right) != 1:
            raise ValueError(f"{bug.module}.{bug.function}: the line is not there once")
        out[bug.module] = text.replace(bug.right, bug.wrong)
    return out


def build(workspace: Path) -> None:
    write_files(
        workspace,
        {
            "README.md": f"# {PACKAGE}\n\nSmall helpers for an accounting program. "
            "The docstrings are the specification.\n",
            f"{PACKAGE}/__init__.py": "",
            **{f"{PACKAGE}/{name}.py": text for name, text in sources().items()},
        },
    )


_PROBE = """
import importlib, json, sys
from datetime import date
sys.path.insert(0, sys.argv[1])
found = []
for module, expression in json.loads(sys.stdin.read()):
    try:
        names = dict(vars(importlib.import_module(f"ledgerkit.{module}")), date=date)
        found.append(bool(eval(expression, names)))
    except BaseException:
        found.append(False)
json.dump(found, open(sys.argv[2], "w"))
"""

# What has to go on working, so that a fix is not a new bug.
KEPT: tuple[tuple[str, str], ...] = (
    (
        "money",
        "split_evenly(100, 3) == [34, 33, 33] and parse('-0.50') == -50 and parse('12') == 1200",
    ),
    ("calendar", "overlaps((date(2026,1,1),date(2026,1,2)),(date(2026,1,2),date(2026,1,3)))"),
    ("cache", "(lambda c: (c.put('a', 1, 0), c.get('a', 6))[1])(Cache(2, 5)) is None"),
    (
        "retry",
        "should_retry(429, 'POST') and not should_retry(503, 'POST')",
    ),
    ("tables", "shorten('abcd', 4) == 'abcd' and widths([['a'], ['bb', 'c']]) == [2, 1]"),
    ("search", "first_at_least([1, 3, 3, 5], 3) == 1 and merge([1, 3], [1, 2]) == [1, 1, 2, 3]"),
    ("permissions", "path_allowed('/data', '/data/') and not may_change('editor', True)"),
    ("counters", "percent(1, 0) == 0 and percent(2, 3) == 66"),
    ("text", "slug(' A  b! ') == 'a-b' and unique('a', {'a', 'a-2'}) == 'a-3'"),
    ("config", "merge({'a': {'b': 1, 'c': 2}}, {'a': {'b': None}}) == {'a': {'c': 2}}"),
    (
        "graph",
        "order({'a': ['b'], 'b': []}) == ['b', 'a']",
    ),
    ("ledger", "balance([{'kind': 'credit', 'cents': 5}, {'kind': 'debit', 'cents': 2}]) == 3"),
)


def holds(workspace: Path, expressions: list[tuple[str, str]]) -> list[bool]:
    """Which expressions are true of the package in ``workspace``, asked in a process of its own."""
    with tempfile.TemporaryDirectory() as folder:
        answer = Path(folder) / "answer.json"
        try:
            subprocess.run(
                [sys.executable, "-B", "-c", _PROBE, str(workspace), str(answer)],
                input=json.dumps(expressions),
                text=True,
                capture_output=True,
                timeout=60,
                check=False,
                cwd=folder,
                # Code of a model, so nothing of this process, where a key could be.
                env={"PATH": "/usr/local/bin:/usr/bin:/bin"},
            )
            found = json.loads(answer.read_text(encoding="utf-8"))
        except (OSError, ValueError, subprocess.TimeoutExpired):
            return [False] * len(expressions)
    return [bool(value) for value in found]
