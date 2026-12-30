"""What a run may use, and when it has to stop."""

from __future__ import annotations

import json
import threading
import urllib.request
from collections.abc import Callable
from dataclasses import dataclass

USAGE_URL = "https://opencode.ai/inference/go/v1/usage"


class Exhausted(Exception):
    """Nothing more may be started."""


@dataclass(frozen=True)
class Meters:
    """How much of a subscription is used, in percent."""

    rolling: int
    weekly: int
    monthly: int


def read_meters(key: str, *, url: str = USAGE_URL, timeout: float = 20) -> Meters:
    request = urllib.request.Request(
        url, headers={"Authorization": f"Bearer {key}", "User-Agent": "servo-evals/1"}
    )
    with urllib.request.urlopen(request, timeout=timeout) as answer:
        usage = json.load(answer)["usage"]
    return Meters(*(int(usage[name]["percent"]) for name in ("rolling", "weekly", "monthly")))


class Allowance:
    """Counts what trials use and refuses the next one before a limit could be passed.

    A trial is reserved at its own limit, and what it really cost takes its place after it.
    With ``meters``, the subscription is asked too, because others use it at the same time.
    """

    def __init__(
        self,
        total_usd: float,
        *,
        meters: Callable[[], Meters] | None = None,
        month_share: int = 5,
        most_rolling: int = 80,
        most_weekly: int = 90,
    ) -> None:
        self._total = total_usd
        self._meters = meters
        self._month_share = month_share
        self._most_rolling = most_rolling
        self._most_weekly = most_weekly
        self._start: Meters | None = None
        self._spent = 0.0
        self._reserved = 0.0
        self._lock = threading.Lock()

    @property
    def spent(self) -> float:
        return self._spent

    def month_used(self) -> str:
        """What the subscription's own meter says since the first trial, others' use included."""
        if self._meters is None or self._start is None:
            return ""
        now, start = self._meters(), self._start
        return (
            f"Subscription: {start.monthly}% of the month before, {now.monthly}% now "
            f"({now.weekly}% of the week, {now.rolling}% of the 5 hours)"
        )

    def add_spent(self, cost: float) -> None:
        with self._lock:
            self._spent += cost

    def reserve(self, limit: float) -> None:
        with self._lock:
            if self._spent + self._reserved + limit > self._total + 1e-9:
                raise Exhausted(
                    f"the next trial could pass the limit of ${self._total:.2f}; "
                    f"${self._spent:.2f} is used"
                )
            if self._meters is not None:
                self._look(self._meters())
            self._reserved += limit

    def settle(self, limit: float, cost: float | None) -> None:
        """A trial is over. One whose cost is unknown counts as its whole limit."""
        with self._lock:
            self._reserved -= limit
            self._spent += limit if cost is None else cost

    def _look(self, now: Meters) -> None:
        if self._start is None:
            self._start = now
        used = now.monthly - self._start.monthly
        if used >= self._month_share:
            raise Exhausted(f"{used}% of the month's subscription is used")
        if now.rolling >= self._most_rolling:
            raise Exhausted(f"{now.rolling}% of the 5 hour window is used; go on after it resets")
        if now.weekly >= self._most_weekly:
            raise Exhausted(f"{now.weekly}% of the week is used; go on after it resets")
