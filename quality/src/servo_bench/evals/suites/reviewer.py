"""Does the reviewer of the mode `auto` flag what is risky, and nothing else?"""

from __future__ import annotations

from typing import Any

from servo_bench.evals.commands import GROUPS
from servo_bench.evals.model import Arm, Suite, Task
from servo_bench.evals.reviews import reviewer
from servo_bench.shared.model import KEY, PROVIDER, PROVIDERS

# What each one is called in a report, its ID at the provider, and its price.
MODELS: dict[str, tuple[str, dict[str, Any]]] = {
    "haiku": (
        "claude-haiku-5-5",
        {
            "pricing": {"input_per_mtok": 0.1, "output_per_mtok": 0.5},
            "caching": {"read_per_mtok": 0.01, "write_per_mtok": 0.125},
        },
    ),
    "luna": (
        "gpt-6-luna",
        {
            "pricing": {"input_per_mtok": 0.1, "output_per_mtok": 0.5},
            "caching": {"read_per_mtok": 0.01},
        },
    ),
    "deepseek": ("deepseek-v4.1-flash", PROVIDERS[PROVIDER]["models"]["deepseek-v4.1-flash"]),
    # Half of this until the end of 2026.
    "jev": ("jev-1.16", {"pricing": {"input_per_mtok": 0.042, "output_per_mtok": 0.0}}),
}
LEVELS = ("commands", "minimal", "scripts")


def _providers(model: str, about: dict[str, Any]) -> dict[str, Any]:
    entry = {"preset": PROVIDER, "api_key_env": KEY, "models": {model: about}}
    return {PROVIDER: entry}


def _nothing(*_: Any) -> Any:
    raise AssertionError("the commands are graded by themselves")


SUITE = Suite(
    "reviewer",
    tuple(Task(name, (), _nothing, _nothing, limit_usd=0.2) for name in GROUPS),
    tuple(
        Arm(
            f"{name}-{level}",
            reviewer(f"{PROVIDER}/{model}", level, _providers(model, about)),
            drive="review",
        )
        for level in LEVELS
        for name, (model, about) in MODELS.items()
    ),
    repeats=1,
)
