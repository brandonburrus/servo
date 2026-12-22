import json
from pathlib import Path
from typing import Any

import pytest

from servo_bench import cli
from servo_bench.compare import CompareError, compare_reports, load_report


def _report(
    *,
    model: str = "openai/gpt-6.2-sol",
    tasks: list[dict[str, Any]] | None = None,
    pass_rate: float | None = 1.0,
    infra_errors: int = 0,
    cost_usd: float = 1.0,
    wall_time_seconds: float = 10.0,
) -> dict[str, Any]:
    entries = tasks if tasks is not None else [_task("alpha")]
    return {
        "schema_version": 1,
        "model": model,
        "pricing": {},
        "tasks": entries,
        "totals": {
            "tasks": len(entries),
            "graded": len(entries) - infra_errors,
            "passed": sum(1 for entry in entries if entry["status"] == "pass"),
            "failed": sum(1 for entry in entries if entry["status"] == "fail"),
            "infra_errors": infra_errors,
            "pass_rate": pass_rate,
            "input_tokens": 0,
            "cached_tokens": 0,
            "output_tokens": 0,
            "cost_usd": cost_usd,
            "wall_time_seconds": wall_time_seconds,
        },
        "note": None,
    }


def _task(
    name: str,
    *,
    status: str = "pass",
    cost_usd: float = 1.0,
    wall_time_seconds: float = 5.0,
) -> dict[str, Any]:
    return {
        "task": name,
        "status": status,
        "reward": 1.0 if status == "pass" else 0.0,
        "input_tokens": 100,
        "cached_tokens": 0,
        "output_tokens": 10,
        "cost_usd": cost_usd,
        "wall_time_seconds": wall_time_seconds,
        "exception_type": None,
        "exception_message": None,
    }


def test_compare_identical_reports_has_no_regressions() -> None:
    baseline = _report()
    comparison = compare_reports(baseline, baseline)
    assert not comparison.regressed
    assert comparison.regressions == ()
    assert comparison.pass_rate_delta == 0.0
    assert comparison.cost_delta_usd == 0.0
    assert comparison.wall_time_delta_seconds == 0.0


def test_compare_detects_lost_pass_infra_error_and_growth() -> None:
    baseline = _report(
        tasks=[
            _task("lost"),
            _task("infra"),
            _task("cost"),
            _task("slow"),
        ],
        pass_rate=1.0,
    )
    candidate = _report(
        tasks=[
            _task("lost", status="fail"),
            _task("infra", status="infra_error"),
            _task("cost", cost_usd=1.25),
            _task("slow", wall_time_seconds=7.0),
        ],
        pass_rate=0.25,
        infra_errors=1,
        cost_usd=4.25,
        wall_time_seconds=20.0,
    )
    comparison = compare_reports(baseline, candidate)
    kinds = {(regression.task, regression.kind) for regression in comparison.regressions}
    assert ("lost", "lost_pass") in kinds
    assert ("infra", "infra_error") in kinds
    assert ("cost", "cost_increase") in kinds
    assert ("slow", "wall_time_increase") in kinds
    assert (None, "total_infra_errors") in kinds
    assert (None, "pass_rate") in kinds
    assert comparison.pass_rate_delta == pytest.approx(-0.75)
    assert comparison.cost_delta_usd == pytest.approx(3.25)
    assert comparison.wall_time_delta_seconds == pytest.approx(10.0)


def test_compare_thresholds_are_configurable() -> None:
    baseline = _report(tasks=[_task("cost", cost_usd=1.0)])
    candidate = _report(tasks=[_task("cost", cost_usd=1.15)], cost_usd=1.15)
    assert not compare_reports(baseline, candidate, max_cost_increase=0.2).regressed
    assert compare_reports(baseline, candidate, max_cost_increase=0.1).regressed


def test_compare_rejects_mismatched_models_and_missing_tasks() -> None:
    baseline = _report(tasks=[_task("alpha"), _task("beta")], pass_rate=1.0)
    with pytest.raises(CompareError, match="different models"):
        compare_reports(baseline, _report(model="other/model"))
    with pytest.raises(CompareError, match="missing tasks"):
        compare_reports(baseline, _report(tasks=[_task("alpha")]))


def test_load_report_validates_schema(tmp_path: Path) -> None:
    path = tmp_path / "report.json"
    path.write_text("not json", encoding="utf-8")
    with pytest.raises(CompareError, match="not valid JSON"):
        load_report(path)
    path.write_text(json.dumps({"schema_version": 2}), encoding="utf-8")
    with pytest.raises(CompareError, match="schema_version"):
        load_report(path)
    path.write_text(json.dumps({"schema_version": 1, "model": "m", "tasks": []}), encoding="utf-8")
    with pytest.raises(CompareError, match="missing 'totals'"):
        load_report(path)
    with pytest.raises(CompareError, match="could not read"):
        load_report(tmp_path / "missing.json")


def test_cli_compare_reports_regressions(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    base = tmp_path / "base.json"
    candidate = tmp_path / "candidate.json"
    base.write_text(json.dumps(_report()), encoding="utf-8")
    candidate.write_text(
        json.dumps(_report(tasks=[_task("alpha", status="fail")], pass_rate=0.0)),
        encoding="utf-8",
    )

    assert cli.main(["compare", "--base", str(base), "--candidate", str(candidate)]) == 1
    output = capsys.readouterr().out
    assert "regressions: 2" in output
    assert "alpha: lost_pass" in output
    assert "pass rate delta: -100.0%" in output

    same = tmp_path / "same.json"
    same.write_text(json.dumps(_report()), encoding="utf-8")
    assert cli.main(["compare", "--base", str(base), "--candidate", str(same)]) == 0
    assert "regressions: none" in capsys.readouterr().out

    assert (
        cli.main(
            [
                "compare",
                "--base",
                str(base),
                "--candidate",
                str(same),
                "--max-cost-increase",
                "-1",
            ]
        )
        == 2
    )
    assert "must not be negative" in capsys.readouterr().err
    assert cli.main(["compare", "--base", str(tmp_path / "missing"), "--candidate", str(same)]) == 2
    assert "could not read" in capsys.readouterr().err


def test_compare_refuses_an_unmeasured_template_as_baseline_or_candidate() -> None:
    report = _report()
    template = {**report, "template": True}
    with pytest.raises(CompareError, match="unmeasured template"):
        compare_reports(template, report)
    with pytest.raises(CompareError, match="unmeasured template"):
        compare_reports(report, template)


def test_committed_baseline_template_matches_the_fixed_subset() -> None:
    results = Path(__file__).resolve().parent.parent / "results"
    template = load_report(results / "baseline.template.json")
    expected = [
        line.strip()
        for line in (results.parent / "tasks.txt").read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]
    assert template.get("template") is True
    assert [entry["task"] for entry in template["tasks"]] == expected
    assert all(entry["status"] == "unrun" for entry in template["tasks"])
    assert template["totals"]["pass_rate"] is None
    with pytest.raises(CompareError, match="unmeasured template"):
        compare_reports(template, template)
