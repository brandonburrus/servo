"""``python -m servo_bench``: run the evals, and say what they show."""

from __future__ import annotations

import argparse
import os
import sys
from collections.abc import Callable, Sequence
from pathlib import Path
from typing import Any

from servo_bench import public
from servo_bench.allowance import Allowance, read_meters
from servo_bench.features.runner import Setup, run_trial
from servo_bench.features.suites import SUITES
from servo_bench.model import KEY, MODEL, PROVIDERS
from servo_bench.report import compare_arms
from servo_bench.series import newest, run_all

# The order in which a run goes through them, the cheap ones first.
NAMES = (*SUITES, public.NAME)


def _part(text: str) -> tuple[int, int]:
    number, _, of = text.partition("/")
    if not (number.isdigit() and of.isdigit() and 1 <= int(number) <= int(of)):
        raise argparse.ArgumentTypeError(f"not like 2/3: {text}")
    return int(number), int(of)


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="servo_bench", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run", help="run suites against the model, which uses the plan")
    run.add_argument("--out", type=Path, required=True, help="folder of the run; the same goes on")
    run.add_argument("--servo-bin", type=Path, required=True)
    run.add_argument(
        "--base-servo-bin",
        type=Path,
        help="another build, in place of OpenCode, and of the feature off",
    )
    run.add_argument("--plan", action="store_true", help="only check the options, use nothing")
    run.add_argument("--suite", action="append", choices=NAMES, help="default: all")
    run.add_argument("--task", action="append", help="only these tasks")
    run.add_argument("--repeats", type=int, help="in place of the number of each suite")
    run.add_argument(
        "--part", type=_part, default=(1, 1), metavar="N/OF", help="share the tasks and the money"
    )
    run.add_argument("--effort", help="reasoning effort, in place of the model's default")
    run.add_argument("--at-once", type=int, default=2)
    run.add_argument("--total-usd", type=float, required=True, help="most that the run may use")
    run.add_argument("--month-share", type=int, required=True, help="most percent of a month")
    run.add_argument("--opencode-bin", type=Path, help="for the suite public")
    run.add_argument(
        "--terminal-bench", type=Path, help="checkout of Terminal-Bench, for the suite public"
    )
    where = run.add_mutually_exclusive_group()
    where.add_argument("--image", help="for the other suites: image with bash, git, python3")
    where.add_argument(
        "--on-this-machine",
        action="store_true",
        help="run the model's commands here, where they can read and change everything",
    )
    show = commands.add_parser("report", help="what a run shows")
    show.add_argument("folder", type=Path)
    versus = commands.add_parser("compare", help="one arm of two runs, such as two builds")
    versus.add_argument("base", type=Path)
    versus.add_argument("candidate", type=Path)
    return parser


def _run(args: argparse.Namespace) -> int:
    names = args.suite or NAMES
    key = os.environ.get(KEY, "")
    if not (key or args.plan):
        print(f"error: {KEY} is not set", file=sys.stderr)
        return 2
    try:
        trials = _trials(names, args)
        _can_start(trials, args)
        if args.plan:
            print(f"{len(trials)} runs")
            return 0
        run = _runner(names, args)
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
    _report(args.out)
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


def _trials(names: Sequence[str], args: argparse.Namespace) -> list[Any]:
    found: list[Any] = []
    for name in names:
        if name == public.NAME:
            two = {"arms": public.BUILDS, "limit_usd": public.BUILDS_LIMIT_USD}
            trials = public.trials(args.repeats, **(two if args.base_servo_bin else {}))
            found += [(trial, trial.task) for trial in trials]
        else:
            found += [
                (trial, trial.task.id)
                for trial in SUITES[name].trials(args.repeats, bool(args.base_servo_bin))
            ]
    asked = set(args.task or ())
    if unknown := asked - {task for _, task in found}:
        raise ValueError(f"no such task: {', '.join(sorted(unknown))}")
    tasks = list(dict.fromkeys(task for _, task in found if not asked or task in asked))
    # All trials of a task are in one part, so that its arms run on the same machine.
    number, of = args.part
    own = set(tasks[number - 1 :: of])
    return [trial for trial, task in found if task in own]


def _runner(names: Sequence[str], args: argparse.Namespace) -> Callable[[Any, Path], Any]:
    """What runs a trial of these suites, once everything they need is there."""

    def there(path: Path | None, option: str) -> Path:
        if path is None:
            raise ValueError(f"{option} is needed for this")
        if not path.exists():
            raise ValueError(f"there is no {path}")
        return path.resolve()

    servo = there(args.servo_bin, "--servo-bin")
    base = there(args.base_servo_bin, "--base-servo-bin") if args.base_servo_bin else None
    features = Setup(
        servo, MODEL, PROVIDERS, image=args.image, keys=(KEY,), effort=args.effort, base=base
    )
    if set(names) - {public.NAME} and not (args.image or args.on_this_machine):
        raise ValueError("--image or --on-this-machine is needed for this")
    against = None
    if public.NAME in names:
        against = public.PublicSetup(
            there(args.terminal_bench, "--terminal-bench") / "tasks",
            servo,
            None if args.base_servo_bin else there(args.opencode_bin, "--opencode-bin"),
            base=base,
            effort=args.effort,
        )
    return lambda trial, folder: (
        public.run_public(trial, against, folder)
        if against is not None and isinstance(trial, public.PublicTrial)
        else run_trial(trial, features, folder)
    )


def _report(folder: Path) -> None:
    records = newest(folder)
    for name in NAMES:
        if own := [record for record in records if record["suite"] == name]:
            if name != public.NAME:
                there = {record["arm"] for record in own}
                arms = [arm.name for arm in SUITES[name].arms if arm.name in there]
                arms = ["base", *arms] if "base" in there else arms
            elif any(record["arm"] == "base" for record in own):
                arms = public.BUILDS
            else:
                arms = public.ARMS
            print(compare_arms(name, arms, own))


def _compare(base: Path, candidate: Path) -> None:
    """The same arm of two runs: Servo's own, with the feature on."""
    sides = {"base": newest(base), "candidate": newest(candidate)}
    for name in NAMES:
        arm = "servo" if name == public.NAME else "on"
        records = [
            record | {"arm": side}
            for side, found in sides.items()
            for record in found
            if record["suite"] == name and record["arm"] == arm
        ]
        if records:
            print(compare_arms(f"{name}, {arm}", ("base", "candidate"), records))


def main(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    if args.command == "run":
        return _run(args)
    if args.command == "report":
        _report(args.folder)
    else:
        _compare(args.base, args.candidate)
    return 0
