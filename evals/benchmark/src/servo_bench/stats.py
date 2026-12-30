"""Whether two sets of trials differ by more than luck.

Tasks are fixed and trials repeat, so the spread is measured within each task. A difference
between tasks, some being harder, then counts for nothing.
"""

from __future__ import annotations

import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from statistics import fmean, variance
from typing import Literal

# 95% of a normal distribution is within this many standard errors.
Z95 = 1.96

Verdict = Literal["higher", "lower", "can't tell"]


@dataclass(frozen=True)
class Difference:
    """The mean difference of the tasks both sides ran, with its 95% range."""

    value: float
    low: float
    high: float
    tasks: int

    @property
    def verdict(self) -> Verdict:
        if self.low > 0:
            return "higher"
        if self.high < 0:
            return "lower"
        return "can't tell"


def difference(
    base: Mapping[str, Sequence[float]], other: Mapping[str, Sequence[float]]
) -> Difference | None:
    """How much higher ``other`` is, or ``None`` when no task ran twice on both sides."""
    shared = [task for task in base if len(base[task]) >= 2 and len(other.get(task, ())) >= 2]
    if not shared:
        return None
    value = fmean(fmean(other[task]) - fmean(base[task]) for task in shared)
    # The spread is pooled over the tasks. A task that gave the same result every time would
    # otherwise count as certain, which a few repeats can't show.
    freedom = sum(len(side[task]) - 1 for task in shared for side in (base, other))
    pooled = (
        sum(
            (len(side[task]) - 1) * variance(side[task])
            for task in shared
            for side in (base, other)
        )
        / freedom
    )
    error = math.sqrt(
        pooled * sum(1 / len(base[task]) + 1 / len(other[task]) for task in shared)
    ) / len(shared)
    reach = t95(freedom) * error
    return Difference(value, value - reach, value + reach, len(shared))


def ratio(
    base: Mapping[str, Sequence[float]], other: Mapping[str, Sequence[float]]
) -> Difference | None:
    """How ``other`` relates to ``base`` as a share: 0.2 is a fifth more. For cost and time."""

    def logs(side: Mapping[str, Sequence[float]]) -> dict[str, list[float]]:
        return {
            task: [math.log(value) for value in values if value > 0]
            for task, values in side.items()
        }

    found = difference(logs(base), logs(other))
    if found is None:
        return None
    return Difference(
        math.expm1(found.value), math.expm1(found.low), math.expm1(found.high), found.tasks
    )


def t95(freedom: int) -> float:
    """The two-sided 95% point of Student's t, by the Cornish-Fisher expansion."""
    if freedom < 1:
        raise ValueError("there is nothing to measure the spread with")
    if freedom < 4:
        return {1: 12.706, 2: 4.303, 3: 3.182}[freedom]
    z = Z95
    first = (z**3 + z) / 4
    second = (5 * z**5 + 16 * z**3 + 3 * z) / 96
    return z + first / freedom + second / freedom**2
