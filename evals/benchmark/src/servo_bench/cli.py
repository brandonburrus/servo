"""Command-line entry point for the Servo Harbor benchmark."""

from __future__ import annotations

import argparse
import asyncio
import os
import sys
from collections.abc import Mapping, Sequence
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from servo_bench.compare import (
    DEFAULT_MAX_COST_INCREASE,
    DEFAULT_MAX_WALL_INCREASE,
    CompareError,
    compare_reports,
    load_report,
)
from servo_bench.pricing import UnknownModelError, resolve_model
from servo_bench.report import build_report, write_report

TASK_DATASET_NAME = "terminal-bench"
TASK_DATASET_VERSION = "2.0"


class ConfigError(ValueError):
    """Raised for invalid CLI configuration or inputs."""


class TaskFileError(ConfigError):
    """Raised when the fixed task subset file is invalid."""


def load_tasks(path: Path) -> list[str]:
    """Read task ids from a file, ignoring blank lines and ``#`` comments."""
    try:
        text = path.read_text(encoding="utf-8")
    except FileNotFoundError as exc:
        raise TaskFileError(f"tasks file not found: {path}") from exc
    except (OSError, UnicodeError) as exc:
        raise TaskFileError(f"could not read tasks file {path}: {exc}") from exc

    task_ids: list[str] = []
    seen: set[str] = set()
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if line in seen:
            raise TaskFileError(f"duplicate task id in {path}: {line}")
        seen.add(line)
        task_ids.append(line)
    if not task_ids:
        raise TaskFileError(f"tasks file has no task ids: {path}")
    return task_ids


def build_job_config(
    *,
    tasks: Sequence[str],
    servo_bin: Path,
    model: str,
    out_path: Path,
) -> Any:
    """Build the Harbor job configuration for one benchmark run."""
    from harbor.models.job.config import DatasetConfig, JobConfig, RetryConfig
    from harbor.models.trial.config import AgentConfig

    resolved_bin = Path(servo_bin).expanduser().resolve()
    stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%S%fZ")
    return JobConfig(
        schema_version=2,
        job_name=f"servo-bench-{stamp}",
        jobs_dir=out_path.parent / "jobs",
        n_samples=1,
        n_concurrent_trials=4,
        quiet=True,
        retry=RetryConfig(max_retries=0),
        agents=[
            AgentConfig(
                import_path="servo_bench.adapter:ServoAgent",
                model_name=model,
                kwargs={"servo_bin": str(resolved_bin)},
            )
        ],
        datasets=[
            DatasetConfig(
                name=TASK_DATASET_NAME,
                version=TASK_DATASET_VERSION,
                task_names=list(tasks),
            )
        ],
    )


async def _run_harbor(
    *,
    tasks: Sequence[str],
    servo_bin: Path,
    model: str,
    out_path: Path,
) -> Any:
    from harbor.job import Job

    config = build_job_config(
        tasks=tasks,
        servo_bin=servo_bin,
        model=model,
        out_path=out_path,
    )
    job = await Job.create(config)
    return await job.run()


def run_benchmark(
    *,
    tasks: Sequence[str],
    servo_bin: Path,
    model: str,
    out_path: Path,
) -> dict[str, Any]:
    """Run Harbor and return the normalized report dictionary."""
    canonical, pricing = resolve_model(model)
    job_result = asyncio.run(
        _run_harbor(
            tasks=tasks,
            servo_bin=servo_bin,
            model=canonical,
            out_path=out_path,
        )
    )
    trial_results = getattr(job_result, "trial_results", None) or []
    return build_report(
        model=canonical,
        pricing=pricing,
        task_ids=tasks,
        trial_results=trial_results,
    )


def _validate_credentials(env: Mapping[str, str] | None = None) -> None:
    source = os.environ if env is None else env
    if source.get("OPENAI_API_KEY"):
        return
    raise ConfigError("OPENAI_API_KEY is required")


def _resolve_binary(value: Path) -> Path:
    binary = value.expanduser().resolve()
    if not binary.is_file():
        raise ConfigError(f"servo binary not found: {value}")
    return binary


def _resolve_out(value: Path) -> Path:
    out_path = value.expanduser().resolve()
    if out_path.exists() and out_path.is_dir():
        raise ConfigError(f"--out must be a file path: {value}")
    return out_path


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="servo_bench",
        description="Run Servo against a fixed Harbor task subset.",
    )
    subparsers = parser.add_subparsers(dest="command", required=True)
    run_parser = subparsers.add_parser("run", help="run the fixed task subset")
    run_parser.add_argument(
        "--tasks",
        required=True,
        type=Path,
        help="file with one task id per line",
    )
    run_parser.add_argument(
        "--servo-bin",
        required=True,
        type=Path,
        help="host path to the servo binary",
    )
    run_parser.add_argument(
        "--model",
        required=True,
        help="model selector, for example openai/gpt-6.2-sol",
    )
    run_parser.add_argument(
        "--out",
        required=True,
        type=Path,
        help="path for the JSON report",
    )
    compare_parser = subparsers.add_parser(
        "compare",
        help="compare a candidate report against a baseline",
    )
    compare_parser.add_argument(
        "--base",
        required=True,
        type=Path,
        help="baseline report JSON",
    )
    compare_parser.add_argument(
        "--candidate",
        required=True,
        type=Path,
        help="candidate report JSON",
    )
    compare_parser.add_argument(
        "--max-cost-increase",
        type=float,
        default=DEFAULT_MAX_COST_INCREASE,
        help="allowed per-task cost growth as a fraction (default: %(default)s)",
    )
    compare_parser.add_argument(
        "--max-wall-increase",
        type=float,
        default=DEFAULT_MAX_WALL_INCREASE,
        help="allowed per-task wall-time growth as a fraction (default: %(default)s)",
    )
    return parser


def _print_comparison(comparison: Any) -> None:
    print(f"tasks compared: {len(comparison.tasks)}")
    if comparison.pass_rate_delta is not None:
        print(f"pass rate delta: {comparison.pass_rate_delta:+.1%}")
    print(f"cost delta: ${comparison.cost_delta_usd:+.6f}")
    print(f"wall time delta: {comparison.wall_time_delta_seconds:+.3f}s")
    if comparison.regressed:
        print(f"regressions: {len(comparison.regressions)}")
        for regression in comparison.regressions:
            subject = regression.task or "total"
            print(f"  {subject}: {regression.kind} ({regression.detail})")
    else:
        print("regressions: none")


def _print_error(message: str) -> None:
    print(f"servo-bench: {message}", file=sys.stderr)


def _print_summary(report: Mapping[str, Any], out_path: Path) -> None:
    totals = report["totals"]
    pass_rate = totals["pass_rate"]
    rate_text = "n/a" if pass_rate is None else f"{pass_rate:.1%}"
    print(f"model: {report['model']}")
    print(
        f"passed: {totals['passed']}/{totals['graded']} graded tasks ({rate_text}); "
        f"infra errors: {totals['infra_errors']}"
    )
    print(f"cost: ${totals['cost_usd']:.6f}; wall: {totals['wall_time_seconds']:.3f}s")
    print(f"report: {out_path}")


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    try:
        args = parser.parse_args(list(argv) if argv is not None else None)
    except SystemExit as exc:
        if isinstance(exc.code, int):
            return exc.code
        return 2

    if args.command == "compare":
        if args.max_cost_increase < 0 or args.max_wall_increase < 0:
            _print_error("thresholds must not be negative")
            return 2
        try:
            baseline = load_report(args.base)
            candidate = load_report(args.candidate)
            comparison = compare_reports(
                baseline,
                candidate,
                max_cost_increase=args.max_cost_increase,
                max_wall_increase=args.max_wall_increase,
            )
        except CompareError as exc:
            _print_error(str(exc))
            return 2
        _print_comparison(comparison)
        return 1 if comparison.regressed else 0

    try:
        tasks_path = args.tasks.expanduser().resolve()
        tasks = load_tasks(tasks_path)
        canonical, _pricing = resolve_model(args.model)
        servo_bin = _resolve_binary(args.servo_bin)
        _validate_credentials()
        out_path = _resolve_out(args.out)
    except (ConfigError, UnknownModelError) as exc:
        _print_error(str(exc))
        return 2

    try:
        report = run_benchmark(
            tasks=tasks,
            servo_bin=servo_bin,
            model=canonical,
            out_path=out_path,
        )
        write_report(out_path, report)
    except Exception as exc:
        _print_error(f"benchmark failed: {exc}")
        return 1

    _print_summary(report, out_path)
    return 0


__all__ = [
    "ConfigError",
    "TaskFileError",
    "build_job_config",
    "build_parser",
    "load_tasks",
    "main",
    "run_benchmark",
]
