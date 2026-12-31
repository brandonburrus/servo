"""What `servo usage --json` says about a whole Servo home."""

from __future__ import annotations

import json
from typing import Any

# What a record keeps of it.
NUMBERS = ("cost_usd", "input_tokens", "cached_tokens", "output_tokens", "requests", "sessions")


def read_usage(text: str | bytes) -> dict[str, Any] | None:
    try:
        total = json.loads(text)
    except ValueError:
        return None
    used = dict(total["total"])
    # A cost that leaves requests out is not one.
    if total["unpriced_requests"] or total["no_usage_requests"] or not total["scope"]["sessions"]:
        used["cost_usd"] = None
    used["sessions"] = total["scope"]["sessions"]
    return used
