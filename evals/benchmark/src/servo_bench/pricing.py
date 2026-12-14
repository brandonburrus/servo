"""Fixed model pricing for the benchmark harness.

Rates are deliberately fixed in the harness rather than read from Servo's
product pricing configuration. A benchmark run compares the same priced model
over time; the fixed rates make that comparison stable.
"""

from __future__ import annotations

from dataclasses import dataclass
from decimal import ROUND_HALF_UP, Decimal

CANONICAL_MODEL = "openai/gpt-6.2-sol"
SUPPORTED_MODELS = (CANONICAL_MODEL,)

_MICRO_USD = Decimal("0.000001")
_MTOK = Decimal(1_000_000)


class UnknownModelError(ValueError):
    """Raised when a model has no fixed benchmark price entry."""


@dataclass(frozen=True)
class Pricing:
    """Fixed USD rates per million tokens."""

    input_per_mtok: Decimal
    cached_input_per_mtok: Decimal
    output_per_mtok: Decimal

    def cost_usd(
        self,
        *,
        input_tokens: int | None,
        cached_tokens: int | None,
        output_tokens: int | None,
    ) -> Decimal:
        """Return the run cost in USD, rounded to six decimal places.

        ``input_tokens`` includes cached tokens; self-reported cached counts
        are clamped to the input count so the non-cached portion is never
        negative.
        """
        input_count = max(int(input_tokens or 0), 0)
        cached_count = min(max(int(cached_tokens or 0), 0), input_count)
        output_count = max(int(output_tokens or 0), 0)
        cost = (
            Decimal(input_count - cached_count) * self.input_per_mtok
            + Decimal(cached_count) * self.cached_input_per_mtok
            + Decimal(output_count) * self.output_per_mtok
        ) / _MTOK
        return cost.quantize(_MICRO_USD, rounding=ROUND_HALF_UP)

    def to_dict(self) -> dict[str, float]:
        return {
            "input_per_mtok": float(self.input_per_mtok),
            "cached_input_per_mtok": float(self.cached_input_per_mtok),
            "output_per_mtok": float(self.output_per_mtok),
        }


_PRICING: dict[str, Pricing] = {
    CANONICAL_MODEL: Pricing(
        input_per_mtok=Decimal("2.00"),
        cached_input_per_mtok=Decimal("0.10"),
        output_per_mtok=Decimal("10.00"),
    ),
}

_ALIASES: dict[str, str] = {
    "gpt-6.2-sol": CANONICAL_MODEL,
}


def _unsupported(model: str) -> UnknownModelError:
    supported = ", ".join(SUPPORTED_MODELS)
    aliases = ", ".join(sorted(_ALIASES))
    return UnknownModelError(
        f"unsupported model {model!r}; supported models: {supported}; accepted aliases: {aliases}"
    )


def normalize_model(model: str) -> str:
    """Resolve an accepted model name or alias to its canonical selector."""
    candidate = model.strip()
    canonical = _ALIASES.get(candidate, candidate)
    if canonical not in _PRICING:
        raise _unsupported(model)
    return canonical


def resolve_model(model: str) -> tuple[str, Pricing]:
    """Return the canonical model name and its fixed pricing."""
    canonical = normalize_model(model)
    return canonical, _PRICING[canonical]


def pricing_for_model(model: str) -> Pricing:
    """Return fixed pricing for a canonical model or accepted alias."""
    return resolve_model(model)[1]
