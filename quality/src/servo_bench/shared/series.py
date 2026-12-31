"""Runs trials one after another, or a few at once, and keeps a line of JSON about each."""

from __future__ import annotations

import json
import threading
from collections.abc import Callable, Sequence
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any, Protocol

from servo_bench.shared.allowance import Allowance, Exhausted


class AnyTrial(Protocol):
    @property
    def key(self) -> str: ...

    @property
    def limit_usd(self) -> float: ...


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


def newest(folder: Path) -> list[dict[str, Any]]:
    """The records of a run. A trial that failed and ran again has a line for each try."""
    return list(
        {record["key"]: record for record in read_records(folder / "trials.jsonl")}.values()
    )


def run_all[T: AnyTrial](
    trials: Sequence[T],
    folder: Path,
    run: Callable[[T, Path], dict[str, Any]],
    allowance: Allowance,
    *,
    at_once: int = 1,
    said: Callable[[str], None] = print,
) -> tuple[list[dict[str, Any]], str | None]:
    """Run what is not done yet. Gives every record, and why it stopped if it did early.

    ``run`` gets a trial and the folder for what it leaves. Records are appended as trials end,
    so a run that stops goes on where it was. A trial that ended with an error runs again.
    """
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / "trials.jsonl"
    keys = {trial.key for trial in trials}
    # Other parts of the run can be in the file too.
    before = [record for record in read_records(path) if record["key"] in keys]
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

    def work(trial: T) -> None:
        if stopped:
            return
        try:
            allowance.reserve(trial.limit_usd)
        except (Exhausted, OSError) as error:
            with lock:
                if not stopped:
                    stopped.append(str(error))
            return
        cost = None
        try:
            own = folder / "trials" / trial.key
            _set_aside(own)
            record = run(trial, own)
            cost = record["cost_usd"]
        finally:
            allowance.settle(trial.limit_usd, cost)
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


def _set_aside(folder: Path) -> None:
    """Keep what an earlier try of this trial left, under another name."""
    if not folder.exists():
        return
    number = 1
    while (old := folder.with_name(f"{folder.name}.failed-{number}")).exists():
        number += 1
    folder.rename(old)
