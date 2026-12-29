"""``python -m servo_bench.features``: run the feature evals, and say what they show."""

from __future__ import annotations

import argparse
import os
import sys
from collections.abc import Sequence
from pathlib import Path

from servo_bench.features.allowance import Allowance, read_meters
from servo_bench.features.report import compare_arms, report
from servo_bench.features.runner import Setup, read_records, run_all
from servo_bench.features.suites import SUITES

PROVIDER = "opencode-go"
MODEL = f"{PROVIDER}/deepseek-v4.1-flash"
KEY = "OPENCODE_API_KEY"
# Fixed here, so that two runs are priced alike and a run needs no catalog.
PROVIDERS = {
    PROVIDER: {
        "preset": PROVIDER,
        "api_key_env": KEY,
        "models": {
            "deepseek-v4.1-flash": {
                "context_window": 1_000_000,
                "pricing": {"input_per_mtok": 0.15, "output_per_mtok": 0.6},
                "caching": {"read_per_mtok": 0.003},
            }
        },
    }
}


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="servo_bench.features", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run", help="run suites against the model, which uses the plan")
    run.add_argument("--out", type=Path, required=True, help="folder of the run; the same goes on")
    run.add_argument("--servo-bin", type=Path, required=True)
    run.add_argument("--suite", action="append", choices=sorted(SUITES), help="default: all")
    run.add_argument("--task", action="append", help="only these tasks")
    run.add_argument("--repeats", type=int, help="in place of the number of each suite")
    run.add_argument("--effort", help="reasoning effort, in place of the model's default")
    run.add_argument("--at-once", type=int, default=2)
    run.add_argument("--total-usd", type=float, required=True, help="most that the run may use")
    run.add_argument("--month-share", type=int, required=True, help="most percent of a month")
    where = run.add_mutually_exclusive_group(required=True)
    where.add_argument("--image", help="container image with bash, git, and python3")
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
    versus.add_argument("--arm", default="on")
    return parser


def _run(args: argparse.Namespace) -> int:
    key = os.environ.get(KEY)
    if not key:
        print(f"error: {KEY} is not set", file=sys.stderr)
        return 2
    servo = args.servo_bin.resolve()
    if not servo.is_file():
        print(f"error: there is no {servo}", file=sys.stderr)
        return 2
    suites = [SUITES[name] for name in args.suite or SUITES]
    known = {task.id for suite in suites for task in suite.tasks}
    if unknown := set(args.task or ()) - known:
        print(f"error: no such task: {', '.join(sorted(unknown))}", file=sys.stderr)
        return 2
    trials = [
        trial
        for suite in suites
        for trial in suite.trials(args.repeats)
        if not args.task or trial.task.id in args.task
    ]
    setup = Setup(
        args.out.resolve(),
        servo,
        MODEL,
        PROVIDERS,
        image=args.image,
        keys=(KEY,),
        effort=args.effort,
    )
    allowance = Allowance(
        args.total_usd, meters=lambda: read_meters(key), month_share=args.month_share
    )
    print(f"{len(trials)} runs, at most ${args.total_usd:.2f}", flush=True)
    _, stopped = run_all(
        trials, setup, allowance, at_once=args.at_once, said=lambda text: print(text, flush=True)
    )
    _report(args.out)
    if stopped:
        print(f"Stopped early: {stopped}. The same command goes on from here.")
        return 3
    return 0


def _report(folder: Path) -> None:
    records = read_records(folder / "trials.jsonl")
    # A trial that failed and ran again has a line for each.
    newest = list({record["key"]: record for record in records}.values())
    for name, suite in SUITES.items():
        if own := [record for record in newest if record["suite"] == name]:
            print(report(suite, own))


def _compare(base: Path, candidate: Path, arm: str) -> None:
    sides = {
        name: {record["key"]: record for record in read_records(folder / "trials.jsonl")}
        for name, folder in (("base", base), ("candidate", candidate))
    }
    for suite in SUITES:
        records = [
            record | {"arm": side}
            for side, found in sides.items()
            for record in found.values()
            if record["suite"] == suite and record["arm"] == arm
        ]
        if records:
            print(compare_arms(f"{suite}, {arm}", ("base", "candidate"), records))


def main(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    if args.command == "run":
        return _run(args)
    if args.command == "report":
        _report(args.folder)
    else:
        _compare(args.base, args.candidate, args.arm)
    return 0


if __name__ == "__main__":
    sys.exit(main())
