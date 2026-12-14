import json
from pathlib import Path

import pytest

from servo_bench import cli


def _write_tasks(tmp_path: Path, content: str) -> Path:
    path = tmp_path / "tasks.txt"
    path.write_text(content, encoding="utf-8")
    return path


def _write_binary(tmp_path: Path) -> Path:
    path = tmp_path / "servo"
    path.write_text("#!/bin/sh\n", encoding="utf-8")
    path.chmod(0o755)
    return path


def _report() -> dict[str, object]:
    return {
        "model": "openai/gpt-6.2-sol",
        "totals": {
            "passed": 1,
            "graded": 1,
            "pass_rate": 1.0,
            "infra_errors": 0,
            "cost_usd": 0.5,
            "wall_time_seconds": 2.0,
        },
    }


def _run_argv(tmp_path: Path, tasks: Path, binary: Path, out: Path) -> list[str]:
    return [
        "run",
        "--tasks",
        str(tasks),
        "--servo-bin",
        str(binary),
        "--model",
        "openai/gpt-6.2-sol",
        "--out",
        str(out),
    ]


def test_load_tasks_ignores_comments_and_blanks_and_preserves_order(
    tmp_path: Path,
) -> None:
    path = _write_tasks(
        tmp_path,
        "# fixed subset\n\nfix-git\n\n  cancel-async-tasks  \n# trailing\n",
    )
    assert cli.load_tasks(path) == ["fix-git", "cancel-async-tasks"]


@pytest.mark.parametrize(
    "content, message",
    [
        ("", "no task ids"),
        ("# only comments\n\n", "no task ids"),
        ("fix-git\nfix-git\n", "duplicate task id"),
    ],
)
def test_load_tasks_rejects_invalid_files(tmp_path: Path, content: str, message: str) -> None:
    path = _write_tasks(tmp_path, content)
    with pytest.raises(cli.TaskFileError, match=message):
        cli.load_tasks(path)


def test_load_tasks_reports_missing_file(tmp_path: Path) -> None:
    with pytest.raises(cli.TaskFileError, match="not found"):
        cli.load_tasks(tmp_path / "missing.txt")


def test_main_requires_run_subcommand(capsys: pytest.CaptureFixture[str]) -> None:
    assert cli.main([]) == 2
    assert cli.main(["run"]) == 2
    assert "usage:" in capsys.readouterr().err


def test_main_rejects_invalid_inputs(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    binary = _write_binary(tmp_path)
    tasks = _write_tasks(tmp_path, "fix-git\n")
    out = tmp_path / "results.json"

    assert cli.main(_run_argv(tmp_path, tmp_path / "missing-tasks.txt", binary, out)) == 2
    assert cli.main(_run_argv(tmp_path, _write_tasks(tmp_path, "# empty\n"), binary, out)) == 2
    assert cli.main(_run_argv(tmp_path, _write_tasks(tmp_path, "a\na\n"), binary, out)) == 2
    assert cli.main(_run_argv(tmp_path, tasks, tmp_path / "missing-bin", out)) == 2

    unknown = _run_argv(tmp_path, tasks, binary, out)
    unknown[unknown.index("--model") + 1] = "unknown/model"
    assert cli.main(unknown) == 2

    existing_dir = tmp_path / "existing"
    existing_dir.mkdir()
    assert cli.main(_run_argv(tmp_path, tasks, binary, existing_dir)) == 2


def test_main_requires_credentials(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("OPENAI_API_KEY", raising=False)
    monkeypatch.delenv("OPENAI_BASE_URL", raising=False)
    monkeypatch.delenv("OPENAI_API_BASE", raising=False)
    tasks = _write_tasks(tmp_path, "fix-git\n")
    binary = _write_binary(tmp_path)
    out = tmp_path / "results.json"
    assert cli.main(_run_argv(tmp_path, tasks, binary, out)) == 2
    assert not out.exists()


def test_main_runs_and_writes_report(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    monkeypatch.delenv("OPENAI_BASE_URL", raising=False)
    monkeypatch.delenv("OPENAI_API_BASE", raising=False)
    tasks = _write_tasks(tmp_path, "# subset\nfix-git\n\ncancel-async-tasks\n")
    binary = _write_binary(tmp_path)
    out = tmp_path / "nested" / "results" / "latest.json"
    calls: dict[str, object] = {}

    def fake_run_benchmark(**kwargs: object) -> dict[str, object]:
        calls.update(kwargs)
        return _report()

    monkeypatch.setattr(cli, "run_benchmark", fake_run_benchmark)
    assert cli.main(_run_argv(tmp_path, tasks, binary, out)) == 0
    assert calls["tasks"] == ["fix-git", "cancel-async-tasks"]
    assert calls["servo_bin"] == binary.resolve()
    assert calls["model"] == "openai/gpt-6.2-sol"
    assert calls["out_path"] == out.resolve()
    assert json.loads(out.read_text(encoding="utf-8")) == _report()
    assert "passed: 1/1" in capsys.readouterr().out


def test_main_requires_key_for_custom_endpoint(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.delenv("OPENAI_API_KEY", raising=False)
    monkeypatch.setenv("OPENAI_BASE_URL", "https://example.test/v1")
    tasks = _write_tasks(tmp_path, "fix-git\n")
    binary = _write_binary(tmp_path)
    out = tmp_path / "results.json"
    monkeypatch.setattr(cli, "run_benchmark", lambda **kwargs: _report())
    assert cli.main(_run_argv(tmp_path, tasks, binary, out)) == 2
    assert not out.exists()
    assert "OPENAI_API_KEY is required" in capsys.readouterr().err


def test_main_reports_runtime_failure(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    tasks = _write_tasks(tmp_path, "fix-git\n")
    binary = _write_binary(tmp_path)
    out = tmp_path / "results.json"

    def fail(**kwargs: object) -> dict[str, object]:
        raise RuntimeError("harbor failed")

    monkeypatch.setattr(cli, "run_benchmark", fail)
    assert cli.main(_run_argv(tmp_path, tasks, binary, out)) == 1
    assert not out.exists()
    assert "harbor failed" in capsys.readouterr().err


def test_build_job_config_uses_fixed_dataset_and_model(tmp_path: Path) -> None:
    config = cli.build_job_config(
        tasks=["fix-git", "cancel-async-tasks"],
        servo_bin=tmp_path / "servo",
        model="openai/gpt-6.2-sol",
        out_path=tmp_path / "results" / "latest.json",
    )
    assert config.schema_version == 2
    assert config.jobs_dir == tmp_path / "results" / "jobs"
    assert config.n_samples == 1
    assert config.retry.max_retries == 0
    assert config.agents[0].import_path == "servo_bench.adapter:ServoAgent"
    assert config.agents[0].model_name == "openai/gpt-6.2-sol"
    assert config.agents[0].kwargs["servo_bin"].endswith("/servo")
    assert config.datasets[0].name == "terminal-bench"
    assert config.datasets[0].version == "2.0"
    assert config.datasets[0].task_names == ["fix-git", "cancel-async-tasks"]
