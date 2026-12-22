"""Compare two benchmark reports against the fixed task subset."""

from __future__ import annotations

import json
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

SCHEMA_VERSION = 1
DEFAULT_MAX_COST_INCREASE = 0.20
DEFAULT_MAX_WALL_INCREASE = 0.20


class CompareError(ValueError):
    """Raised when a report cannot be compared."""


@dataclass(frozen=True)
class Regression:
    """One way the candidate run got worse than the baseline."""

    task: str | None
    kind: str
    detail: str


@dataclass(frozen=True)
class Comparison:
    """The outcome of comparing a candidate report to a baseline."""

    tasks: tuple[dict[str, Any], ...]
    regressions: tuple[Regression, ...]
    pass_rate_delta: float | None
    cost_delta_usd: float
    wall_time_delta_seconds: float

    @property
    def regressed(self) -> bool:
        return bool(self.regressions)


def load_report(path: Path) -> dict[str, Any]:
    """Read and validate one report file."""
    try:
        raw = Path(path).read_text(encoding="utf-8")
    except OSError as exc:
        raise CompareError(f"could not read report {path}: {exc}") from exc
    try:
        report = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise CompareError(f"report is not valid JSON {path}: {exc}") from exc
    if not isinstance(report, dict):
        raise CompareError(f"report is not a JSON object: {path}")
    if report.get("schema_version") != SCHEMA_VERSION:
        raise CompareError(
            f"unsupported report schema_version in {path}: {report.get('schema_version')!r}"
        )
    for key in ("model", "tasks", "totals"):
        if key not in report:
            raise CompareError(f"report {path} is missing {key!r}")
    if not isinstance(report["tasks"], list) or not isinstance(report["totals"], Mapping):
        raise CompareError(f"report {path} has an invalid tasks or totals field")
    return report


def _tasks_by_id(report: Mapping[str, Any]) -> dict[str, Mapping[str, Any]]:
    result: dict[str, Mapping[str, Any]] = {}
    for entry in report["tasks"]:
        if not isinstance(entry, Mapping) or not isinstance(entry.get("task"), str):
            raise CompareError("report has a task entry without a task id")
        task = entry["task"]
        if task in result:
            raise CompareError(f"report lists task {task!r} more than once")
        result[task] = entry
    return result


def _number(value: Any) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return 0.0
    return float(value)


def compare_reports(
    baseline: Mapping[str, Any],
    candidate: Mapping[str, Any],
    *,
    max_cost_increase: float = DEFAULT_MAX_COST_INCREASE,
    max_wall_increase: float = DEFAULT_MAX_WALL_INCREASE,
) -> Comparison:
    """Compare reports, regressing on lost passes, infra errors, and cost/wall growth."""
    if baseline.get("template") is True:
        raise CompareError(
            "baseline is an unmeasured template; record a live baseline before comparing"
        )
    if candidate.get("template") is True:
        raise CompareError("candidate is an unmeasured template, not a benchmark result")
    if baseline["model"] != candidate["model"]:
        raise CompareError(
            f"reports use different models: {baseline['model']!r} vs {candidate['model']!r}"
        )
    base_tasks = _tasks_by_id(baseline)
    candidate_tasks = _tasks_by_id(candidate)
    missing = sorted(set(base_tasks) - set(candidate_tasks))
    if missing:
        raise CompareError(f"candidate report is missing tasks: {', '.join(missing)}")

    rows: list[dict[str, Any]] = []
    regressions: list[Regression] = []
    for task in base_tasks:
        before = base_tasks[task]
        after = candidate_tasks[task]
        base_status = before.get("status")
        candidate_status = after.get("status")
        base_cost = _number(before.get("cost_usd"))
        candidate_cost = _number(after.get("cost_usd"))
        base_wall = _number(before.get("wall_time_seconds"))
        candidate_wall = _number(after.get("wall_time_seconds"))
        rows.append(
            {
                "task": task,
                "baseline_status": base_status,
                "candidate_status": candidate_status,
                "baseline_cost_usd": base_cost,
                "candidate_cost_usd": candidate_cost,
                "baseline_wall_time_seconds": base_wall,
                "candidate_wall_time_seconds": candidate_wall,
            }
        )
        if base_status == "pass" and candidate_status != "pass":
            regressions.append(Regression(task, "lost_pass", f"pass -> {candidate_status}"))
        if candidate_status == "infra_error" and base_status != "infra_error":
            regressions.append(Regression(task, "infra_error", f"{base_status} -> infra_error"))
        if base_cost > 0 and candidate_cost > base_cost * (1.0 + max_cost_increase):
            regressions.append(
                Regression(
                    task,
                    "cost_increase",
                    f"{base_cost:.6f} -> {candidate_cost:.6f} USD",
                )
            )
        if base_wall > 0 and candidate_wall > base_wall * (1.0 + max_wall_increase):
            regressions.append(
                Regression(
                    task,
                    "wall_time_increase",
                    f"{base_wall:.3f} -> {candidate_wall:.3f} s",
                )
            )

    if _number(candidate["totals"].get("infra_errors")) > _number(
        baseline["totals"].get("infra_errors")
    ):
        regressions.append(
            Regression(
                None,
                "total_infra_errors",
                f"{baseline['totals'].get('infra_errors')} -> "
                f"{candidate['totals'].get('infra_errors')}",
            )
        )

    base_rate = baseline["totals"].get("pass_rate")
    candidate_rate = candidate["totals"].get("pass_rate")
    pass_rate_delta = (
        _number(candidate_rate) - _number(base_rate)
        if base_rate is not None and candidate_rate is not None
        else None
    )
    if pass_rate_delta is not None and pass_rate_delta < 0:
        regressions.append(Regression(None, "pass_rate", f"{base_rate} -> {candidate_rate}"))

    return Comparison(
        tasks=tuple(rows),
        regressions=tuple(regressions),
        pass_rate_delta=pass_rate_delta,
        cost_delta_usd=_number(candidate["totals"].get("cost_usd"))
        - _number(baseline["totals"].get("cost_usd")),
        wall_time_delta_seconds=_number(candidate["totals"].get("wall_time_seconds"))
        - _number(baseline["totals"].get("wall_time_seconds")),
    )
