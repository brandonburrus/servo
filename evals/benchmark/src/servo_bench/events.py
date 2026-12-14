"""Servo JSONL event parsing helpers."""

from __future__ import annotations

import json
from collections.abc import Iterable, Mapping
from dataclasses import dataclass
from typing import Any

SERVO_JSONL = "servo.jsonl"
SERVO_STDERR = "servo.stderr"
SERVO_EXIT_CODE = "servo.exit_code"


@dataclass(frozen=True)
class TokenUsage:
    """Token usage summed from one or more Servo model responses."""

    input_tokens: int = 0
    cached_tokens: int = 0
    output_tokens: int = 0
    responses: int = 0

    def __add__(self, other: TokenUsage) -> TokenUsage:
        return TokenUsage(
            input_tokens=self.input_tokens + other.input_tokens,
            cached_tokens=self.cached_tokens + other.cached_tokens,
            output_tokens=self.output_tokens + other.output_tokens,
            responses=self.responses + other.responses,
        )


@dataclass(frozen=True)
class TurnCompletion:
    """One ``turn.finished`` event, recording why the turn ended."""

    reason: str
    turn_id: str | None = None
    stopped_by: dict[str, str] | None = None


def _event_source(record: Mapping[str, Any], event_type_name: str) -> Mapping[str, Any] | None:
    event_type = record.get("type")
    source: Mapping[str, Any] = record
    payload = record.get("payload")
    if isinstance(payload, Mapping):
        source = payload
        event_type = payload.get("type", event_type)
    if event_type != event_type_name:
        return None
    return source


def _non_negative_int(mapping: Mapping[str, Any], key: str) -> int | None:
    if key not in mapping:
        return None
    value = mapping[key]
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        return None
    return value


def _usage_from_record(record: Mapping[str, Any]) -> TokenUsage | None:
    source = _event_source(record, "model.response")
    if source is None:
        return None

    usage = source.get("usage")
    if not isinstance(usage, Mapping) and source is not record:
        usage = record.get("usage")
    if not isinstance(usage, Mapping):
        return None

    input_tokens = _non_negative_int(usage, "input_tokens")
    output_tokens = _non_negative_int(usage, "output_tokens")
    if input_tokens is None or output_tokens is None:
        return None
    cached_value = usage.get("cached_tokens")
    if cached_value is None:
        cached_tokens = 0
    else:
        cached_tokens = _non_negative_int(usage, "cached_tokens")
        if cached_tokens is None:
            return None
    return TokenUsage(
        input_tokens=input_tokens,
        cached_tokens=cached_tokens,
        output_tokens=output_tokens,
        responses=1,
    )


def _completion_from_record(record: Mapping[str, Any]) -> TurnCompletion | None:
    source = _event_source(record, "turn.finished")
    if source is None:
        return None

    turn_reason = source.get("reason", record.get("reason"))
    if not isinstance(turn_reason, str) or not turn_reason:
        return None

    turn_id = source.get("turn_id", record.get("turn_id"))
    if not isinstance(turn_id, str) or not turn_id:
        turn_id = None

    stopped_raw = source.get("stopped_by", record.get("stopped_by"))
    stopped_by: dict[str, str] | None = None
    if isinstance(stopped_raw, Mapping):
        plugin = stopped_raw.get("plugin")
        stop_reason = stopped_raw.get("reason")
        if isinstance(plugin, str) and isinstance(stop_reason, str):
            stopped_by = {"plugin": plugin, "reason": stop_reason}

    return TurnCompletion(reason=turn_reason, turn_id=turn_id, stopped_by=stopped_by)


def parse_usage_lines(lines: Iterable[str]) -> TokenUsage:
    """Sum ``model.response`` usage from Servo JSONL lines, ignoring bad lines."""
    total = TokenUsage()
    for line in lines:
        text = line.strip()
        if not text:
            continue
        try:
            record = json.loads(text)
        except (json.JSONDecodeError, TypeError):
            continue
        if not isinstance(record, Mapping):
            continue
        usage = _usage_from_record(record)
        if usage is not None:
            total = total + usage
    return total


def parse_usage_jsonl(text: str) -> TokenUsage:
    """Sum ``model.response`` usage from Servo JSONL text."""
    return parse_usage_lines(text.splitlines())


def parse_completion_lines(lines: Iterable[str]) -> list[TurnCompletion]:
    """Collect ``turn.finished`` completions from Servo JSONL lines."""
    completions: list[TurnCompletion] = []
    for line in lines:
        text = line.strip()
        if not text:
            continue
        try:
            record = json.loads(text)
        except (json.JSONDecodeError, TypeError):
            continue
        if not isinstance(record, Mapping):
            continue
        completion = _completion_from_record(record)
        if completion is not None:
            completions.append(completion)
    return completions


def parse_completion_jsonl(text: str) -> list[TurnCompletion]:
    """Collect ``turn.finished`` completions from Servo JSONL text."""
    return parse_completion_lines(text.splitlines())
