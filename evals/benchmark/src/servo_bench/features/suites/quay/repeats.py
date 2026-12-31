import calendar
import re
from collections.abc import Iterator
from datetime import date, timedelta

DAYS = ("mon", "tue", "wed", "thu", "fri", "sat", "sun")
NTH = {"1st": 0, "2nd": 1, "3rd": 2, "4th": 3, "5th": 4, "last": -1}
RULE = re.compile(
    r"every (?:(?P<n>\d+) (?P<units>days|weeks|months)|(?P<unit>day|week|month))"
    r"(?: on (?P<on>.+?))?(?P<before> or before)?"
    r"(?: except (?P<but>[\d, -]+?))?(?: until (?P<until>[\d-]+))?"
)


def _months(start: date, step: int) -> Iterator[tuple[int, int]]:
    at = start.year * 12 + start.month - 1
    while at < 9999 * 12:
        yield at // 12, at % 12 + 1
        at += step


def _by_days(start: date, step: int) -> Iterator[date]:
    while True:
        yield start
        start += timedelta(days=step)


def _by_weeks(start: date, step: int, on: list[int]) -> Iterator[date]:
    monday = start - timedelta(days=start.weekday())
    while True:
        for day in on:
            yield monday + timedelta(days=day)
        monday += timedelta(weeks=step)


def _by_months(start: date, step: int, on: str) -> Iterator[date]:
    words = on.split()
    if len(words) == 1 and words[0].isdigit():
        if not 1 <= int(words[0]) <= 31:
            raise ValueError(on)
    elif len(words) != 2 or words[0] not in NTH or words[1] not in DAYS:
        raise ValueError(on)
    for year, month in _months(start, step):
        last = calendar.monthrange(year, month)[1]
        if len(words) == 1:
            yield date(year, month, min(int(words[0]), last))
            continue
        weekday = DAYS.index(words[1])
        fits = [d for d in range(1, last + 1) if date(year, month, d).weekday() == weekday]
        if NTH[words[0]] < len(fits):
            yield date(year, month, fits[NTH[words[0]]])


def _all(found: re.Match[str], start: date) -> Iterator[date]:
    step = int(found["n"] or 1)
    unit = (found["units"] or found["unit"]).removesuffix("s")
    on = found["on"]
    if step < 1 or (unit == "day") != (on is None):
        raise ValueError(found[0])
    if unit == "day":
        return _by_days(start, step)
    if unit == "week":
        return _by_weeks(start, step, sorted({DAYS.index(d.strip()) for d in on.split(",")}))
    return _by_months(start, step, on)


def dates(rule: str, start: date, count: int) -> list[date]:
    found = RULE.fullmatch(" ".join(rule.lower().split()))
    if not found:
        raise ValueError(rule)
    but = {date.fromisoformat(day.strip()) for day in (found["but"] or "").split(",") if day}
    until = date.fromisoformat(found["until"]) if found["until"] else date.max
    out: list[date] = []
    if count < 1:
        return out
    for day in _all(found, start):
        if found["before"] and day.weekday() > 4:
            day -= timedelta(days=day.weekday() - 4)
        if day > until:
            break
        if day >= start and day not in but and day not in out[-1:]:
            out.append(day)
        if len(out) == count:
            break
    return out
