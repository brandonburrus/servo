"""What a feature eval is made of."""

from __future__ import annotations

import json
from collections.abc import Callable, Mapping
from dataclasses import dataclass, field, replace
from pathlib import Path
from typing import Any, Literal


@dataclass(frozen=True)
class Outcome:
    """What a trial left behind, for the check to look at."""

    workspace: Path
    home: Path


@dataclass(frozen=True)
class Score:
    """How much of a task is done, from 0 to 1, and what else is worth counting."""

    value: float
    detail: str = ""
    counts: Mapping[str, float] = field(default_factory=dict)

    def __post_init__(self) -> None:
        if not 0.0 <= self.value <= 1.0:
            raise ValueError(f"a score is from 0 to 1, not {self.value}")


@dataclass(frozen=True)
class Task:
    """One piece of work.

    Each prompt is a session of its own, in the same Servo home, and several in one are the
    messages of one session. The files are set back to how they were before each session.
    """

    id: str
    prompts: tuple[str | tuple[str, ...], ...]
    build: Callable[[Path], None]
    check: Callable[[Outcome], Score]
    limit_usd: float = 0.5
    timeout_s: int = 1800
    # Arms that run it, when not all of them do.
    arms: frozenset[str] | None = None
    # Puts what is there before the first session into the Servo home, given that and the folder
    # of the work as Servo sees it.
    leave: Callable[[Path, str], None] | None = None
    # Whether Servo is done with what it does by itself, for the arms that wait for that.
    until: Callable[[Path], bool] | None = None


@dataclass(frozen=True)
class Arm:
    """One way to run the tasks of a suite."""

    name: str
    config: Mapping[str, Any] = field(default_factory=dict)
    drive: Literal["message", "goal", "reflect", "review"] = "message"
    # What the user says before and after the task.
    before: str = ""
    after: str = ""
    # Files of the user's own, in the Servo home.
    home: Mapping[str, str] = field(default_factory=dict)
    # Whether it runs the other build, which a comparison of two is given.
    base: bool = False

    def says(self, prompt: str) -> str:
        return " ".join(part for part in (self.before, prompt, self.after) if part)


@dataclass(frozen=True)
class Suite:
    name: str
    tasks: tuple[Task, ...]
    # The first one is what the others are compared with.
    arms: tuple[Arm, ...]
    repeats: int

    def trials(self, repeats: int | None = None, builds: bool = False) -> list[Trial]:
        """Every trial, with the arms in turns so that a change over time meets all of them.

        With two ``builds``, the first arm is the older build with the feature on, in place of
        this one with the feature off.
        """
        return [
            Trial(self.name, task, arm, repeat)
            for repeat in range(self.repeats if repeats is None else repeats)
            for task in self.tasks
            for arm in (self.of_builds if builds else self.arms)
            if task.arms is None or arm.name in task.arms or (arm.base and "on" in task.arms)
        ]

    @property
    def of_builds(self) -> tuple[Arm, ...]:
        on = next((arm for arm in self.arms if arm.name == "on"), None)
        if on is None:
            raise ValueError(f"{self.name} has no arm `on` to compare two builds with")
        base = replace(on, name="base", base=True)
        return (base, *(arm for arm in self.arms if arm.name != "off"))


@dataclass(frozen=True)
class Trial:
    suite: str
    task: Task
    arm: Arm
    repeat: int

    @property
    def key(self) -> str:
        return f"{self.suite}/{self.task.id}/{self.arm.name}/{self.repeat}"

    @property
    def limit_usd(self) -> float:
        return self.task.limit_usd


def write_files(root: Path, files: Mapping[str, str]) -> None:
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")


def read_json(path: Path) -> Any:
    """The JSON in ``path``, or ``None`` when a model left none there that can be read."""
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
