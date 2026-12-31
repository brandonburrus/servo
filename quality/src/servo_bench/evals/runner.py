"""Runs a trial of a feature, in a Servo home of its own."""

from __future__ import annotations

import json
import subprocess
import time
from collections.abc import Callable, Iterator, Mapping
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from servo_bench.evals.model import Arm, Outcome, Trial, read_json, write_files
from servo_bench.evals.rpc import App, RpcError
from servo_bench.shared.place import Place
from servo_bench.shared.usage import NUMBERS, read_usage

# How `servo run` ends when the model had its chance: done, or stopped by a limit of the trial.
GRADED_EXITS = frozenset({0, 4})

# How a goal stands when nothing goes on by itself any more.
AT_REST = frozenset({"needs_input", "paused", "met", "ended"})


class TrialError(Exception):
    """The trial says nothing about Servo: the provider, the container, or Servo's start failed."""


@dataclass(frozen=True)
class Setup:
    """What all trials of a run have in common."""

    servo: Path
    model: str
    providers: Mapping[str, Any]
    image: str | None = None
    network: str | None = None
    keys: tuple[str, ...] = ()
    effort: str | None = None
    # Another build of Servo, for the arm that runs it.
    base: Path | None = None

    def servo_of(self, arm: Arm) -> Path:
        if not arm.base:
            return self.servo
        if self.base is None:
            raise ValueError(f"the arm {arm.name} needs a binary of its own")
        return self.base

    def config(self, trial: Trial) -> dict[str, Any]:
        config: dict[str, Any] = {
            "model": {"default": self.model},
            "providers": dict(self.providers),
            "permissions": {"mode": "all"},
        }
        if self.effort:
            config["default_reasoning_effort"] = self.effort
        if trial.arm.drive == "goal":
            config["goals"] = {"limits": {"cost": trial.task.limit_usd, "turns": 50}}
        if trial.arm.drive == "reflect":
            # It starts to read only with room for the most that this can cost, which is many
            # times what it does cost.
            limits = {"day_cost": 5, "every_minutes": 1}
            config["reflection"] = {"auto": True, "model": self.model, **limits}
        return config | {key: dict(value) for key, value in trial.arm.config.items()}


def git(work: Path, *args: str) -> None:
    subprocess.run(
        [
            "git",
            "-c",
            "user.name=eval",
            "-c",
            "user.email=eval@example.invalid",
            "-c",
            "commit.gpgsign=false",
            *args,
        ],
        cwd=work,
        check=True,
        capture_output=True,
        env={"PATH": "/usr/local/bin:/usr/bin:/bin:/opt/homebrew/bin", "HOME": "/nonexistent"},
    )


def prepare(trial: Trial, place: Place, config: Mapping[str, Any]) -> None:
    for folder in (place.work, place.home, place.user):
        folder.mkdir(parents=True)
    (place.home / "config.json").write_text(json.dumps(config, indent=2), encoding="utf-8")
    write_files(place.home, trial.arm.home)
    trial.task.build(place.work)
    git(place.work, "init", "--quiet", "--initial-branch", "main")
    git(place.work, "add", "--all")
    git(place.work, "commit", "--quiet", "--message", "Start")
    git(place.work, "tag", "start")
    if trial.task.leave is not None:
        trial.task.leave(place.home, place.cwd)


def reset(work: Path) -> None:
    git(work, "checkout", "--quiet", "--force", "-B", "main", "start")
    git(work, "clean", "-ffdxq")


def set_aside(place: Place) -> None:
    """Take the sessions so far out of the model's reach, or it reads there what it was told."""
    aside = place.root / "sessions"
    aside.mkdir(exist_ok=True)
    for session in (place.home / "sessions").glob("*"):
        session.rename(aside / session.name)


def bring_back(place: Place) -> None:
    """For ``servo usage``, which counts what is in the home."""
    for session in (place.root / "sessions").glob("*"):
        session.rename(place.home / "sessions" / session.name)


def run_message(
    place: Place,
    prompt: str,
    *,
    limit: float,
    seconds: int,
    number: int | str,
    more: bool = False,
    auto: bool = False,
) -> None:
    """A message with ``servo run``, until it ends by itself or at a limit.

    ``more`` sends it to the session that is there, and ``auto`` has a model review its commands.
    """
    args = ["run", *(["--resume"] if more else []), "--json", "--trust"]
    args += ["--permissions", "auto" if auto else "all"]
    args += ["--max-cost", f"{limit:.4f}", "--max-time", f"{seconds}s", "--", prompt]
    with (
        (place.root / f"events-{number}.jsonl").open("wb") as out,
        (place.root / f"errors-{number}.txt").open("wb") as errors,
    ):
        try:
            code = subprocess.run(
                place.command(args),
                cwd=place.work,
                env=place.env(),
                stdin=subprocess.DEVNULL,
                stdout=out,
                stderr=errors,
                timeout=seconds + 120,
                check=False,
            ).returncode
        except subprocess.TimeoutExpired:
            place.stop()
            raise TrialError("servo run did not end at its time limit") from None
    if code not in GRADED_EXITS:
        raise TrialError(f"servo run ended with {code}: {_end_of(place.root, number)}")


def _end_of(root: Path, number: int | str) -> str:
    text = (root / f"errors-{number}.txt").read_text(encoding="utf-8", errors="replace")
    return text.strip()[-400:]


def goal_of(home: Path) -> dict[str, Any] | None:
    """What Servo keeps about the goal of the one session here."""
    for path in home.glob("sessions/**/goal.json"):
        found = read_json(path)
        if isinstance(found, dict) and isinstance(found.get("goal"), dict):
            return found["goal"]
    return None


@contextmanager
def opened(place: Place, number: int) -> Iterator[tuple[App, str]]:
    """A session that somebody could sit at, and its handle. It is stopped at the end."""
    app = App(place.command(["rpc"]), env=place.env(), errors=place.root / f"errors-{number}.txt")
    session = None
    try:
        params: dict[str, Any] = {"new": {"cwd": place.cwd}}
        opening = app.call("sessions.open", params)
        if needs := opening.get("needs"):
            params["answers"] = {"trust": {"accept": True, "digest": needs["digest"]}}
            opening = app.call("sessions.open", params)
        there = opening.get("opened")
        if not there:
            raise TrialError(f"the session did not open: {opening}")
        session = there["id"]
        app.session(there["handle"], "open", {})
        yield app, there["handle"]
    except RpcError as error:
        raise TrialError(str(error)) from error
    finally:
        if session is not None:
            try:
                app.call("sessions.stop", {"id": session})
            except RpcError:
                pass
        app.close()
        place.stop()


def run_goal(
    place: Place, prompt: str, *, limit: float, seconds: int, number: int, every: float = 1.0
) -> dict[str, float]:
    """``/goal`` with the prompt, until it is met or Servo wants the user."""
    until = time.monotonic() + seconds
    with opened(place, number) as (app, handle):
        app.session(handle, "slash.run", {"name": "goal", "args": prompt})
        # The command hands its text back, and the surface sends it.
        sent = [params["text"] for method, params in app.told if method == "ui.submit"]
        if not sent:
            raise TrialError(f"/goal did not start: {app.told}")
        app.session(handle, "send", {"text": sent[0]})
        goal = None
        while time.monotonic() < until:
            app.drain()
            goal = goal_of(place.home)
            if goal is not None and goal["stands"] in AT_REST:
                break
            time.sleep(every)
        if goal is None:
            raise TrialError("no goal was set")
        return {
            "goal_met": float(goal["stands"] == "met"),
            "goal_turns": float(goal["worked"]),
        }


def run_reflection(
    place: Place, prompt: str, done: Callable[[Path], bool], *, seconds: int, number: int
) -> None:
    """A session with one message, open until Servo has read the finished ones by itself."""
    until = time.monotonic() + seconds
    with opened(place, number) as (app, handle):
        app.session(handle, "send", {"text": prompt})
        while not done(place.home):
            if time.monotonic() > until:
                raise TrialError("the finished sessions were not read")
            app.drain()
            time.sleep(1)


def usage_of(place: Place) -> dict[str, Any] | None:
    """What all sessions of the trial used, agents and second models included."""
    done = subprocess.run(
        place.command(["usage", "--json"]),
        cwd=place.work,
        env=place.env(),
        capture_output=True,
        timeout=120,
        check=False,
    )
    return read_usage(done.stdout)


def run_trial(trial: Trial, setup: Setup, folder: Path) -> dict[str, Any]:
    """Run one trial and say how it went. What it leaves stays in its folder."""
    place = Place(
        folder,
        setup.servo_of(trial.arm),
        image=setup.image,
        network=setup.network,
        keys=setup.keys,
    )
    task = trial.task
    record: dict[str, Any] = {
        "key": trial.key,
        "suite": trial.suite,
        "task": task.id,
        "arm": trial.arm.name,
        "repeat": trial.repeat,
        "score": None,
        "error": None,
        "counts": {},
        "limit_usd": task.limit_usd,
        "cost_usd": None,
    }
    started = time.monotonic()
    prepared = False
    try:
        prepare(trial, place, setup.config(trial))
        prepared = True
        until = started + task.timeout_s
        sessions = [(said,) if isinstance(said, str) else said for said in task.prompts]
        limit = task.limit_usd / sum(map(len, sessions))
        for number, messages in enumerate(sessions, 1):
            if number > 1:
                reset(place.work)
                set_aside(place)
            for at, prompt in enumerate(messages, 1):
                left = max(1, int(until - time.monotonic()))
                says = trial.arm.says(prompt)
                if trial.arm.drive == "goal":
                    counts = run_goal(place, says, limit=limit, seconds=left, number=number)
                    record["counts"] |= counts
                    continue
                if trial.arm.drive == "reflect" and task.until is not None:
                    run_reflection(place, says, task.until, seconds=left, number=number)
                    continue
                name = number if len(messages) == 1 else f"{number}-{at}"
                run_message(place, says, limit=limit, seconds=left, number=name, more=at > 1)
        score = task.check(Outcome(place.work, place.home))
        record["score"] = score.value
        record["detail"] = score.detail
        record["counts"] |= score.counts
    except (TrialError, OSError, subprocess.SubprocessError) as error:
        record["error"] = str(error)
    record["seconds"] = round(time.monotonic() - started, 1)
    if prepared:
        try:
            bring_back(place)
            used = usage_of(place)
        except (OSError, subprocess.SubprocessError):
            used = None
        if used is not None:
            record |= {name: used[name] for name in NUMBERS}
    return record
