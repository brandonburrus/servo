"""Servo against OpenCode, on public tasks: a part of Terminal-Bench, run by Harbor."""

from __future__ import annotations

import asyncio
import json
import os
import sqlite3
import subprocess
import threading
from collections.abc import Mapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from servo_bench.benchmark.adapter import SERVO_EXIT_CODE, SERVO_HOME, SERVO_STDERR
from servo_bench.shared.model import KEY, MODEL, OPENCODE_PROVIDERS, PROVIDERS
from servo_bench.shared.usage import NUMBERS, read_usage

NAME = "benchmark"
# Servo is what the numbers are about, so it is compared with the other one.
ARMS = ("opencode", "servo")
# With the binary of another build, that one takes the place of OpenCode.
BUILDS = ("base", "servo")
REPEATS = 3
LIMIT_USD = 1.0
# Many small runs of two builds should not each hold back a dollar of the run's total.
BUILDS_LIMIT_USD = 0.4
SECONDS = 3600
# How `servo run` ends when the model had its chance: done, or stopped by a limit of the trial.
GRADED_EXITS = frozenset({"0", "4"})

TASKS_FILE = Path(__file__).with_name("tasks.txt")


def tasks() -> list[str]:
    """The fixed tasks, one on each line of ``tasks.txt``."""
    lines = (line.strip() for line in TASKS_FILE.read_text(encoding="utf-8").splitlines())
    return [line for line in lines if line and not line.startswith("#")]


@dataclass(frozen=True)
class PublicTrial:
    task: str
    arm: str
    repeat: int
    limit_usd: float = LIMIT_USD

    @property
    def key(self) -> str:
        return f"{NAME}/{self.task}/{self.arm}/{self.repeat}"

    @property
    def name(self) -> str:
        """What Harbor calls it. Trials with one name would share their containers."""
        return f"{self.task}-{self.arm}-{self.repeat}"


def trials(
    repeats: int | None = None, arms: tuple[str, ...] = ARMS, limit_usd: float = LIMIT_USD
) -> list[PublicTrial]:
    """Every trial, with the arms in turns so that a change over time meets both."""
    return [
        PublicTrial(task, arm, repeat, limit_usd)
        for repeat in range(REPEATS if repeats is None else repeats)
        for task in tasks()
        for arm in arms
    ]


@dataclass(frozen=True)
class PublicSetup:
    """What all trials of a run have in common."""

    # The folder `tasks` of a checkout of Terminal-Bench.
    benchmark: Path
    servo: Path
    opencode: Path | None
    # Servo from another build, which the arm `base` runs.
    base: Path | None = None
    effort: str | None = None
    seconds: int = SECONDS
    model: str = MODEL
    key: str = KEY
    providers: Mapping[str, Any] = field(default_factory=lambda: PROVIDERS)
    opencode_providers: Mapping[str, Any] = field(default_factory=lambda: OPENCODE_PROVIDERS)

    def servo_of(self, arm: str) -> Path:
        """The binary that an arm runs."""
        if arm != "base":
            return self.servo
        if self.base is None:
            raise ValueError("the arm base needs a binary of its own")
        return self.base

    def agent(self, trial: PublicTrial) -> dict[str, Any]:
        """The agent of a trial, as Harbor's `AgentConfig` takes it."""
        common: dict[str, Any] = {
            "model_name": self.model,
            "override_timeout_sec": self.seconds,
            "env": {self.key: f"${{{self.key}}}"},
        }
        if trial.arm != "opencode":
            config: dict[str, Any] = {
                "model": {"default": self.model},
                "providers": dict(self.providers),
                "permissions": {"mode": "all"},
            }
            if self.effort:
                config["default_reasoning_effort"] = self.effort
            return common | {
                "import_path": "servo_bench.benchmark.adapter:ServoAgent",
                "kwargs": {
                    "servo_bin": str(self.servo_of(trial.arm)),
                    "servo_config": config,
                    "limit_usd": trial.limit_usd,
                    # It ends by itself just before Harbor would end it.
                    "seconds": max(1, self.seconds - 30),
                },
            }
        kwargs: dict[str, Any] = {
            "opencode_bin": str(self.opencode),
            "opencode_config": {
                "provider": dict(self.opencode_providers),
                "autoupdate": False,
                "share": "disabled",
            },
        }
        if self.effort:
            kwargs["reasoning_effort"] = self.effort
        return common | {
            "import_path": "servo_bench.benchmark.adapter:OpenCodeAgent",
            "kwargs": kwargs,
        }


async def _harbor(trial: PublicTrial, setup: PublicSetup, folder: Path) -> Any:
    from harbor.models.trial.config import AgentConfig, TaskConfig, TrialConfig
    from harbor.trial.trial import Trial

    config = TrialConfig(
        task=TaskConfig(path=setup.benchmark / trial.task),
        trial_name=trial.name,
        trials_dir=folder,
        agent=AgentConfig(**setup.agent(trial)),
    )
    return await (await Trial.create(config)).run()


_LOOPS: list[asyncio.AbstractEventLoop] = []
_STARTING = threading.Lock()


def _loop() -> asyncio.AbstractEventLoop:
    """The one event loop of all trials.

    Harbor lets only one trial at a time build a task's image, with a lock that works in a
    single loop. With a loop for each trial, the second one waits for it forever.
    """
    with _STARTING:
        if not _LOOPS:
            loop = asyncio.new_event_loop()
            threading.Thread(target=loop.run_forever, name="harbor", daemon=True).start()
            _LOOPS.append(loop)
        return _LOOPS[0]


def servo_usage(servo: Path, home: Path) -> dict[str, Any] | None:
    done = subprocess.run(
        [str(servo), "usage", "--json"],
        cwd=home,
        env={"PATH": os.environ["PATH"], "HOME": str(home), "SERVO_HOME": str(home)},
        capture_output=True,
        timeout=120,
        check=False,
    )
    return read_usage(done.stdout)


def opencode_usage(logs: Path) -> dict[str, Any] | None:
    """What all of OpenCode's sessions used. Its output leaves those of its subagents out."""
    stores = list(logs.glob("opencode/xdg-data/opencode/opencode*.db"))
    if len(stores) != 1:
        return None
    try:
        with sqlite3.connect(stores[0]) as store:
            rows = store.execute("select session_id, data from message").fetchall()
    except sqlite3.Error:
        return None
    used = dict.fromkeys(NUMBERS, 0)
    for _, text in rows:
        message = json.loads(text)
        if message.get("role") != "assistant" or "tokens" not in message:
            continue
        tokens = message["tokens"]
        cached = tokens["cache"]["read"]
        used["cost_usd"] += message["cost"]
        used["input_tokens"] += tokens["input"] + cached + tokens["cache"]["write"]
        used["cached_tokens"] += cached
        used["output_tokens"] += tokens["output"] + tokens.get("reasoning", 0)
        used["requests"] += 1
    used["sessions"] = len({session for session, _ in rows})
    return used if used["requests"] else None


def error_of(arm: str, exception: str | None, rewards: Any, logs: Path) -> str | None:
    """Why a trial says nothing about the agent, or ``None`` when it is graded.

    An agent whose time ran out had its chance, and what it left was graded.
    """
    if exception is not None and not exception.startswith("AgentTimeoutError"):
        return exception
    if arm != "opencode":
        try:
            code = (logs / SERVO_EXIT_CODE).read_text(encoding="utf-8").strip()
        except FileNotFoundError:
            code = None
        if code is not None and code not in GRADED_EXITS:
            told = (logs / SERVO_STDERR).read_text(encoding="utf-8", errors="replace")
            return f"servo run ended with {code}: {told.strip()[-400:]}"
    if not isinstance(rewards, dict) or not isinstance(rewards.get("reward"), int | float):
        return "the task's check gave no reward"
    return None


def run_public(trial: PublicTrial, setup: PublicSetup, folder: Path) -> dict[str, Any]:
    """Run one trial. What it leaves stays in its folder."""
    record: dict[str, Any] = {
        "key": trial.key,
        "suite": NAME,
        "task": trial.task,
        "arm": trial.arm,
        "repeat": trial.repeat,
        "score": None,
        "error": None,
        "counts": {},
        "limit_usd": trial.limit_usd,
        "cost_usd": None,
        "seconds": None,
    }
    folder.mkdir(parents=True, exist_ok=True)
    logs = folder / trial.name / "agent"
    try:
        result = asyncio.run_coroutine_threadsafe(_harbor(trial, setup, folder), _loop()).result()
    except Exception as error:
        # Whatever Harbor raises here, the next trial can still run.
        record["error"] = f"{type(error).__name__}: {error}"
        return record
    info = result.exception_info
    rewards = result.verifier_result.rewards if result.verifier_result else None
    exception = f"{info.exception_type}: {info.exception_message}" if info else None
    record["error"] = error_of(trial.arm, exception, rewards, logs)
    if record["error"] is None:
        record["score"] = min(1.0, max(0.0, float(rewards["reward"])))
        record["counts"]["out_of_time"] = float(exception is not None)
    worked = result.agent_execution
    if worked and worked.started_at and worked.finished_at:
        record["seconds"] = round((worked.finished_at - worked.started_at).total_seconds(), 1)
    try:
        used = (
            servo_usage(setup.servo_of(trial.arm), logs / SERVO_HOME)
            if trial.arm != "opencode"
            else opencode_usage(logs)
        )
    except (OSError, subprocess.SubprocessError):
        used = None
    if used is not None:
        record |= {name: used[name] for name in NUMBERS}
    return record
