---
type: Architecture Decision Record
title: "ADR-0063: Four more provider APIs, with thinking sent back only while it is valid"
description: "Adds messages, responses, interactions, and generate_content encoders, chooses the API by model on gateways, leaves out thinking that a switch or a context edit made invalid, and switches to backup models for outages."
tags: [spec, adr, providers]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0063: Four more provider APIs, with thinking sent back only while it is valid

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0004](0004-chat-completions-only-core.md) · [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0048](0048-canonical-content-blocks-and-protocol-v3.md)
**Amended by**: [ADR-0064](0064-auto-refuses-first.md) · [ADR-0089](0089-provider-apis-are-built-into-core.md)

## Context

Servo speaks only `chat_completions`. Through it, Claude, GPT, and Gemini models lose some of
their thinking, caching, and file support.

Two findings from the providers' documentation on 2026-12-22 shape how:

- **Google has two APIs.** It recommends Interactions for new work and still supports
  `generateContent`, which gateways serve.
- **Newer Claude models tie thinking to everything before it.** Changing the system prompt or an
  earlier message makes later thinking invalid, and Opus 5.6, Sonnet 5.6, and others answer
  with a 400. Google asks for the reverse: a call in the current turn that has lost its signature
  is a 400, whatever was edited. Servo's main way of managing context is editing earlier messages
  ([ADR-0019](0019-model-managed-context-by-edits-and-priority-selection.md)), so without care
  one `context drop` would fail every request after it.

## Decision

1. **Add four APIs**: `messages`, `responses`, `interactions`, and `generate_content`. They are
   built into core beside `chat_completions`
   ([ADR-0089](0089-provider-apis-are-built-into-core.md)).
2. **A provider entry can choose its API by model**, so a gateway serves each model over its
   maker's API.
3. **Thinking is sent back only while it is valid**, by each API's own rule: always to a provider
   and model that can read it, and on `messages` only when nothing before it has changed. Each
   request records a digest of the conversation it sent, and that comparison decides.
4. **Nothing is stored by the provider.**
5. **A backup model takes over for outages**, after the ordinary retries, and the session stays on
   it until the owner chooses or resumes.

[Provider APIs](../tech/provider-apis.md) and [provider setup](../tech/provider-setup.md) are the
full contracts.

## Alternatives Considered

### Ask Claude to drop invalid thinking itself
- **Pros**: one request field; no tracking.
- **Cons**: a beta feature of one provider, and what was dropped is not in Servo's record of the
  request.
- **Why rejected**: Servo can tell from its own log what is still valid.

### Track which edits invalidate thinking
- **Pros**: no digest to record.
- **Why rejected**: edits are only one cause. A redacted secret, a hook, or a changed tool
  description does the same, and a missed cause fails every later request.

### Stop editing earlier messages
- **Pros**: thinking and the cache stay whole.
- **Why rejected**: model-managed context is central to Servo. Losing some thinking is a cost of
  an edit, as losing the cache already is.

### `chat_completions` for every model on a gateway
- **Why rejected**: the owner chose each maker's API, which keeps thinking and caching.

### Only Interactions for Google
- **Why rejected**: models on some gateways are served only through `generateContent`.

### Return to the main model as soon as it recovers
- **Why rejected**: each switch starts with an empty cache, and a provider that comes and goes
  would cause many.

## Consequences

- **Easier**: each model works as its maker intends, and an outage does not stop the work.
- **Harder**: five encoders to keep current. Mocks cannot notice a provider's change, so the owner
  tries each API by hand.
- **An edit costs more on some models**, since it drops thinking as well as the cache.
- **Published types change**: text can carry provider data, stream deltas name their block, and a
  request carries more of what an encoder needs. Provider data does not name its source, because
  the log already records who produced it. The first two are made, with the text and reasoning
  variants holding structs so a later field breaks no plugin; what a request carries can be added
  at any time ([provider APIs](../tech/provider-apis.md#contract-changes)).

## Revisit When

- Google ends `generateContent`, or gateways move to Interactions.
- A provider lets thinking survive an edit.

## Related

[Tech spec: Providers](../tech/providers.md) · [ADR-0053](0053-discover-models-and-capabilities.md) · [Roadmap: F9](../ROADMAP.md)

Sources: [Claude prefix checks](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks) · [Google migration guide](https://aistudio.google.com/docs/migrate-to-interactions) · [Google thought signatures](https://aistudio.google.com/docs/thought-signatures) · [OpenAI reasoning](https://developers.openai.com/api/docs/guides/reasoning)
