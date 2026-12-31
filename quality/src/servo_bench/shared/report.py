"""What a run says: each arm next to the first one, and whether the difference is more than luck."""

from __future__ import annotations

from collections import defaultdict
from collections.abc import Iterable, Mapping, Sequence
from statistics import fmean
from typing import Any

from servo_bench.shared.stats import Difference, difference, ratio

GOOD = {"higher": "better", "lower": "worse", "can't tell": "can't tell"}
CHEAP = {"higher": "more", "lower": "less", "can't tell": "can't tell"}


def by_task(records: Iterable[Mapping[str, Any]], arm: str, field: str) -> dict[str, list[float]]:
    out: dict[str, list[float]] = defaultdict(list)
    for record in records:
        if record["arm"] == arm and record["error"] is None and record.get(field) is not None:
            out[record["task"]].append(float(record[field]))
    return dict(out)


def _points(found: Difference | None) -> str:
    if found is None:
        return "too few runs to compare"
    return (
        f"{GOOD[found.verdict]}: {found.value * 100:+.0f} points "
        f"({found.low * 100:+.0f} to {found.high * 100:+.0f})"
    )


def _share(found: Difference | None) -> str:
    if found is None:
        return "too few runs to compare"
    return (
        f"{CHEAP[found.verdict]}: {found.value * 100:+.0f}% "
        f"({found.low * 100:+.0f}% to {found.high * 100:+.0f}%)"
    )


def _tasks_compared(
    base: Mapping[str, Sequence[float]], other: Mapping[str, Sequence[float]]
) -> list[str]:
    """Say when the differences leave out tasks, as a run that stopped early makes them do."""
    found, shared = difference(base, other), len(base.keys() & other.keys())
    if found is None or found.tasks == shared:
        return []
    return [f"These are from the {found.tasks} of {shared} tasks that both ran twice or more.", ""]


def _mean(values: Mapping[str, Sequence[float]]) -> float | None:
    return fmean(fmean(each) for each in values.values()) if values else None


def compare_arms(title: str, arms: Sequence[str], records: Sequence[Mapping[str, Any]]) -> str:
    base = arms[0]
    lines = [f"## {title}", "", "| Arm | Runs | Score | Cost each | Minutes each |"]
    lines.append("| --- | --- | --- | --- | --- |")
    for arm in arms:
        own = [record for record in records if record["arm"] == arm]
        score = _mean(by_task(own, arm, "score"))
        cost = _mean(by_task(own, arm, "cost_usd"))
        seconds = _mean(by_task(own, arm, "seconds"))
        lines.append(
            f"| {arm} | {sum(record['error'] is None for record in own)} "
            f"| {'-' if score is None else f'{score * 100:.0f}'} "
            f"| {'-' if cost is None else f'${cost:.3f}'} "
            f"| {'-' if seconds is None else f'{seconds / 60:.1f}'} |"
        )
    lines.append("")
    for arm in arms[1:]:
        sides = {
            field: (by_task(records, base, field), by_task(records, arm, field))
            for field in ("score", "cost_usd", "seconds")
        }
        lines += [
            f"**{arm}** against {base}:",
            "",
            f"- Score: {_points(difference(*sides['score']))}",
            f"- Cost: {_share(ratio(*sides['cost_usd']))}",
            f"- Time: {_share(ratio(*sides['seconds']))}",
            "",
            *_tasks_compared(*sides["score"]),
        ]
    lines += _counts(arms, records)
    failed = [record for record in records if record["error"] is not None]
    if failed:
        lines += [f"{len(failed)} runs ended with an error and are not counted.", ""]
    return "\n".join(lines)


def _counts(arms: Sequence[str], records: Sequence[Mapping[str, Any]]) -> list[str]:
    """What else was counted, by task and arm."""
    lines = []
    for task in dict.fromkeys(record["task"] for record in records):
        for arm in arms:
            own = [
                record
                for record in records
                if record["task"] == task and record["arm"] == arm and record["error"] is None
            ]
            if not own:
                continue
            values = {"score": fmean(record["score"] * 100 for record in own)}
            for name in dict.fromkeys(name for record in own for name in record["counts"]):
                values[name] = fmean(record["counts"].get(name, 0.0) for record in own)
            if own[0].get("sessions") is not None:
                values["sessions"] = fmean(record["sessions"] for record in own)
            told = ", ".join(
                f"{name.replace('_', ' ')} {value:.1f}" for name, value in values.items()
            )
            lines.append(f"- {task}, {arm}: {told}")
    return ["Each task, on average:", "", *lines, ""] if lines else []
