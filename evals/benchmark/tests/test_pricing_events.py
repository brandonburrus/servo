from decimal import Decimal

import pytest

from servo_bench.events import (
    TurnCompletion,
    parse_completion_jsonl,
    parse_completion_lines,
    parse_usage_jsonl,
    parse_usage_lines,
)
from servo_bench.pricing import (
    CANONICAL_MODEL,
    UnknownModelError,
    normalize_model,
    pricing_for_model,
    resolve_model,
)


def test_model_resolution_accepts_canonical_name_and_alias() -> None:
    canonical, pricing = resolve_model("openai/gpt-6.2-sol")
    assert canonical == CANONICAL_MODEL
    assert resolve_model("gpt-6.2-sol")[0] == CANONICAL_MODEL
    assert normalize_model("  gpt-6.2-sol  ") == CANONICAL_MODEL
    assert pricing.input_per_mtok == Decimal("2.00")
    assert pricing.cached_input_per_mtok == Decimal("0.10")
    assert pricing.output_per_mtok == Decimal("10.00")


def test_unknown_model_lists_supported_models() -> None:
    with pytest.raises(UnknownModelError, match="openai/gpt-6.2-sol"):
        resolve_model("other/model")


def test_fixed_pricing_and_cached_clamp() -> None:
    pricing = pricing_for_model("gpt-6.2-sol")
    assert pricing.cost_usd(
        input_tokens=1_000_000,
        cached_tokens=0,
        output_tokens=0,
    ) == Decimal("2.000000")
    assert pricing.cost_usd(
        input_tokens=1_000_000,
        cached_tokens=1_000_000,
        output_tokens=0,
    ) == Decimal("0.100000")
    assert pricing.cost_usd(
        input_tokens=1_500_000,
        cached_tokens=500_000,
        output_tokens=200_000,
    ) == Decimal("4.050000")
    assert pricing.cost_usd(
        input_tokens=1_000_000,
        cached_tokens=2_000_000,
        output_tokens=0,
    ) == Decimal("0.100000")
    assert pricing.cost_usd(input_tokens=1, cached_tokens=0, output_tokens=1) == Decimal("0.000012")
    assert pricing.cost_usd(input_tokens=-5, cached_tokens=-1, output_tokens=-2) == Decimal(
        "0.000000"
    )
    assert pricing.to_dict() == {
        "input_per_mtok": 2.0,
        "cached_input_per_mtok": 0.1,
        "output_per_mtok": 10.0,
    }


def test_usage_parser_sums_model_responses_and_ignores_bad_lines() -> None:
    lines = [
        "# not json",
        "",
        '{"type":"model.response","usage":{"input_tokens":10,"cached_tokens":2,"output_tokens":3}}',
        '{"type":"turn.finished","reason":"completed"}',
        '{"seq":2,"payload":{"type":"model.response","usage":{"input_tokens":5,"output_tokens":7}}}',
        '{"type":"model.response","usage":{"input_tokens":"bad","output_tokens":1}}',
        '{"type":"model.response","usage":{"input_tokens":4,"cached_tokens":-1,"output_tokens":1}}',
        "[]",
        "{",
    ]
    usage = parse_usage_lines(lines)
    assert usage.input_tokens == 15
    assert usage.cached_tokens == 2
    assert usage.output_tokens == 10
    assert usage.responses == 2

    nested = parse_usage_jsonl(
        '{"payload":{"type":"model.response","usage":{"input_tokens":1,'
        '"cached_tokens":1,"output_tokens":2}}}'
    )
    assert nested.input_tokens == 1
    assert nested.cached_tokens == 1
    assert nested.output_tokens == 2
    assert nested.responses == 1


def test_completion_parser_reads_turn_finished_events() -> None:
    lines = [
        "# not json",
        "",
        '{"seq":4,"type":"turn.finished","turn_id":"turn-1","reason":"completed"}',
        '{"type":"turn.finished","turn_id":"turn-2","reason":"interrupted",'
        '"stopped_by":{"plugin":"jobs","reason":"signal"}}',
        '{"payload":{"type":"turn.finished","turn_id":"turn-3","reason":"error"}}',
        '{"type":"turn.finished","reason":"completed","stopped_by":{"plugin":1}}',
        '{"type":"turn.finished","reason":""}',
        '{"type":"turn.finished"}',
        '{"type":"model.response","usage":{"input_tokens":1,"output_tokens":1}}',
        "[]",
        "{",
    ]
    assert parse_completion_lines(lines) == [
        TurnCompletion(reason="completed", turn_id="turn-1"),
        TurnCompletion(
            reason="interrupted",
            turn_id="turn-2",
            stopped_by={"plugin": "jobs", "reason": "signal"},
        ),
        TurnCompletion(reason="error", turn_id="turn-3"),
        TurnCompletion(reason="completed"),
    ]
    nested = parse_completion_jsonl(
        '{"payload":{"type":"turn.finished","turn_id":"turn-4","reason":"stopped"}}'
    )
    assert nested == [TurnCompletion(reason="stopped", turn_id="turn-4")]
