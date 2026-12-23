---
type: Architecture Decision Record
title: "ADR-0004: OpenAI-compatible Chat Completions is the only provider in core"
description: "One provider implementation in core: OpenAI-compatible Chat Completions."
tags: [spec, adr]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# ADR-0004: OpenAI-compatible Chat Completions is the only provider in core

**Status**: Superseded by [ADR-0066](0066-provider-apis-are-built-into-core.md)
**Date**: 2026-12-08
**Deciders**: @brandonburrus
**Amended by**: [ADR-0063](0063-provider-apis-and-thinking.md)

## Context

Servo must work with frontier models from several vendors, but the core must stay minimal. Most vendors and gateways (OpenAI, OpenRouter, LiteLLM, vLLM, Ollama, Azure, GitHub Models) expose an OpenAI-compatible `/v1/chat/completions` endpoint with tool calling. Anthropic's Messages API and OpenAI's Responses API offer features Chat Completions lacks, such as explicit cache control, encrypted reasoning items, and server state.

## Decision

`servo-core` ships one provider, `chat-completions`, the OpenAI-compatible Chat Completions wire format, configurable by base URL, model, key variable, and extra body fields. Anthropic Messages, OpenAI Responses, and any others are provider plugins behind the same `Provider` trait (`F9`).

## Alternatives Considered

### Multi-provider core
- **Pros**: Best-in-class features per vendor out of the box.
- **Cons**: The core grows with each vendor's API churn. Request normalization lands in the core.
- **Why rejected**: It conflicts with the minimal core, and the provider trait already makes vendors pluggable.

### OpenAI Responses API as the core protocol
- **Pros**: Newer OpenAI features and stateful conversations.
- **Cons**: Few non-OpenAI endpoints implement it. Server-side state undermines the local, byte-exact log.
- **Why rejected**: It narrows endpoint compatibility, which is the point of the core provider.

### Chat Completions only (chosen)
- **Pros**: The widest compatibility with one implementation. Stateless requests are fully reproducible from the local log. Matches FreeHand's eval setup.
- **Cons**: Vendor-specific features need a plugin. Prompt caching and reasoning control vary by gateway and must go through `extra_body`. "Compatible" endpoints differ in streaming and tool-call edge cases.

## Consequences

- **Easier**: Evals and tests run against one mock protocol. Any gateway works on day one.
- **Harder**: Using Anthropic models directly, with full features, waits for the provider plugin or goes through a gateway.
- **Follow-ups**: The `Provider` trait with deterministic `encode` (for log verification); Anthropic and Responses provider plugins (`F9`).

## Revisit When

- The owner's daily-driver model is only reachable at full capability through a non-Chat-Completions API, and the plugin path proves insufficient.
- Major gateways drop Chat Completions tool calling or stop maintaining it.

## Related

[Tech spec: Providers](../tech/providers.md#providers) · [ADR-0001](0001-single-bash-tool-progressive-disclosure.md)
