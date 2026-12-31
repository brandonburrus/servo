"""``python -m servo_bench``: measure Servo with a real model, and say what that shows."""

from __future__ import annotations

import argparse
from collections.abc import Sequence

from servo_bench.benchmark.command import KIND as BENCHMARK
from servo_bench.evals.command import KIND as EVALS
from servo_bench.shared import command

KINDS = {kind.name: kind for kind in (BENCHMARK, EVALS)}


def parser() -> argparse.ArgumentParser:
    out = argparse.ArgumentParser(prog="servo_bench", description=__doc__)
    kinds = out.add_subparsers(dest="kind", required=True)
    for kind in KINDS.values():
        command.add_commands(kind, kinds.add_parser(kind.name, help=kind.about))
    return out


def main(argv: Sequence[str] | None = None) -> int:
    args = parser().parse_args(argv)
    return command.main(KINDS[args.kind], args)
