---
type: Architecture Decision Record
title: "ADR-0041: Capabilities are declared in config or read from the catalog, never probed"
description: A model's capabilities come from config first, then the models.dev catalog cache per model, then a default that sends; Servo never probes an endpoint to learn them.
tags: [spec, adr, providers, config]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-18T00:00:00Z" }
---

# ADR-0041: Capabilities are declared in config or read from the catalog, never probed

**Status**: Accepted
**Date**: 2026-12-18
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md)
**Amended by**: [ADR-0053](0053-discover-models-and-capabilities.md)

## Context

[ADR-0004](0004-chat-completions-only-core.md) keeps one provider in core, the
OpenAI-compatible Chat Completions encoder, and expects it to talk to many endpoints
that each implement a different subset of that API.
[ADR-0011](0011-config-shape-and-trust.md) made a model's `capabilities` explicit
configuration, authoritative when declared, and said unconfigured endpoint
capabilities would be "sniffed once per endpoint and recorded rather than
re-guessed per reply". `F112` is the work that has to decide what that sentence means:
the system role (`system` or `developer`), the shape reasoning is echoed back in, the
request knobs an endpoint accepts (`tool_choice`, `parallel_tool_calls`,
`response_format`, `strict` tool schemas, `max_completion_tokens`, `seed`), and the
kinds of input part a model takes (now including audio).

Three facts decide it.

1. **There is nothing to sniff safely.** Chat Completions has no capability endpoint.
   A gateway that does not know a field usually accepts and ignores it, so a
   successful probe request proves nothing; one that rejects it answers with a 400 whose
   wording differs per gateway. A probe is also a billed request the person did not ask
   for, sent to an endpoint the person may not have wanted to hear from yet.
2. **The encoder must stay deterministic.** `encode` returns the same bytes for the
   same request and encoder version, and `servo session inspect request` replays the
   stored request through the same encoder and compares the body hash. A capability
   that was learned at runtime and lives outside the log changes bytes with no record of
   why, so a replay reports a mismatch ([providers](../tech/providers.md)).
3. **The models.dev catalog already ships and is already cached.** `S456` fetches it at
   most once a day into a cache under the servo home, in a background task that never
   delays or fails a turn, and a session reads only that file. It lists per model the
   field reasoning arrives in (`interleaved.field`), the input modalities, and whether
   tool calling and structured output are supported. It lists nothing about the
   `developer` role, `tool_choice`, `parallel_tool_calls`, `strict`, `seed`, or
   `max_completion_tokens`.

## Decision

The owner decided one rule for every capability.

**A capability is declared in config, or read per model from the models.dev catalog
cache, or defaulted. Servo never probes or learns it from the endpoint. Unknown means
sent. A declaration always wins.**

1. **Precedence is declared, then catalog, then default.** The declaration is the
   `capabilities` key at the model level, else the provider level (a model's value
   replaces its provider's, as `parts` and `reasoning.efforts` already do). The catalog
   fact is read for the configured provider and model through the same
   provider-then-agreement lookup `S456` uses for a context window. The default is the
   behavior that exists today: `system` role, the echo of `reasoning_content` thoughts
   and no others, every part kind, no knob sent, nothing refused on declaration grounds.
2. **Unknown means sent.** A capability that neither config nor the catalog speaks to
   is not refused and not withheld. This is how an undeclared `capabilities.parts`
   already behaves (every kind is sent), and it is the only choice that cannot break a
   working configuration by adding a feature. The cost is that the endpoint, not Servo,
   refuses what it does not support, and the error it returns reaches the person
   unchanged.
3. **A request knob is refused at config load, not at the first request.** A configured
   `request` knob is refused when a declaration or a catalog fact says the model lacks
   it: `request_params` declared and missing the knob, the catalog's `tool_call: false`
   for the tool knobs, its `structured_output: false` for a JSON `response_format`. A knob the
   configuration does not name sends nothing.
4. **The resolved result rides the recorded request.** The session resolves a model's
   capabilities when it builds the model's profile, copies the encoder-visible ones
   onto `ModelRequest` as a `dialect`, and `model.request` records it. The encoder reads
   only the request, never the config or the cache, so the bytes it produces replay
   whatever the cache says at replay time. This is the same route `cache_markers`
   takes.
5. **The catalog cache gains per-model facts.** The cache keeps a `facts` map beside its
   `windows` and `prices` ([ADR-0031](0031-price-from-config-then-catalog-and-price-the-cache.md)): the reasoning field, `tool_call`, `structured_output`, and audio input. A
   cache written before the facts existed counts as stale and refreshes once, under the
   same once-a-day rule. A session still reads only the cache and never waits on the
   network. The fetch is skipped only when config states everything the catalog would
   supply for the default model: its window, its price, and each capability the catalog
   has a fact for.

The catalog covers little of this surface: only the reasoning echo shape and the audio
input kind have a catalog fact, `structured_output` is loosely defined, and the rest is
declared-only. That is the honest scope of the rule, not a gap in it: a field with no
published fact is declared, or sent.

## Alternatives Considered

### Probe each endpoint with a throwaway request and cache the result
- **Pros**: no configuration; learns what a self-hosted or unlisted model does.
- **Cons**: a billed request nobody asked for, sent to an endpoint that may reject or
  rate-limit it; a gateway that ignores an unknown field answers success, so the probe
  proves nothing; the cache is state outside the log, so replay cannot reproduce it.
- **Why rejected**: the probe cannot distinguish "supported" from "ignored", which is
  the only distinction that matters.

### Learn from the endpoint's errors and adapt
- **Pros**: spends nothing extra; the first real failure teaches the encoder.
- **Cons**: the first request that uses a knob fails visibly, and the wording of a 400
  differs per gateway, so the parse is a list of special cases that rots. An adaptation
  made mid-session changes the bytes of later requests with no event naming why, so the
  prefix cache breaks and a replay disagrees.
- **Why rejected**: it trades a one-time declaration for a permanent heuristic and an
  unreproducible request, which is the failure ADR-0011 meant to avoid when it said not
  to re-guess per reply.

### Declared only, no catalog
- **Pros**: one source of truth; no cache schema change; nothing to go stale.
- **Cons**: every model that the catalog already describes needs hand-written
  configuration for the reasoning echo shape and audio input, and a wrong or missing
  declaration is silent until the endpoint rejects the request.
- **Why rejected**: the catalog is already fetched, cached, and offline-tolerant, and it
  answers two of these questions correctly for most hosted models. Declared still wins,
  so the catalog is only ever a default a person can override.

## Consequences

- **Easier**: every capability has one precedence rule and one place to read it, and
  a replay is independent of the cache and the network. A configuration that worked
  before keeps working, because every new default sends what was sent. Reading a second
  spelling of the thought is not a reason to start sending it: with no declared or
  cataloged echo, a thought that arrived as `reasoning` is recorded and shown but not
  sent back, so the reply records which field it arrived in (`reasoning_field`), and a
  log without the mark holds only `reasoning_content`.
- **Harder**: an unlisted or self-hosted model with an unusual dialect needs a
  declaration. The catalog cache schema grows, and its provider-then-agreement lookup
  now serves two kinds of fact.
- **Narrower than the roadmap first promised.** Slices `S421`, `S424`, and `S425` once
  said unconfigured capabilities were "sniffed once per endpoint and cached". They now
  say read from the catalog per model, which covers fewer fields, and the rest are
  declared-only. The roadmap wording is changed with this ADR.
- **The audio fact decides an undeclared `parts`.** The catalog's audio input fact is
  stored with the others, and when `capabilities.parts` is declared at neither level a
  model the catalog lists with other inputs but not audio is refused a recording, with a
  message that names the catalog and the declaration that overrides it. A model it lists
  with audio, or says nothing about, is sent every kind, and a declaration still wins.
- **Amends ADR-0011** on one sentence: unconfigured endpoint capabilities are no longer
  sniffed once per endpoint and recorded; they are read from the catalog cache per model
  or sent. Explicit declarations stay authoritative, which is the part of ADR-0011
  that remains.
- **Contract changes** (all in the `F112` change set): `capabilities.system_role`,
  `capabilities.reasoning.echo` as a string (replacing the planned boolean),
  `capabilities.request_params`, `audio` in `capabilities.parts`, and the model
  profile's `request` object, as listed in [config](../tech/config.md); `Dialect` on
  `ModelRequest` and `model.request`, as listed in [protocols](../tech/protocols.md).

## Revisit When

- models.dev publishes facts for the `developer` role, `tool_choice`,
  `parallel_tool_calls`, `strict`, `seed`, or `max_completion_tokens`. Each moves from
  declared-only to catalog-backed with no change to the rule.
- An endpoint family appears that advertises its capabilities in a stable, standard
  place. A read of a published document at configuration time, never a probe request,
  would then join the precedence between the catalog and the default.
- The catalog's `structured_output` is defined precisely enough to refuse
  `response_format` on it without false refusals.

## Related

[Tech spec: Providers](../tech/providers.md) · [Tech spec: Configuration](../tech/config.md) · [Event schema](../tech/protocols.md#event-schema) · [ADR-0004](0004-chat-completions-only-core.md) · [ADR-0011](0011-config-shape-and-trust.md)
