from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass
from typing import Any, Generic, TypeVar

T = TypeVar("T")


@dataclass(frozen=True)
class Usage:
    """What was used of the model."""

    requests: int
    """How many requests were sent."""
    input_tokens: int
    """The tokens that the model read, those from a cache included."""
    cached_tokens: int
    """Those of them that came from the provider's cache."""
    output_tokens: int
    """The tokens that it wrote, with what it thought."""
    cost_micros: int | None
    """The cost in millionths of a US dollar. `None` when the price of a model is not known."""


@dataclass(frozen=True)
class RunResult(Generic[T]):
    """What a run came to."""

    output: T
    """What the model answered: its text, or what fits the `output` that was asked for."""
    usage: Usage
    """What the run used, with the agents below."""
    session: str
    """The id of the session it ran in, for `resume` where sessions are kept."""


# Trillionths of a US dollar in a millionth of one.
_UNITS_PER_MICRO = 1_000_000


@dataclass(frozen=True)
class Spent:
    """All that a session used so far."""

    requests: int = 0
    input: int = 0
    cached: int = 0
    output: int = 0
    # In trillionths of a US dollar, of what has a price.
    cost: int = 0
    # The requests without one.
    unpriced: int = 0

    @staticmethod
    def of(report: Mapping[str, Any]) -> Spent:
        entries = report["entries"]
        costs = [one["cost"] for one in entries if one.get("cost")]
        parts = ("input", "cache_reads", "cache_writes", "output", "charged")
        return Spent(
            requests=sum(one["requests"] for one in entries),
            input=sum(one["usage"]["input_tokens"] for one in entries),
            cached=sum(one["usage"].get("cached_tokens") or 0 for one in entries),
            output=sum(one["usage"]["output_tokens"] for one in entries),
            cost=sum(cost.get(part) or 0 for cost in costs for part in parts),
            unpriced=sum(one["requests"] for one in entries if not one.get("cost")),
        )

    def since(self, before: Spent) -> Usage:
        """What of this came after `before`."""
        cost = max(0, self.cost - before.cost)
        return Usage(
            requests=max(0, self.requests - before.requests),
            input_tokens=max(0, self.input - before.input),
            cached_tokens=max(0, self.cached - before.cached),
            output_tokens=max(0, self.output - before.output),
            cost_micros=-(-cost // _UNITS_PER_MICRO) if self.unpriced <= before.unpriced else None,
        )
