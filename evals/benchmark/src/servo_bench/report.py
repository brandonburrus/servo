"""Build the stable JSON report from Harbor job results."""

from __future__ import annotations

import json
import math
import os
import tempfile
from collections.abc import Mapping, Sequence
from datetime import datetime
from decimal import Decimal
from pathlib import Path
from typing import Any
from urllib.parse import urlparse
from urllib.request import url2pathname

from servo_bench.events import (
    SERVO_EXIT_CODE,
    SERVO_JSONL,
    TokenUsage,
    parse_usage_jsonl,
)
from servo_bench.pricing import Pricing

STATUS_PASS = "pass"
STATUS_FAIL = "fail"
STATUS_INFRA_ERROR = "infra_error"

_SERVO_INFRA_EXIT_CODES = frozenset({2, 3})


def _is_number(value: Any) -> bool:
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(float(value))
    )


def _int_or_zero(value: Any) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        return 0
    return value


def _seconds_between(start: Any, end: Any) -> float | None:
    if not isinstance(start, datetime) or not isinstance(end, datetime):
        return None
    try:
        return max((end - start).total_seconds(), 0.0)
    except (TypeError, ValueError):
        return None


def _wall_time_seconds(trial: Any) -> float:
    seconds = _seconds_between(
        getattr(getattr(trial, "agent_execution", None), "started_at", None),
        getattr(getattr(trial, "agent_execution", None), "finished_at", None),
    )
    if seconds is None:
        seconds = _seconds_between(
            getattr(trial, "started_at", None),
            getattr(trial, "finished_at", None),
        )
    return round(seconds if seconds is not None else 0.0, 3)


def _primary_reward(trial: Any) -> int | float | None:
    verifier = getattr(trial, "verifier_result", None)
    rewards = getattr(verifier, "rewards", None) if verifier is not None else None
    if not isinstance(rewards, Mapping) or not rewards:
        return None
    if "reward" in rewards:
        value = rewards["reward"]
        return value if _is_number(value) else None
    numeric = [value for value in rewards.values() if _is_number(value)]
    if len(rewards) == 1 and len(numeric) == 1:
        return numeric[0]
    return None


def _first_exception(trial: Any) -> Any | None:
    recorded = getattr(trial, "recorded_exceptions", None)
    if callable(recorded):
        try:
            exceptions = list(recorded() or [])
        except Exception:
            exceptions = []
        if exceptions:
            return exceptions[0]
    return getattr(trial, "exception_info", None)


def _exception_fields(
    exception: Any | None,
) -> tuple[str | None, str | None]:
    if exception is None:
        return None, None
    exception_type = getattr(exception, "exception_type", None)
    exception_message = getattr(exception, "exception_message", None)
    if not exception_type:
        exception_type = type(exception).__name__
    return str(exception_type), (str(exception_message) if exception_message is not None else None)


def _trial_names(trial: Any) -> list[str]:
    names: list[str] = []
    name = getattr(trial, "task_name", None)
    if isinstance(name, str) and name:
        names.append(name)
    task_id = getattr(trial, "task_id", None)
    if task_id is not None:
        get_name = getattr(task_id, "get_name", None)
        if callable(get_name):
            try:
                resolved = get_name()
            except Exception:
                resolved = None
            if isinstance(resolved, str) and resolved:
                names.append(resolved)
        task_name = getattr(task_id, "name", None)
        if isinstance(task_name, str) and task_name:
            names.append(task_name)
    return names


def _trial_matches_task(trial: Any, task_id: str) -> bool:
    return any(name == task_id or name.endswith(f"/{task_id}") for name in _trial_names(trial))


def _find_trial(task_id: str, trials: Sequence[Any]) -> Any | None:
    for trial in trials:
        if _trial_matches_task(trial, task_id):
            return trial
    return None


def _trial_agent_dir(trial: Any) -> Path | None:
    uri = getattr(trial, "trial_uri", None)
    if uri is None:
        return None
    text = str(uri)
    parsed = urlparse(text)
    if parsed.scheme == "file":
        if parsed.netloc and parsed.netloc not in ("", "localhost"):
            return None
        path = Path(url2pathname(parsed.path))
    elif parsed.scheme:
        return None
    else:
        path = Path(text)
    return path / "agent"


def _read_artifact(trial: Any, filename: str) -> str | None:
    agent_dir = _trial_agent_dir(trial)
    if agent_dir is None:
        return None
    try:
        return (agent_dir / filename).read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None


def _exit_code(trial: Any) -> int | None:
    text = _read_artifact(trial, SERVO_EXIT_CODE)
    if text is None:
        return None
    try:
        return int(text.strip())
    except (TypeError, ValueError):
        return None


def _context_usage(context: Any) -> TokenUsage:
    return TokenUsage(
        input_tokens=_int_or_zero(getattr(context, "n_input_tokens", None)),
        cached_tokens=_int_or_zero(getattr(context, "n_cache_tokens", None)),
        output_tokens=_int_or_zero(getattr(context, "n_output_tokens", None)),
    )


def _fallback_usage(trial: Any) -> TokenUsage:
    totals = getattr(trial, "compute_token_cost_totals", None)
    if callable(totals):
        try:
            values = totals()
        except Exception:
            values = None
        if isinstance(values, (tuple, list)) and len(values) >= 3:
            return TokenUsage(
                input_tokens=_int_or_zero(values[0]),
                cached_tokens=_int_or_zero(values[1]),
                output_tokens=_int_or_zero(values[2]),
            )

    context = getattr(trial, "agent_result", None)
    if context is not None:
        return _context_usage(context)

    step_results = getattr(trial, "step_results", None) or []
    usage = TokenUsage()
    for step in step_results:
        step_context = getattr(step, "agent_result", None)
        if step_context is not None:
            usage = usage + _context_usage(step_context)
    return usage


def _usage_for_trial(trial: Any) -> TokenUsage:
    text = _read_artifact(trial, SERVO_JSONL)
    if text is not None:
        return parse_usage_jsonl(text)
    return _fallback_usage(trial)


def build_report(
    *,
    model: str,
    pricing: Pricing,
    task_ids: Sequence[str],
    trial_results: Sequence[Any],
) -> dict[str, Any]:
    """Map Harbor trials to the stable per-task report contract."""
    tasks = list(task_ids)
    trials = list(trial_results)
    entries: list[dict[str, Any]] = []
    cost_total = Decimal("0")
    input_total = 0
    cached_total = 0
    output_total = 0
    wall_total = 0.0
    passed = 0
    failed = 0
    infra_errors = 0

    for task_id in tasks:
        trial = _find_trial(task_id, trials)
        if trial is None:
            status = STATUS_INFRA_ERROR
            reward: int | float | None = None
            exception_type = "MissingTrialResult"
            exception_message = f"No Harbor trial result for task {task_id!r}"
            wall_time = 0.0
            usage = TokenUsage()
        else:
            exit_code = _exit_code(trial)
            reward_valid = bool(getattr(trial, "reward_valid", False))
            primary_reward = _primary_reward(trial)
            if not reward_valid or primary_reward is None or exit_code in _SERVO_INFRA_EXIT_CODES:
                status = STATUS_INFRA_ERROR
                reward = None
                exception_type, exception_message = _exception_fields(_first_exception(trial))
                if exception_type is None:
                    if exit_code in _SERVO_INFRA_EXIT_CODES:
                        exception_type = "ServoExitCodeError"
                        exception_message = f"Servo exited with infrastructure code {exit_code}"
                    else:
                        exception_type = "MissingVerifierReward"
                        exception_message = "Harbor did not produce a valid verifier reward"
            elif primary_reward is not None and primary_reward >= 1.0:
                status = STATUS_PASS
                reward = primary_reward
                exception_type, exception_message = _exception_fields(_first_exception(trial))
            else:
                status = STATUS_FAIL
                reward = primary_reward
                exception_type, exception_message = _exception_fields(_first_exception(trial))
            wall_time = _wall_time_seconds(trial)
            usage = _usage_for_trial(trial)

        cost = pricing.cost_usd(
            input_tokens=usage.input_tokens,
            cached_tokens=usage.cached_tokens,
            output_tokens=usage.output_tokens,
        )
        cost_total += cost
        input_total += usage.input_tokens
        cached_total += usage.cached_tokens
        output_total += usage.output_tokens
        wall_total += wall_time
        if status == STATUS_PASS:
            passed += 1
        elif status == STATUS_FAIL:
            failed += 1
        else:
            infra_errors += 1

        entries.append(
            {
                "task": task_id,
                "status": status,
                "reward": reward,
                "input_tokens": usage.input_tokens,
                "cached_tokens": usage.cached_tokens,
                "output_tokens": usage.output_tokens,
                "cost_usd": float(cost),
                "wall_time_seconds": wall_time,
                "exception_type": exception_type,
                "exception_message": exception_message,
            }
        )

    graded = passed + failed
    note = (
        f"Excluded {infra_errors} infrastructure error(s) from pass_rate; see per-task statuses."
        if infra_errors
        else None
    )
    return {
        "schema_version": 1,
        "model": model,
        "pricing": pricing.to_dict(),
        "tasks": entries,
        "totals": {
            "tasks": len(tasks),
            "graded": graded,
            "passed": passed,
            "failed": failed,
            "infra_errors": infra_errors,
            "pass_rate": round(passed / graded, 6) if graded else None,
            "input_tokens": input_total,
            "cached_tokens": cached_total,
            "output_tokens": output_total,
            "cost_usd": float(cost_total),
            "wall_time_seconds": round(wall_total, 3),
        },
        "note": note,
    }


def write_report(path: Path, report: Mapping[str, Any]) -> None:
    """Atomically write a JSON report, creating parent directories."""
    destination = Path(path)
    destination.parent.mkdir(parents=True, exist_ok=True)
    fd: int | None = None
    temp_path: str | None = None
    try:
        fd, temp_path = tempfile.mkstemp(
            prefix=f".{destination.name}.",
            suffix=".tmp",
            dir=destination.parent,
        )
        handle = os.fdopen(fd, "w", encoding="utf-8")
        fd = None
        with handle:
            json.dump(report, handle, indent=2, allow_nan=False)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temp_path, destination)
        temp_path = None
    finally:
        if fd is not None:
            try:
                os.close(fd)
            except OSError:
                pass
        if temp_path is not None:
            try:
                os.unlink(temp_path)
            except OSError:
                pass
