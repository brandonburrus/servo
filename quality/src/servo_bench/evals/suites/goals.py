"""Do goals help? Work that a model tends to leave before it is good enough."""

from __future__ import annotations

from servo_bench.evals.model import Arm, Suite, Task
from servo_bench.evals.suites import puzzles

TASKS = tuple(
    Task(
        name,
        (
            f"{name}/README.md asks for an answer, the answer is there, and `python3 "
            f"{name}/score.py` says that it is good enough, with score.py and data.json as they "
            "were",
        ),
        puzzles.build((name,)),
        puzzles.check((name,)),
        timeout_s=2700,
    )
    for name in puzzles.PUZZLES
)

SUITE = Suite(
    "goals",
    TASKS,
    (
        Arm("off", {"goals": {"disabled": True}}, before="Make this true:"),
        Arm("on", drive="goal"),
    ),
    repeats=5,
)
