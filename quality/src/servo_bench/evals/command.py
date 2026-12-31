"""``servo_bench evals``: features of Servo on and off, or two builds, on tasks of our own."""

from __future__ import annotations

import argparse
from collections.abc import Callable, Sequence
from pathlib import Path
from typing import Any

from servo_bench.evals import alone
from servo_bench.evals.reviews import run_reviews, table
from servo_bench.evals.runner import Setup, run_trial
from servo_bench.evals.suites import SUITES
from servo_bench.shared.command import Kind, builds
from servo_bench.shared.model import KEY, MODEL, PROVIDERS


def _add_options(run: argparse.ArgumentParser) -> None:
    run.add_argument("--suite", action="append", choices=tuple(SUITES), help="default: all")
    where = run.add_mutually_exclusive_group()
    where.add_argument("--image", help="image with bash, git, and python3 for the trials")
    where.add_argument(
        "--on-this-machine",
        action="store_true",
        help="run the model's commands here, where they can read and change everything",
    )


def _trials(args: argparse.Namespace) -> list[tuple[Any, str]]:
    # Two builds are compared with the feature on, which some suites have no arm for.
    suites = [
        name
        for name, suite in SUITES.items()
        if not args.base_servo_bin or any(arm.name == "on" for arm in suite.arms)
    ]
    return [
        (trial, trial.task.id)
        for name in args.suite or suites
        for trial in SUITES[name].trials(args.repeats, bool(args.base_servo_bin))
    ]


def _runner(args: argparse.Namespace) -> Callable[[Any, Path], Any]:
    servo, base = builds(args)
    if not (args.image or args.on_this_machine):
        raise ValueError("--image or --on-this-machine is needed for this")
    alone.use(args.image)
    setup = Setup(
        servo, MODEL, PROVIDERS, image=args.image, keys=(KEY,), effort=args.effort, base=base
    )
    return lambda trial, folder: (run_reviews if trial.arm.drive == "review" else run_trial)(
        trial, setup, folder
    )


def _arms(suite: str, there: set[str]) -> Sequence[str]:
    arms = [arm.name for arm in SUITES[suite].arms if arm.name in there]
    return ["base", *arms] if "base" in there else arms


KIND = Kind(
    name="evals",
    about="whether a change to Servo or one of its features helps, on tasks of our own",
    suites=tuple(SUITES),
    add_options=_add_options,
    trials=_trials,
    runner=_runner,
    arms=_arms,
    own_arm="on",
    more={"reviewer": table},
)
