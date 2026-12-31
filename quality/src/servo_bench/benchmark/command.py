"""``servo_bench benchmark``: Servo against OpenCode, or against another build of Servo."""

from __future__ import annotations

import argparse
from collections.abc import Callable
from pathlib import Path
from typing import Any

from servo_bench.benchmark import run as public
from servo_bench.shared.command import Kind, builds, there


def _add_options(run: argparse.ArgumentParser) -> None:
    run.add_argument("--opencode-bin", type=Path, help="not needed with --base-servo-bin")
    run.add_argument("--terminal-bench", type=Path, help="checkout of Terminal-Bench")


def _trials(args: argparse.Namespace) -> list[tuple[Any, str]]:
    two = {"arms": public.BUILDS, "limit_usd": public.BUILDS_LIMIT_USD}
    found = public.trials(args.repeats, **(two if args.base_servo_bin else {}))
    return [(trial, trial.task) for trial in found]


def _runner(args: argparse.Namespace) -> Callable[[Any, Path], Any]:
    servo, base = builds(args)
    setup = public.PublicSetup(
        there(args.terminal_bench, "--terminal-bench") / "tasks",
        servo,
        None if base else there(args.opencode_bin, "--opencode-bin"),
        base=base,
        effort=args.effort,
    )
    return lambda trial, folder: public.run_public(trial, setup, folder)


KIND = Kind(
    name="benchmark",
    about="Servo against another agent, on public tasks",
    suites=(public.NAME,),
    add_options=_add_options,
    trials=_trials,
    runner=_runner,
    arms=lambda _, there: public.BUILDS if "base" in there else public.ARMS,
    own_arm="servo",
)
