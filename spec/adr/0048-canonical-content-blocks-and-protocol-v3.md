---
type: Architecture Decision Record
title: "ADR-0048: Canonical content blocks, opaque provider payloads, and protocol schema v3"
description: "Assistant and tool messages carry ordered content blocks with opaque provider state; model.response deduplicates the stored reply through reply_blob, reports reasoning tokens, and moves to event schema and SDK API version 3 with encoder version 6."
tags: [spec, adr, protocol, providers]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T16:00:00Z" }
---

# ADR-0048: Canonical content blocks, opaque provider payloads, and protocol schema v3

**Status**: Accepted
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amended by**: [ADR-0049](0049-tool-after-redaction-faults-and-inline-replies.md) · [ADR-0052](0052-sdk-contract-shape.md) · [ADR-0063](0063-provider-apis-and-thinking.md)

## Context

The canonical transcript was shaped like Chat Completions: an assistant message
had a single `content` string, optional `reasoning` string, and separate tool
calls; a tool result was one string; and `model.response` stored the reply twice
in `text`/`reasoning`/`tool_calls` and again in `raw_blob`. Providers with
signed thinking or provider-specific tool-call state could not round-trip their
opaque payloads, and replayed `model.response` records could not reconstruct an
ordered interleaving of reasoning, text, and tool calls. This was ARCH-11 and PERF-6 from the 2026-12-19 code review.

Provider reasoning details also carry a token count that the TUI and inspect
surfaces need (`S417`), and tool results can contain multiple text parts and an
error flag that Chat Completions cannot express.

## Decision

### Ordered content blocks

`Message::Assistant` carries ordered `AssistantBlock`s: `Text { text }`,
`Reasoning { text, opaque }`, and `ToolCall(ToolCall)`, where `ToolCall` carries
`call_id`, `name`, `arguments_raw`, and an optional opaque provider payload.
`Message::Tool` carries `tool_call_id`, `content: Vec<ContentPart>`, and
`is_error`. `ContentPart` stays `#[non_exhaustive]`. A message with a `reasoning`
block reduces to the legacy `reasoning` view, and legacy `content`/`reasoning`/
`tool_calls` JSON still deserializes into ordered blocks.

The canonical transcript is Servo's own; providers encode it and return opaque
values only through the explicit `opaque` fields. A provider that cannot
preserve opaque state omits it rather than failing; encoders ignore fields the
wire cannot express.

### `model.response` schema v3 and `reply_blob`

`EVENT_SCHEMA_VERSION` and the SDK `API_VERSION` are both `3`, and
`MIN_EVENT_SCHEMA_VERSION` stays `1`. `model.response` carries ordered
`blocks`, `finish_reason`, `usage` (including optional `reasoning_tokens`),
`thought_ms`, `latency_ms`, `interrupted`, and `reply_blob` — the single stored
reply artifact. `reply_blob` keeps a legacy `raw_blob` alias; `text`/`reasoning`/
`tool_calls` remain readable on pre-v3 logs and are derived for callers, not
stored twice. `reasoning_tokens` decodes from
`usage.completion_tokens_details.reasoning_tokens` and is absent when the
provider reports no split; surfaces show it beside the reasoning duration when
present.

Event readers upgrade `warning` to `session.warning`, `tools: false` to
`no_tools: true`, legacy `model.response` shapes to ordered blocks, and preserve
unknown event types as `Unknown { type, raw }`.

### Encoder version 6

The Chat Completions encoder version is `6`; versions 1 through 6 remain
accepted for replay and are frozen. Version 5 refuses `n > 1`. Version 6 flattens
a tool result's multiple text parts into one string and ignores `is_error`
because Chat Completions has no field for either; later versions are refused
until added.

## Alternatives Considered

- **Keep Chat Completions-shaped strings and store provider state in
  `raw_blob` only:** rejected; it cannot represent ordered reasoning/text/tool
  blocks, provider signatures, or multi-part tool results, and duplicates the
  reply.
- **Add fields without bumping schema and API versions:** rejected; older
  readers would silently drop ordered blocks and opaque state, and external
  plugins need an explicit compatibility boundary.
- **Rewrite the Chat Completions encoder in place:** rejected; replay of stored
  requests requires frozen per-version encoders.

## Consequences

- The transcript round-trips signed reasoning and provider tool-call state when
  a provider supplies it.
- `model.response` records are smaller and no longer duplicate reply content;
  pre-v3 logs remain readable and canonicalize to blocks on load.
- External plugins built against SDK API version 2 must move to version 3.
- Encoder versions 1–6 are frozen; a wire shape change adds version 7 rather
  than mutating an existing encoder.
