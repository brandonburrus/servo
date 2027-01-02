"""What an agent is held to, and what it asks the program."""

from __future__ import annotations

import math
import threading
from collections.abc import Awaitable, Callable, Sequence
from dataclasses import dataclass, field
from typing import Any, Generic, TypeVar

from ._errors import InvalidAgentError

T = TypeVar("T")


@dataclass(frozen=True)
class Limits:
    """What one run may use before it ends. A run is one message and all that the model does for it.

    Whoever writes to an agent spends the money of whoever runs it.
    """

    requests: int = 50
    """Requests to the model, those of the agents below included."""
    tokens: int | None = None
    """Tokens, input and output together."""
    cost_micros: int | None = None
    """Millionths of a US dollar. The prices of the model have to be known."""
    seconds: float | None = None
    """How long it may take."""

    def _check(self, agent: str) -> None:
        """Refuse what would be no limit at all."""
        for name in ("requests", "tokens", "cost_micros"):
            limit = getattr(self, name)
            is_whole = isinstance(limit, int) and not isinstance(limit, bool) and limit >= 0
            if not is_whole and not (limit is None and name != "requests"):
                raise InvalidAgentError(
                    f"the limit {name} of the agent {agent} is no whole number: {limit!r}"
                )
        seconds = self.seconds
        if seconds is not None and not (
            isinstance(seconds, (int, float)) and math.isfinite(seconds) and seconds >= 0
        ):
            raise InvalidAgentError(
                f"the limit seconds of the agent {agent} is no number: {seconds!r}"
            )

    def _spend(self) -> dict[str, int | None]:
        return {"requests": self.requests, "tokens": self.tokens, "cost_micros": self.cost_micros}


@dataclass(frozen=True)
class Refuse:
    """Says no, for the `reason` that the model reads."""

    reason: str


@dataclass(frozen=True)
class Permission(Generic[T]):
    """Something that the model wants to run and that is not decided yet."""

    line: str
    """The whole command line."""
    about: Sequence[str]
    """What there is to know about it: the arguments of a tool that asks."""
    context: T
    """What the session was given as its context."""
    stopped: threading.Event = field(repr=False)
    """Set once the answer does not count any more, as when the run is interrupted."""


Decision = bool | Refuse
"""`True` runs it, this once. Anything else does not."""


@dataclass(frozen=True)
class Question(Generic[T]):
    """A question of the model's to whoever it talks to, from its `ask-user` command."""

    text: str
    """What it asks."""
    choices: Sequence[str]
    """The answers it offers. None for one in the person's own words."""
    multiple: bool
    """Whether more than one of the choices can be given."""
    context: T
    """What the session was given as its context."""
    stopped: threading.Event = field(repr=False)
    """Set once the question is over, as when the run is interrupted."""


Reply = str | Sequence[str] | None
"""The answer to a `Question`: some of its choices, or the person's own words, also where there are
choices. `None`, or an empty text, is no answer."""

OnPermission = Callable[[Permission[Any]], Decision | Awaitable[Decision]]
OnQuestion = Callable[[Question[Any]], Reply | Awaitable[Reply]]

# How Servo is told an answer.
WireReply = str | dict[str, Any]


def wire_reply(reply: Reply, choices: Sequence[str], multiple: bool) -> WireReply:
    """`reply` as Servo takes it for a question that offers `choices`. What does not fit there, as
    when a person writes something else, is an answer in their own words."""
    given = [reply] if isinstance(reply, str) else list(dict.fromkeys(reply or ()))
    if given and all(one in choices for one in given) and (multiple or len(given) == 1):
        return {"answered_choices": {"choices": given}}
    text = ", ".join(given)
    if not text.strip():
        return "declined"
    if not choices:
        return {"answered": text}
    return {"answered_choices": {"choices": [], "context": text}}


def together(replies: list[WireReply]) -> WireReply:
    """The answer to questions that were asked together, from that to each."""
    if any(not isinstance(one, str) for one in replies):
        return {"answered_steps": [None if isinstance(one, str) else one for one in replies]}
    return "declined" if "declined" in replies else "unavailable"
