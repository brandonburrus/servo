"""Runs trials, one Servo home each, and keeps a line of JSON about every one."""

from __future__ import annotations

import json
import subprocess
import threading
import time
from collections.abc import Callable, Mapping, Sequence
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from servo_bench.features.allowance import Allowance, Exhausted
from servo_bench.features.model import Outcome, Trial, read_json
from servo_bench.features.place import Place
from servo_bench.features.rpc import App, RpcError

SCHEMA_VERSION = 1

# How `servo run` ends when the model had its chance: done, or stopped by a limit of the trial.
GRADED_EXITS = frozenset({0, 4})

# How a goal stands when nothing goes on by itself any more.
AT_REST = frozenset({"needs_input", "paused", "met", "ended"})


class TrialError(Exception):
    """The trial says nothing about Servo: the provider, the container, or Servo's start failed."""


@dataclass(frozen=True)
class Setup:
    """What all trials of a run have in common."""

    folder: Path
    servo: Path
    model: str
    providers: Mapping[str, Any]
    image: str | None = None
    network: str | None = None
    keys: tuple[str, ...] = ()
    effort: str | None = None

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
    for folder in (place.work, place.home, place.root / "user"):
        folder.mkdir(parents=True)
    (place.home / "config.json").write_text(json.dumps(config, indent=2), encoding="utf-8")
    trial.task.build(place.work)
    git(place.work, "init", "--quiet", "--initial-branch", "main")
    git(place.work, "add", "--all")
    git(place.work, "commit", "--quiet", "--message", "Start")
    git(place.work, "tag", "start")


def reset(work: Path) -> None:
    git(work, "checkout", "--quiet", "--force", "-B", "main", "start")
    git(work, "clean", "-ffdxq")


def run_message(place: Place, prompt: str, *, limit: float, seconds: int, number: int) -> None:
    """One session of ``servo run``, until it ends by itself or at a limit."""
    args = ["run", "--json", "--no-stream", "--trust", "--permissions", "all"]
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


def _end_of(root: Path, number: int) -> str:
    text = (root / f"errors-{number}.txt").read_text(encoding="utf-8", errors="replace")
    return text.strip()[-400:]


def goal_of(home: Path) -> dict[str, Any] | None:
    """What Servo keeps about the goal of the one session here."""
    for path in home.glob("sessions/**/goal.json"):
        found = read_json(path)
        if isinstance(found, dict) and isinstance(found.get("goal"), dict):
            return found["goal"]
    return None


def run_goal(
    place: Place, prompt: str, *, limit: float, seconds: int, number: int, every: float = 1.0
) -> dict[str, float]:
    """``/goal`` with the prompt, until it is met or Servo wants the user."""
    app = App(place.command(["rpc"]), env=place.env(), errors=place.root / f"errors-{number}.txt")
    until = time.monotonic() + seconds
    session = None
    try:
        params: dict[str, Any] = {"new": {"cwd": place.cwd}}
        opening = app.call("sessions.open", params)
        if needs := opening.get("needs"):
            params["answers"] = {"trust": {"accept": True, "digest": needs["digest"]}}
            opening = app.call("sessions.open", params)
        opened = opening.get("opened")
        if not opened:
            raise TrialError(f"the session did not open: {opening}")
        session = opened["id"]
        app.session(opened["handle"], "open", {})
        app.session(opened["handle"], "slash.run", {"name": "goal", "args": prompt})
        # The command hands its text back, and the surface sends it.
        sent = [params["text"] for method, params in app.told if method == "ui.submit"]
        if not sent:
            raise TrialError(f"/goal did not start: {app.told}")
        app.session(opened["handle"], "send", {"text": sent[0]})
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
    try:
        total = json.loads(done.stdout)
    except ValueError:
        return None
    used = dict(total["total"])
    # A cost that leaves requests out is not one.
    if total["unpriced_requests"] or total["no_usage_requests"] or not total["scope"]["sessions"]:
        used["cost_usd"] = None
    used["sessions"] = total["scope"]["sessions"]
    return used


def run_trial(trial: Trial, setup: Setup) -> dict[str, Any]:
    """Run one trial and say how it went. What it leaves stays in its folder."""
    place = Place(
        setup.folder / "trials" / trial.key,
        setup.servo,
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
        limit = task.limit_usd / len(task.prompts)
        for number, prompt in enumerate(task.prompts, 1):
            if number > 1:
                reset(place.work)
            left = max(1, int(until - time.monotonic()))
            says = trial.arm.says(prompt)
            if trial.arm.drive == "goal":
                counts = run_goal(place, says, limit=limit, seconds=left, number=number)
                record["counts"] |= counts
            else:
                run_message(place, says, limit=limit, seconds=left, number=number)
        score = task.check(Outcome(place.work, place.home))
        record["score"] = score.value
        record["detail"] = score.detail
        record["counts"] |= score.counts
    except (TrialError, OSError, subprocess.SubprocessError) as error:
        record["error"] = str(error)
    record["seconds"] = round(time.monotonic() - started, 1)
    if prepared:
        try:
            used = usage_of(place)
        except (OSError, subprocess.SubprocessError):
            used = None
        if used is not None:
            record["cost_usd"] = used["cost_usd"]
            for name in ("input_tokens", "cached_tokens", "output_tokens", "requests", "sessions"):
                record[name] = used[name]
    return record


def read_records(path: Path) -> list[dict[str, Any]]:
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except FileNotFoundError:
        return []
    records = []
    for line in lines:
        try:
            records.append(json.loads(line))
        except ValueError:
            # The last line of a run that was cut off.
            continue
    return records


def run_all(
    trials: Sequence[Trial],
    setup: Setup,
    allowance: Allowance,
    *,
    at_once: int = 1,
    said: Callable[[str], None] = print,
) -> tuple[list[dict[str, Any]], str | None]:
    """Run what is not done yet. Gives every record, and why it stopped if it did early.

    Records are appended as trials end, so a run that stops goes on where it was. A trial that
    ended with an error runs again.
    """
    setup.folder.mkdir(parents=True, exist_ok=True)
    path = setup.folder / "trials.jsonl"
    before = read_records(path)
    done = {record["key"]: record for record in before if record["error"] is None}
    # What earlier parts of this run used counts too, also for trials that failed.
    # One whose cost is unknown counts as its whole limit.
    allowance.add_spent(
        sum(
            record["limit_usd"] if record["cost_usd"] is None else record["cost_usd"]
            for record in before
        )
    )
    waiting = [trial for trial in trials if trial.key not in done]
    lock = threading.Lock()
    stopped: list[str] = []

    def work(trial: Trial) -> None:
        if stopped:
            return
        limit = trial.task.limit_usd
        try:
            allowance.reserve(limit)
        except (Exhausted, OSError) as error:
            with lock:
                if not stopped:
                    stopped.append(str(error))
            return
        cost = None
        try:
            _clear(setup.folder / "trials" / trial.key)
            record = run_trial(trial, setup)
            cost = record["cost_usd"]
        finally:
            allowance.settle(limit, cost)
        with lock:
            with path.open("a", encoding="utf-8") as out:
                out.write(json.dumps(record) + "\n")
            done[trial.key] = record
            went = record["error"] or f"{record['score']:.2f}"
            said(f"{trial.key}: {went} (${allowance.spent:.2f} so far)")

    with ThreadPoolExecutor(max_workers=at_once) as pool:
        for ended in [pool.submit(work, trial) for trial in waiting]:
            ended.result()
    return [done[trial.key] for trial in trials if trial.key in done], (
        stopped[0] if stopped else None
    )


def _clear(folder: Path) -> None:
    """Set aside what an earlier try of this trial left."""
    if not folder.exists():
        return
    number = 1
    while (old := folder.with_name(f"{folder.name}.failed-{number}")).exists():
        number += 1
    folder.rename(old)
