---
type: Architecture Decision Record
title: "ADR-0053: Models, capabilities, and effort levels are discovered from the endpoint and the catalog"
description: "Servo reads what an endpoint publishes about its models, reads effort levels from the models.dev catalog, and lets the owner run a paid probe where neither says anything; a declaration still wins."
tags: [spec, adr, providers, config]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0053: Models, capabilities, and effort levels are discovered from the endpoint and the catalog

**Status**: Proposed
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0041](0041-capabilities-are-declared-or-read-from-the-catalog.md)

## Context

[ADR-0041](0041-capabilities-are-declared-or-read-from-the-catalog.md) says Servo never
learns a capability from an endpoint. The owner wants setup to need less typing: point
Servo at an endpoint and see its models, their effort levels, and what they accept.
Today a model's effort levels must be written in config by hand, or `/effort` refuses
every level.

ADR-0041 named the event that reopens it: an endpoint family that advertises its
capabilities in a stable, standard place. That has happened. What each source publishes,
read from its documentation on 2026-12-22:

| Source | Model list | Token limits | Input kinds | Effort levels |
|---|---|---|---|---|
| Anthropic `GET /v1/models` | yes | input, output | image, PDF | yes, per level |
| Google `models.list` | yes | input, output | no | no, only a `thinking` boolean |
| OpenAI `GET /v1/models` | yes | no | no | no |
| OpenRouter `GET /api/v1/models` | yes | context, output | yes | no, only that `reasoning` is accepted |
| Ollama `POST /api/show` | one model per call | context | vision | yes, in `thinking.values` |
| models.dev catalog | yes, but not what a key can use | yes | yes | yes, in `reasoning_options` |

Servo already downloads the last row. On the same day the catalog listed effort levels
for 6,676 of its 10,746 models, including 31 of 41 for OpenAI, 16 of 18 for Anthropic,
and 21 of 37 for Google. Servo ignores that field, and reads only audio from the input
kinds.

ADR-0041's two objections to a trial request still hold. A gateway may accept and
ignore a field, so success proves nothing; and the request is billed. Its third, that
learned state makes a replay disagree, is already answered by its own rule 4: the
resolved values are recorded on `model.request`, and the encoder reads only those.

## Decision

**A capability is declared, else published by the endpoint, else in the catalog, else
defaulted. A trial request is sent only when the owner asks for one.** A declaration
always wins, and unknown still means sent.

1. **The catalog supplies effort levels and every input kind.** An undeclared
   `capabilities.reasoning.efforts` takes the levels in `reasoning_options`, and an
   undeclared `capabilities.parts` takes image and PDF input as it takes audio today.
   This needs no new network call and works for `chat_completions` now.
2. **A provider can list its endpoint's models.** `ProviderFactory` gains a defaulted
   method that returns the models an endpoint publishes, each with whatever facts it
   states: limits, input kinds, effort levels, structured output. A factory that does not
   implement it, and an endpoint that answers 404, are "cannot list", not an error. A
   fact the endpoint does not state stays unknown; the encoder never fills it in.
3. **Listing happens when asked, or after the endpoint is already in use.** The owner
   triggers it by adding, testing, or listing a provider. Otherwise it runs at most once
   a day, in the background, after a session's first successful request to that endpoint.
   So starting Servo contacts nothing new and never unlocks the keychain, and a listing
   never delays or fails a turn.
4. **The result is cached under the servo home**, keyed by provider name, `api`,
   `base_url`, and the name of the key's source, never the key. A session reads the cache
   when it starts, so a refresh cannot change a running session. The response is
   untrusted: it is size-capped, stripped of control characters, and redacted.
5. **A probe is an explicit owner command.** It says how many requests it will send
   before it sends them, uses the smallest output limit, and records only what a request
   can prove. A rejection that names the field or level records it as unsupported. A
   success is reported as "accepted" and recorded as nothing, because the endpoint may
   have ignored it. A probe result ranks just below what the endpoint publishes.
6. **Every resolved value names its source** (declared, endpoint, probe, catalog, or
   default) wherever Servo shows it, and an error that refuses a level names the source
   and the key that overrides it.

7. **An effort level that no source lists for the model is sent, with a warning.** Today
   it is refused. "Unknown means sent" now covers effort levels too, so an unlisted model
   works without configuration and the endpoint decides.

## Open question for the owner

- **Names.** The factory method, the opt-out key for background listing, and the probe
  command are contracts and need review before they are built. The `provider test`
  command (`S360`) is the natural home for the probe.

## Alternatives Considered

### Keep ADR-0041 and read more of the catalog
- **Pros**: no new requests; covers most hosted models.
- **Cons**: cannot say which models a key can use, and knows nothing about a private
  gateway or a local model.
- **Why rejected**: those are the endpoints that are hardest to configure by hand. The
  catalog half of it is kept as rule 1.

### Probe automatically when a provider is added
- **Pros**: finds rejections without a second command.
- **Cons**: spends money the owner did not agree to, and most answers would be the
  inconclusive "accepted".
- **Why rejected**: published facts answer more, for free.

### Adapt when a request is rejected
- **Why rejected**: unchanged from ADR-0041. It changes bytes mid-session and breaks the
  cached prefix.

## Consequences

- **Easier**: a known provider needs only a key, `/model` can offer the models that key
  can use, and `/effort` works on most models with no configuration.
- **Harder**: a fifth source to explain, which is why rule 6 exists; a second cache; and
  one listing parser per API to keep current.
- **Changed**: a model with no declared effort levels stops refusing all of them when a
  source lists some. An owner who relied on that declares an empty list, which still
  turns effort off.
- **Unchanged**: listing never grants anything. It does not add a provider, choose a
  model, or set a price.
- **Order**: rules 1 and 7 stand alone and can ship first. Rules 2 to 4 land with provider
  management (`F103`), and rule 5 after them. The slices are in `F126`.

## Revisit When

- OpenAI's or Google's model list publishes effort levels.
- A gateway's published facts are often wrong, which would move the catalog above them.

## Related

[Tech spec: Providers](../tech/providers.md) · [Tech spec: Configuration](../tech/config.md) · [ADR-0004](0004-chat-completions-only-core.md) · [ADR-0039](0039-lazy-keychain-and-plugin-statuses.md) · [Roadmap: F103](../ROADMAP.md)

Sources: [Anthropic](https://platform.claude.com/docs/en/api/models/list) · [Google](https://aistudio.google.com/api-reference/models) · [OpenAI](https://developers.openai.com/api/reference/resources/models/methods/list) · [OpenRouter](https://openrouter.ai/docs/overview/models) · [Ollama](https://docs.ollama.com/api-reference/show-model-details) · [models.dev](https://models.dev/api.json)
