from __future__ import annotations

from collections.abc import Sequence
from typing import NamedTuple


class AgentError(Exception):
    """Why an agent could not be run, or did not answer. Each reason is a class of its own."""


class InvalidAgentError(AgentError):
    """The agent cannot be built as it is described."""

    def __init__(self, why: str) -> None:
        super().__init__(f"the agent cannot be built: {why}")


class NoServoError(AgentError):
    """There is no `servo` to run it, or it could not be started."""

    def __init__(self, why: str) -> None:
        super().__init__(f"servo could not be started: {why}")


class WrongServoError(AgentError):
    """The `servo` that was found is not of this package's version."""

    def __init__(self, found: str, wanted: str) -> None:
        super().__init__(
            f"this program needs servo {wanted}, and the one that was found is {found}"
        )
        self.found = found
        """The version of the program."""
        self.wanted = wanted
        """The version it has to be, up to its last number."""


class RefusedError(AgentError):
    """Servo refused what it was asked for."""

    def __init__(self, code: str, problem: str, hint: str) -> None:
        super().__init__(f"{problem} ({hint})" if hint else problem)
        self.code = code
        """What kind it is, such as `too_many` when as many sessions are open as can be."""
        self.hint = hint
        """What to do about it."""


class LimitError(AgentError):
    """A limit ended the run. The message names it."""

    def __init__(self, which: str) -> None:
        super().__init__(f"the run was stopped: {which}")


class RunFailedError(AgentError):
    """The run ended with an error, such as one of the provider's."""

    def __init__(self, why: str) -> None:
        super().__init__(f"the run failed: {why}")


class RunInterruptedError(AgentError):
    """The run was interrupted."""

    def __init__(self) -> None:
        super().__init__("the run was interrupted")


class Misfit(NamedTuple):
    """One thing that is wrong with an answer."""

    path: str
    """Where it is, such as `items.0.name`. Empty for the whole answer."""
    message: str


class MisfitError(AgentError):
    """The answer does not have the shape that was asked for."""

    def __init__(self, answer: str, errors: Sequence[Misfit]) -> None:
        super().__init__(f"the answer does not have the shape that was asked for; {told(errors)}")
        self.answer = answer
        """What the model answered instead."""
        self.errors = tuple(errors)
        """Why that does not fit."""


class SessionGoneError(AgentError):
    """The session, or the `servo` it runs in, is gone."""

    def __init__(self, why: str) -> None:
        super().__init__(f"the session is over: {why}")
        self._why = why


class ToolError(Exception):
    """What a tool raises to have the model read its message.

    Of any other error it learns nothing."""


def told(errors: Sequence[Misfit]) -> str:
    return "; ".join(f"{path}: {message}" if path else message for path, message in errors)


def message_of(error: BaseException | None) -> str:
    return str(error) or type(error).__name__
