"""What `servo_bench benchmark` and `servo_bench evals` have in common: run, report, compare."""

from __future__ import annotations

import argparse
import os
import sys
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from servo_bench.shared.allowance import Allowance, read_meters
from servo_bench.shared.model import KEY
from servo_bench.shared.report import compare_arms
from servo_bench.shared.series import newest, run_all


@dataclass(frozen=True)
class Kind:
    """One kind of measurement, with commands of its own."""

    name: str
    about: str
    # In the order in which a run goes through them.
    suites: tuple[str, ...]
    add_options: Callable[[argparse.ArgumentParser], None]
    # Every trial that the options ask for, with the name of its task.
    trials: Callable[[argparse.Namespace], list[tuple[Any, str]]]
    # What runs a trial, once everything that the options name is there.
    runner: Callable[[argparse.Namespace], Callable[[Any, Path], Any]]
    # The arms of a suite to compare, out of those that a run has.
    arms: Callable[[str, set[str]], Sequence[str]]
    # The arm that two runs of two builds are compared by.
    own_arm: str
    # What else a report says of a suite, given its records.
    more: Mapping[str, Callable[[Sequence[Mapping[str, Any]]], str]] = field(default_factory=dict)


def _part(text: str) -> tuple[int, int]:
    number, _, of = text.partition("/")
    if not (number.isdigit() and of.isdigit() and 1 <= int(number) <= int(of)):
        raise argparse.ArgumentTypeError(f"not like 2/3: {text}")
    return int(number), int(of)


def add_commands(kind: Kind, parser: argparse.ArgumentParser) -> None:
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run", help="run tasks with the model, which uses the plan")
    run.add_argument("--out", type=Path, required=True, help="folder of the run; the same goes on")
    run.add_argument("--servo-bin", type=Path, required=True)
    run.add_argument("--base-servo-bin", type=Path, help="another build of Servo to compare with")
    run.add_argument("--plan", action="store_true", help="only check the options, use nothing")
    run.add_argument("--task", action="append", help="only these tasks")
    run.add_argument("--repeats", type=int, help="in place of the usual number")
    run.add_argument(
        "--part", type=_part, default=(1, 1), metavar="N/OF", help="share the tasks and the money"
    )
    run.add_argument("--effort", help="reasoning effort, in place of the model's default")
    run.add_argument("--at-once", type=int, default=2)
    run.add_argument("--total-usd", type=float, required=True, help="most that the run may use")
    run.add_argument("--month-share", type=int, required=True, help="most percent of a month")
    kind.add_options(run)
    show = commands.add_parser("report", help="what a run shows")
    show.add_argument("folder", type=Path)
    versus = commands.add_parser("compare", help="Servo in two runs, such as of two builds")
    versus.add_argument("base", type=Path)
    versus.add_argument("candidate", type=Path)


def there(path: Path | None, option: str) -> Path:
    if path is None:
        raise ValueError(f"{option} is needed for this")
    if not path.exists():
        raise ValueError(f"there is no {path}")
    return path.resolve()


def builds(args: argparse.Namespace) -> tuple[Path, Path | None]:
    """The binary of Servo, and the one to compare it with if there is one."""
    base = there(args.base_servo_bin, "--base-servo-bin") if args.base_servo_bin else None
    return there(args.servo_bin, "--servo-bin"), base


def _run(kind: Kind, args: argparse.Namespace) -> int:
    key = os.environ.get(KEY, "")
    if not (key or args.plan):
        print(f"error: {KEY} is not set", file=sys.stderr)
        return 2
    try:
        trials = own_trials(kind, args)
        _can_start(trials, args)
        if args.plan:
            print(f"{len(trials)} runs")
            return 0
        run = kind.runner(args)
    except ValueError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    total = args.total_usd / args.part[1]
    allowance = Allowance(total, meters=lambda: read_meters(key), month_share=args.month_share)
    print(f"{len(trials)} runs, at most ${total:.2f}", flush=True)
    _, stopped = run_all(
        trials,
        args.out.resolve(),
        run,
        allowance,
        at_once=args.at_once,
        said=lambda text: print(text, flush=True),
    )
    _report(kind, args.out)
    try:
        print(allowance.month_used())
    except OSError as error:
        print(f"The subscription's meter did not answer: {error}")
    if stopped:
        print(f"Stopped early: {stopped}. The same command goes on from here.")
        return 3
    return 0


def _can_start(trials: Sequence[Any], args: argparse.Namespace) -> None:
    """Refuse a total with which the run would stop before it did anything."""
    share = args.total_usd / args.part[1]
    needed = args.at_once * max((trial.limit_usd for trial in trials), default=0.0)
    if needed > share:
        raise ValueError(
            f"each part has ${share:.2f}, and {args.at_once} trials at once hold back "
            f"${needed:.2f}: raise --total-usd, or use fewer parts"
        )


def own_trials(kind: Kind, args: argparse.Namespace) -> list[Any]:
    """The trials of this part."""
    found = kind.trials(args)
    asked = set(args.task or ())
    if unknown := asked - {task for _, task in found}:
        raise ValueError(f"no such task: {', '.join(sorted(unknown))}")
    tasks = list(dict.fromkeys(task for _, task in found if not asked or task in asked))
    # All trials of a task are in one part, so that its arms run on the same machine.
    number, of = args.part
    own = set(tasks[number - 1 :: of])
    return [trial for trial, task in found if task in own]


def _report(kind: Kind, folder: Path) -> None:
    records = newest(folder)
    for suite in kind.suites:
        if own := [record for record in records if record["suite"] == suite]:
            arms = kind.arms(suite, {record["arm"] for record in own})
            print(compare_arms(suite, arms, own))
            if more := kind.more.get(suite):
                print(more(own))


def _compare(kind: Kind, base: Path, candidate: Path) -> None:
    sides: Mapping[str, list[dict[str, Any]]] = {
        "base": newest(base),
        "candidate": newest(candidate),
    }
    for suite in kind.suites:
        records = [
            record | {"arm": side}
            for side, found in sides.items()
            for record in found
            if record["suite"] == suite and record["arm"] == kind.own_arm
        ]
        if records:
            print(compare_arms(f"{suite}, {kind.own_arm}", ("base", "candidate"), records))


def main(kind: Kind, args: argparse.Namespace) -> int:
    if args.command == "run":
        return _run(kind, args)
    if args.command == "report":
        _report(kind, args.folder)
    else:
        _compare(kind, args.base, args.candidate)
    return 0
