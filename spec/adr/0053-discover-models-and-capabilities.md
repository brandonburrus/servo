---
type: Architecture Decision Record
title: "ADR-0053: Models, capabilities, and effort levels are discovered from the endpoint and the catalog"
description: "Servo reads what an endpoint publishes about its models, reads effort levels from the models.dev catalog, and lets the owner run a paid probe where neither says anything; a declaration still wins."
tags: [spec, adr, providers, config]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0053: Models, capabilities, and effort levels are discovered from the endpoint and the catalog

**Status**: Accepted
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
read from its documentation, and for OpenRouter from its live list, on 2026-12-22:

| Source | Model list | Token limits | Input kinds | Effort levels |
|---|---|---|---|---|
| Anthropic `GET /v1/models` | yes | input, output | image, PDF | yes, per level |
| Google `models.list` | yes | input, output | no | no, only a `thinking` boolean |
| OpenAI `GET /v1/models` | yes | no | no | no |
| OpenRouter `GET /api/v1/models` | yes | context, output | yes | yes, in `reasoning.supported_efforts`, for 277 of 488 models |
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

1. **The catalog supplies effort levels and every input kind**, where nothing is declared. This needs
   no new network call and works for `chat_completions` now.
2. **A provider can list its endpoint's models.** `ProviderFactory::list_models` takes the endpoint and
   the list format its preset names, and returns each model with the facts the endpoint states. The
   formats differ even between gateways that speak the same API, so the format belongs to the
   [preset](../tech/provider-setup.md#presets), and a custom endpoint uses the plain format of its API.
   An endpoint that has no list is "cannot list", not an error. A fact it does not state stays unknown.
3. **Listing happens only when the owner does something that needs it**: adding or testing a provider,
   `Ctrl+R` in the model picker, and opening the picker when a list is over a day old. The last one is
   only for a provider whose key this process has already read, so it never unlocks the keychain.
   Starting Servo, running a turn, and `servo provider ls` and `show` contact nothing.
4. **The result is cached under the servo home**, one file for each endpoint and key source, never
   the key. It is written whole, so two sessions that list at once do no harm. The picker reads it
   each time it opens. The facts of the model in use change only on a switch or `/reload`. The
   response is untrusted: it is at most 16 MiB, stripped of control characters, and redacted.
5. **A probe is an explicit owner command**, `servo provider test --probe`
   ([provider setup](../tech/provider-setup.md#from-a-script)). It says how many requests it will send
   before it sends them, uses the smallest output limit, and records only what a request
   can prove. A rejection that names the field or level records it as unsupported. A
   success is reported as "accepted" and recorded as nothing, because the endpoint may
   have ignored it. A probe result ranks just below what the endpoint publishes.
6. **Every resolved value names its source** (declared, endpoint, probe, catalog, or
   default) wherever Servo shows it, and an error that refuses something names the source
   and the key that overrides it.

### When sources disagree

A declaration always wins. Otherwise:

| Value | Rule |
|---|---|
| Context window | The smaller of what the endpoint and the catalog say. On OpenRouter 9 models list a window larger than the one they are served with, which is read instead. Ollama states what a model can do and not what the server gives it, so it counts as unknown unless the server says what is loaded |
| Output limit | The smaller of the two |
| Effort levels | The first source that lists any |
| Image, PDF, and audio input | Sent unless every source that lists input kinds leaves it out. A preset can say that its list is incomplete: OpenRouter converts PDFs for any model, but 291 of its 488 models do not list them |
| Structured output | `--output-schema` needs one source that says yes. A `response_format` from config is refused only when one says no, as today |
| Price | Never from a model list |
| Whether it is a [decision model](../tech/auto-permissions.md#two-kinds-of-model) | By a rule in the preset, since each gateway marks them in its own way and some leave them out of the usual list |

### Effort levels

| What the sources say | What happens to a level |
|---|---|
| Levels, and this is one | Sent |
| Levels, and this is not one | Refused, naming the levels, their source, and the key that overrides it |
| Only an on/off switch or a token budget, as for 1,203 catalog entries | Refused: the model has no levels |
| Nothing, or an empty list | Sent, with a warning once |

- **A level that the endpoint rejects** fails that request with a message that names the level, where it
  came from, and `/effort`. The session goes back to the level it had before, so the next turn does not
  fail the same way.
- **`default_reasoning_effort` in config** is checked for its form when the config loads, and against
  the levels once the model is known. Today it must be declared in config, so a level chosen in the
  picker could not be saved.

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

### List every endpoint daily in the background
- **Pros**: the picker is always fresh.
- **Why rejected**: the catalog already refreshes daily, and many running sessions would need to agree
  on who asks. Opening the picker is early enough.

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
- **Order**: rule 1 and the effort levels stand alone and can ship first. Rules 2 to 4 follow the
  provider APIs (`F9`) and land before provider management (`F103`), whose setup and model picker
  call them. Rule 5 lands with them, as the `test` command alone. The slices are in `F126`.

## Revisit When

- OpenAI's or Google's own model list publishes effort levels.
- A gateway's published facts are often wrong, which would move the catalog above them.

## Related

[Tech spec: Providers](../tech/providers.md) · [Tech spec: Configuration](../tech/config.md) · [ADR-0004](0004-chat-completions-only-core.md) · [ADR-0039](0039-lazy-keychain-and-plugin-statuses.md) · [Roadmap: F103](../ROADMAP.md)

Sources: [Anthropic](https://platform.claude.com/docs/en/api/models/list) · [Google](https://aistudio.google.com/api-reference/models) · [OpenAI](https://developers.openai.com/api/reference/resources/models/methods/list) · [OpenRouter](https://openrouter.ai/docs/overview/models) · [Ollama](https://docs.ollama.com/api-reference/show-model-details) · [models.dev](https://models.dev/api.json)
