import json
from datetime import datetime, timedelta
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import pytest

from servo_bench.pricing import pricing_for_model
from servo_bench.report import build_report, write_report


class FakeTrial:
    def __init__(
        self,
        task_name: str,
        *,
        trial_uri: str | None = None,
        reward_valid: bool = True,
        rewards: dict[str, Any] | None = None,
        exceptions: list[Any] | None = None,
        exception_info: Any | None = None,
        agent_execution: Any | None = None,
        started_at: datetime | None = None,
        finished_at: datetime | None = None,
        agent_result: Any | None = None,
        token_totals: tuple[int, int, int, float] | None = None,
    ) -> None:
        self.task_name = task_name
        self.trial_uri = trial_uri
        self.reward_valid = reward_valid
        self.verifier_result = SimpleNamespace(rewards=rewards) if rewards is not None else None
        self.exceptions = exceptions
        self.exception_info = exception_info
        self.agent_execution = agent_execution
        self.started_at = started_at
        self.finished_at = finished_at
        self.agent_result = agent_result
        self._token_totals = token_totals

    def recorded_exceptions(self) -> list[Any]:
        if self.exceptions is not None:
            return self.exceptions
        if self.exception_info is not None:
            return [self.exception_info]
        return []

    def compute_token_cost_totals(self) -> tuple[int, int, int, float]:
        if self._token_totals is None:
            raise RuntimeError("no usage")
        return self._token_totals


def _agent_jsonl(trial_dir: Path, lines: list[str]) -> str:
    agent_dir = trial_dir / "agent"
    agent_dir.mkdir(parents=True, exist_ok=True)
    (agent_dir / "servo.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return trial_dir.as_uri()


def _exit_code(trial_dir: Path, code: int) -> str:
    agent_dir = trial_dir / "agent"
    agent_dir.mkdir(parents=True, exist_ok=True)
    (agent_dir / "servo.exit_code").write_text(f"{code}\n", encoding="utf-8")
    return trial_dir.as_uri()


def test_build_report_classifies_tasks_and_aggregates(tmp_path: Path) -> None:
    pricing = pricing_for_model("openai/gpt-6.2-sol")
    start = datetime(2026, 1, 1, 12, 0, 0)

    alpha_dir = tmp_path / "alpha"
    alpha_uri = _agent_jsonl(
        alpha_dir,
        [
            '{"type":"model.response","usage":{"input_tokens":1000000,'
            '"cached_tokens":200000,"output_tokens":50000}}'
        ],
    )
    alpha = FakeTrial(
        "alpha",
        trial_uri=alpha_uri,
        rewards={"reward": 1.0, "extra": 0.0},
        agent_execution=SimpleNamespace(
            started_at=start,
            finished_at=start + timedelta(seconds=2.5),
        ),
        agent_result=SimpleNamespace(
            n_input_tokens=1,
            n_cache_tokens=1,
            n_output_tokens=1,
        ),
    )

    beta_dir = tmp_path / "beta"
    beta_uri = _exit_code(beta_dir, 1)
    beta = FakeTrial(
        "terminal-bench/beta",
        trial_uri=beta_uri,
        rewards={"reward": 0.0},
        started_at=start,
        finished_at=start + timedelta(seconds=4.0),
        agent_result=SimpleNamespace(
            n_input_tokens=100,
            n_cache_tokens=10,
            n_output_tokens=20,
        ),
        exceptions=[SimpleNamespace(exception_type="VerifierError", exception_message="bad")],
    )

    gamma_dir = tmp_path / "gamma"
    gamma_uri = _exit_code(gamma_dir, 2)
    gamma = FakeTrial(
        "gamma",
        trial_uri=gamma_uri,
        reward_valid=False,
        rewards={"reward": 1.0},
    )

    fallback = FakeTrial(
        "fallback",
        rewards={"score": 0.75},
        token_totals=(40_000, 10_000, 2_000, 0.0),
    )

    report = build_report(
        model="openai/gpt-6.2-sol",
        pricing=pricing,
        task_ids=["alpha", "beta", "gamma", "delta", "fallback"],
        trial_results=[fallback, gamma, beta, alpha],
    )

    assert report["schema_version"] == 1
    assert report["model"] == "openai/gpt-6.2-sol"
    assert report["pricing"] == pricing.to_dict()
    assert [entry["task"] for entry in report["tasks"]] == [
        "alpha",
        "beta",
        "gamma",
        "delta",
        "fallback",
    ]

    alpha_entry = report["tasks"][0]
    assert alpha_entry["status"] == "pass"
    assert alpha_entry["reward"] == 1.0
    assert alpha_entry["input_tokens"] == 1_000_000
    assert alpha_entry["cached_tokens"] == 200_000
    assert alpha_entry["output_tokens"] == 50_000
    assert alpha_entry["cost_usd"] == pytest.approx(2.12)
    assert alpha_entry["wall_time_seconds"] == 2.5
    assert alpha_entry["exception_type"] is None
    assert alpha_entry["exception_message"] is None

    beta_entry = report["tasks"][1]
    assert beta_entry["status"] == "fail"
    assert beta_entry["reward"] == 0.0
    assert beta_entry["input_tokens"] == 100
    assert beta_entry["cached_tokens"] == 10
    assert beta_entry["output_tokens"] == 20
    assert beta_entry["cost_usd"] == pytest.approx(0.000381, abs=1e-9)
    assert beta_entry["wall_time_seconds"] == 4.0
    assert beta_entry["exception_type"] == "VerifierError"
    assert beta_entry["exception_message"] == "bad"

    gamma_entry = report["tasks"][2]
    assert gamma_entry["status"] == "infra_error"
    assert gamma_entry["reward"] is None
    assert gamma_entry["exception_type"] == "ServoExitCodeError"
    assert "2" in gamma_entry["exception_message"]

    delta_entry = report["tasks"][3]
    assert delta_entry["status"] == "infra_error"
    assert delta_entry["reward"] is None
    assert delta_entry["exception_type"] == "MissingTrialResult"
    assert "delta" in delta_entry["exception_message"]
    assert delta_entry["wall_time_seconds"] == 0.0

    fallback_entry = report["tasks"][4]
    assert fallback_entry["status"] == "fail"
    assert fallback_entry["reward"] == 0.75
    assert fallback_entry["input_tokens"] == 40_000
    assert fallback_entry["cached_tokens"] == 10_000
    assert fallback_entry["output_tokens"] == 2_000
    assert fallback_entry["wall_time_seconds"] == 0.0

    totals = report["totals"]
    assert totals["tasks"] == 5
    assert totals["graded"] == 3
    assert totals["passed"] == 1
    assert totals["failed"] == 2
    assert totals["infra_errors"] == 2
    assert totals["pass_rate"] == pytest.approx(0.333333)
    assert totals["input_tokens"] == 1_040_100
    assert totals["cached_tokens"] == 210_010
    assert totals["output_tokens"] == 52_020
    assert totals["wall_time_seconds"] == 6.5
    assert totals["cost_usd"] == pytest.approx(
        alpha_entry["cost_usd"] + beta_entry["cost_usd"] + fallback_entry["cost_usd"]
    )
    assert report["note"] == (
        "Excluded 2 infrastructure error(s) from pass_rate; see per-task statuses."
    )


def test_report_uses_fallback_trial_time_and_sole_exception_info(tmp_path: Path) -> None:
    pricing = pricing_for_model("openai/gpt-6.2-sol")
    start = datetime(2026, 1, 1, 0, 0, 0)
    trial_dir = tmp_path / "trial"
    trial_dir.mkdir()
    trial = FakeTrial(
        "task-a",
        trial_uri=trial_dir.as_uri(),
        rewards={"reward": 1.0},
        started_at=start,
        finished_at=start + timedelta(seconds=1.23456),
        agent_execution=SimpleNamespace(started_at=None, finished_at=None),
        agent_result=SimpleNamespace(n_input_tokens=25, n_cache_tokens=0, n_output_tokens=5),
    )
    trial.exception_info = SimpleNamespace(exception_type="Warning", exception_message="recorded")
    trial.exceptions = None
    report = build_report(
        model="openai/gpt-6.2-sol",
        pricing=pricing,
        task_ids=["task-a"],
        trial_results=[trial],
    )
    entry = report["tasks"][0]
    assert entry["status"] == "pass"
    assert entry["wall_time_seconds"] == 1.235
    assert entry["exception_type"] == "Warning"
    assert entry["exception_message"] == "recorded"
    assert report["note"] is None


def test_report_records_harbor_exception_for_infra_failure() -> None:
    pricing = pricing_for_model("openai/gpt-6.2-sol")
    trial = FakeTrial(
        "task-a",
        reward_valid=False,
        rewards=None,
        exceptions=[
            SimpleNamespace(
                exception_type="AgentSetupError",
                exception_message="setup failed",
            )
        ],
    )
    report = build_report(
        model="openai/gpt-6.2-sol",
        pricing=pricing,
        task_ids=["task-a"],
        trial_results=[trial],
    )
    entry = report["tasks"][0]
    assert entry["status"] == "infra_error"
    assert entry["exception_type"] == "AgentSetupError"
    assert entry["exception_message"] == "setup failed"
    assert report["totals"]["pass_rate"] is None
    assert report["totals"]["graded"] == 0


@pytest.mark.parametrize(
    "rewards",
    [
        {"reward": "bad", "other": 1.0},
        {"reward": float("nan")},
        None,
    ],
)
def test_report_marks_valid_reward_without_primary_reward_as_infra_error(
    rewards: dict[str, Any] | None,
) -> None:
    pricing = pricing_for_model("openai/gpt-6.2-sol")
    trial = FakeTrial("task-a", rewards=rewards)
    report = build_report(
        model="openai/gpt-6.2-sol",
        pricing=pricing,
        task_ids=["task-a"],
        trial_results=[trial],
    )
    entry = report["tasks"][0]
    assert entry["status"] == "infra_error"
    assert entry["reward"] is None
    assert entry["exception_type"] == "MissingVerifierReward"
    assert report["totals"]["graded"] == 0
    assert report["totals"]["failed"] == 0
    assert report["totals"]["infra_errors"] == 1
    assert report["totals"]["pass_rate"] is None
    assert "1 infrastructure error" in report["note"]


def test_write_report_creates_parent_and_replaces_atomically(tmp_path: Path) -> None:
    destination = tmp_path / "nested" / "report.json"
    write_report(destination, {"schema_version": 1, "value": 1})
    assert json.loads(destination.read_text(encoding="utf-8")) == {
        "schema_version": 1,
        "value": 1,
    }
    write_report(destination, {"schema_version": 1, "value": 2})
    assert json.loads(destination.read_text(encoding="utf-8"))["value"] == 2
    assert [path.name for path in destination.parent.iterdir()] == ["report.json"]
