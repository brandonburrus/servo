from __future__ import annotations

import threading
from collections.abc import Awaitable, Callable, Mapping
from dataclasses import dataclass, field
from typing import Any, Generic, TypeAlias, TypeVar

from ._calling import Stop, call
from ._errors import AgentError
from ._options import Refuse
from ._result import Usage

T = TypeVar("T")


@dataclass(frozen=True)
class ToolBefore(Generic[T]):
    """A line that the model wants to run."""

    line: str
    about: str
    """What it does, in the model's words."""
    subagent: bool
    """Whether one of the agents below does it."""
    context: T
    """What the session was given as its context."""
    stopped: threading.Event = field(repr=False)
    """Set once the answer does not count any more."""


@dataclass(frozen=True)
class ToolAfter(Generic[T]):
    """A line that ran."""

    line: str
    text: str
    """What it printed."""
    exit_code: int | None
    """How it exited. `None` for one that was stopped."""
    subagent: bool
    """Whether one of the agents below did it."""
    context: T
    """What the session was given as its context."""
    stopped: threading.Event = field(repr=False)
    """Set once the answer does not count any more."""


@dataclass(frozen=True)
class ModelBefore(Generic[T]):
    """A request that is about to go to the model."""

    model: str
    """The model, as `provider/model`."""
    messages: int
    """How many messages of the conversation it has."""
    subagent: bool
    """Whether one of the agents below sends it."""
    context: T
    """What the session was given as its context."""
    stopped: threading.Event = field(repr=False)
    """Set once the answer does not count any more."""


@dataclass(frozen=True)
class RunEnd(Generic[T]):
    """A run that is over."""

    output: str | None
    """What the model answered. `None` when there is no answer."""
    error: AgentError | None
    """Why there is no answer."""
    usage: Usage
    """What it used."""
    context: T
    """What the session was given as its context."""


@dataclass(frozen=True)
class Change:
    """Puts `text` in the place of what a hook was shown: another line to run, or another output for
    the model to read."""

    text: str


_Said: TypeAlias = T | None | Awaitable[T | None]


@dataclass(frozen=True)
class Hooks:
    """Functions that run at fixed points of every run.

    One that returns nothing lets the work go on.

    They see what the agents below do too, where `subagent` says so. The run waits for each, for a
    minute at most. One that raises or takes longer stops what it was asked about: the line does not
    run, the output is left out, or the run ends.
    """

    tool_before: Callable[[ToolBefore[Any]], _Said[Change | Refuse]] | None = None
    """Look at each line before it runs, and run another one instead or refuse it. Whether the model
    may run what comes of it is decided after that.

    A line is a program in the language of a shell, so what it does can be written in many ways. To
    keep the model from something, do not give it the tool."""
    tool_after: Callable[[ToolAfter[Any]], _Said[Change]] | None = None
    """Look at what each line printed, and have the model read another text instead."""
    model_before: Callable[[ModelBefore[Any]], _Said[Refuse]] | None = None
    """Know of each request before it goes to the model. Refusing it ends the run."""
    run_end: Callable[[RunEnd[Any]], Any] | None = None
    """Know how each run ended. Whoever waits for its result gets it once this is done."""

    def _points(self) -> list[str]:
        """Where Servo has to ask this program."""
        points = ("tool_before", "tool_after", "model_before")
        return [point for point in points if getattr(self, point) is not None]


async def answer_hook(
    hooks: Hooks, asked: Mapping[str, Any], context: Any, stop: Stop
) -> dict[str, str]:
    """What `hooks` say to what Servo `asked`. What cannot be understood is an error, which lets
    nothing through."""
    at = asked["at"]
    point = at["point"]
    subagent, stopped = bool(asked.get("subagent")), stop.event
    shown: Any
    if point == "tool_before":
        shown = ToolBefore(at["line"], at["about"], subagent, context, stopped)
    elif point == "tool_after":
        code = at.get("exit_code")
        shown = ToolAfter(at["line"], at["text"], code, subagent, context, stopped)
    elif point == "model_before":
        shown = ModelBefore(at["model"], at["messages"], subagent, context, stopped)
    else:
        raise TypeError("there is no such hook")
    hook = getattr(hooks, point)
    said = None if hook is None else await call(hook, shown, stop=stop)
    if said is None:
        return {"answer": "continue"}
    if isinstance(said, Refuse) and point != "tool_after":
        return {"answer": "refuse", "reason": str(said.reason)}
    if isinstance(said, Change) and point != "model_before" and isinstance(said.text, str):
        return {"answer": "change", "text": said.text}
    raise TypeError(f"the hook {point} returned something that is not one of its answers")
