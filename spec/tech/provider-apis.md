---
type: Technical Spec
title: Provider APIs
description: "The planned messages, responses, interactions, and generate_content encoders: how each carries the conversation, thinking, effort, caching, files, and structured answers, and when thinking can be sent back."
tags: [spec, tech, providers]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Provider APIs

**Status**: Approved by the owner on 2026-12-22, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F9`) · **Decisions**: [ADR-0004](../adr/0004-chat-completions-only-core.md), [ADR-0063](../adr/0063-provider-apis-and-thinking.md)

Core speaks `chat_completions`. Four more APIs come as plugins behind the same
[`Provider` trait](providers.md), so a model can be used with its maker's own thinking,
caching, and file support.

| `api` | Plugin | For |
|---|---|---|
| `messages` | `servo-agent-plugin-anthropic` | Anthropic, MiniMax, Claude models on gateways |
| `responses` | `servo-agent-plugin-openai` | OpenAI, xAI, GPT and Grok models on gateways |
| `interactions` | `servo-agent-plugin-google` | Google |
| `generate_content` | `servo-agent-plugin-google` | Gemini models on gateways that serve them this way |

Google recommends Interactions for new work and still fully supports `generateContent`.
Gateways serve the older one, so both are needed.

Field names below were read from each provider's documentation on 2026-12-22. Those marked
† could not be confirmed there and are checked against the live API before they are built on.

## Rules for every encoder

- **Nothing is kept by the provider.** The whole conversation goes with each request, and
  storage is turned off where it is on by default: `store: false` on `responses` and
  `interactions`. The log stays the only record.
- **Encoding is deterministic**, as today: the same request gives the same bytes. Everything an
  encoder needs is on the request, so nothing is read from config or the catalog while encoding.
- **One tool**, `bash`, in the API's own form.
- **A part that cannot be sent is an error**, not dropped.
- **Usage follows one rule**: input counts the whole prompt, with cache reads and writes
  reported as parts of it.

## Thinking

A model's thinking comes back signed or encrypted. Servo keeps that data with the reply and
sends it back unchanged, because a model works better with it and some require it. Sending
thinking that is not valid can fail the whole request, so each API has a rule for when it goes.

**It belongs to who produced it.** `model.request` records the API, provider, and model, and
`model.response` names that request by `req_id`, so every block's producer is in the log:

| API | Sent back to |
|---|---|
| `messages`, `interactions` | Any model of the same provider entry. The provider ignores what a model cannot read |
| `responses`, `generate_content` | The same model of the same provider entry |
| `chat_completions` | As `capabilities.reasoning.echo` says today |

Everywhere else it is left out, and stays in the log and on screen. Switching back sends it
again. Servo says once per switch that earlier thinking is not being sent.

**Two kinds are never sent**, on any API: thinking from a reply that broke off before its
signature arrived, and thinking from a reply in which redaction changed something, since it no
longer matches what was signed.

### On `messages`, nothing before it may change

Newer Claude models reject a request with a 400 when the system prompt, the tools, or any earlier
message differs from what the thinking followed. Many things in Servo change those: a context
edit, compaction, `/reload`, a secret learned later that redacts older text, a note that names
the current model, a `model.request` hook, or a new version of the `bash` tool's description.

Tracking each cause would miss one, so Servo compares the result instead:

- Every `model.request` records a **digest of the conversation it sent**: the system prompt,
  tools, messages, which thinking was included, and the encoder version. It is taken last, after
  hooks and redaction.
- A reply's thinking is sent only if everything now before that reply has the same digest as the
  request that produced it.
- An edit therefore leaves out the thinking between the edited place and the moment of the edit.
  Thinking before that place, and all that comes later, is kept. That is the unbroken run Claude
  requires.
- The log holds every digest, so a resume decides the same way.

`context --help` says that an edit can also drop the thinking after it. It is a cost the model
should know when it chooses what to edit.

**If Claude still rejects a thinking block**, a 400 that names its `signature`, Servo commits
`thinking.dropped` with the last reply it covers and sends the request again without any thinking
up to there. The event makes the choice last. Without it, the next request would send the same
blocks and fail again.

### On Google's APIs, it stays after an edit

Google does not compare what came before, and requires the opposite: `interactions` asks for
every thought to be sent back, and `generate_content` answers with a 400 when a call in the
current turn has lost its signature. The model runs `context drop` in the middle of a turn, so
dropping signatures there would fail the next request. Both keep all of their thinking.
`responses` does the same.

## `messages`

- **Version**: `anthropic-version: 2026-10-21`. The key goes in `x-api-key`.
- **System prompt**: top-level `system`. **Developer messages** are user text that opens by
  saying it comes from Servo and not from the owner. Claude's own `role: "system"` messages do
  not fit: they must follow a user message and come before a reply, and Servo's usually open a
  turn, right after a reply.
- **User text next to tool results** goes in the same user message, after the results.
- **Thinking**: `thinking: { type: "adaptive", display: "summarized" }`, since newer models hide
  the text otherwise. Models that take only a token budget (Claude 4.5) run without thinking.
- **Effort**: `output_config.effort`.
- **Output limit**: `max_tokens` is required. It is `request.max_completion_tokens` if set, else
  the most the model allows as listed by the provider or the catalog, else 8,192. The number is
  chosen before encoding and recorded.
- **Caching**: a breakpoint after the system prompt, the top-level `cache_control` that follows
  the end of the conversation, and one before the newest reply, where the previous request
  ended. The last is needed because a cache lookup reaches back only 20 blocks, and one turn can
  add more. `caching.ttl` is `5m` or `1h`.
- **Files**: images and PDFs as `image` and `document` blocks. Audio is refused.
- **Structured answers**: `output_config.format`.
- **Endings**: `refusal` is a refusal. `max_tokens` and `model_context_window_exceeded` are cut
  off.

## `responses`

- **System prompt**: the first `developer` item in `input`. Developer messages are `developer`
  items in place.
- **Thinking**: reasoning items come back with `encrypted_content`, and go back in their original
  place before the call or message they led to. `reasoning.summary` is `auto`†.
- **Phase**: assistant messages carry a `phase` of `commentary` or `final_answer`, which must go
  back unchanged.
- **Effort**: `reasoning.effort`.
- **Tool**: `function_call` and `function_call_output`, paired by `call_id`.
- **Output limit**: `max_output_tokens`, sent only when configured.
- **Caching**: automatic. `prompt_cache_key` is the top session's ID, which helps older models
  find their cache.
- **Files**: `input_image` and `input_file`, with base64 data. Audio is refused.
- **Structured answers**: `text.format` with `json_schema` and `strict: true`.
- **Endings**: `response.completed`, `response.incomplete` with its reason, and
  `response.failed`†. A `refusal` part is a refusal.

## `interactions`

- **Version**: the `Api-Revision` header is fixed to the one Servo was tested with. The key goes
  in `x-goog-api-key`.
- **System prompt**: `system_instruction`. Developer messages are marked user text, since there is
  no such role.
- **Thinking**: `generation_config.thinking_level`, with `thinking_summaries: "auto"`. `thought`
  steps go back exactly as received, and so does the signature on a `function_call` step. How a
  call made by another provider's model is accepted without one is checked live†.
- **Tool**: `function_call` and `function_result`, paired by `call_id`.
- **Caching**: automatic, with nothing to send.
- **Files**: `image`† and `document` parts with base64 data. Audio is sent†.
- **Structured answers**: `response_format` with a schema. Google calls its use together with
  tools a preview, so a model counts as supporting it only where the catalog or the owner says
  so.

## `generate_content`

- **System prompt**: `systemInstruction`. Developer messages as above.
- **Thinking**: `generationConfig.thinkingConfig` with `thinkingLevel` and `includeThoughts`.
- **Signatures**: `thoughtSignature` goes back on the exact part it came on. The first call of
  each step in the current turn must have one. Where there is none to send, such as after a
  backup switch in the middle of a turn, it gets `skip_thought_signature_validator`, the
  placeholder that Google documents for calls its model did not make.
- **Tool**: every `functionCall` of a reply, then every `functionResponse`, in the same order.
  Mixing them is an error on Google's side.
- **Files**: `inlineData` parts, audio included.
- **Endings**: `MAX_TOKENS` is cut off. `SAFETY`, `RECITATION`, `BLOCKLIST`,
  `PROHIBITED_CONTENT`, `SPII`, and a blocked prompt are refusals.
  `MISSING_THOUGHT_SIGNATURE` and `MALFORMED_FUNCTION_CALL` are errors.

## Request settings

The settings a person already has for `chat_completions` ([providers](providers.md#providers)) mean the
same on each API. One an API has no way to carry is refused when config loads, as a setting a model lacks
is today. The fields were checked against each vendor's documentation on 2026-12-24.

| Setting | `messages` | `responses` | `interactions` | `generate_content` |
|---|---|---|---|---|
| `tool_choice`: `auto`, `none`, `required` | `tool_choice.type`: `auto`, `none`, `any` | `tool_choice`, same words | `generation_config.tool_choice`: `auto`, `none`, `any` | `toolConfig.functionCallingConfig.mode`: `AUTO`, `NONE`, `ANY` |
| `parallel_tool_calls: false` | `tool_choice.disable_parallel_tool_use: true` | `parallel_tool_calls` | Refused | Refused |
| `strict_tools` | `strict` on the tool | `strict` on the tool | Refused | Refused |
| `seed` | Refused | Refused | `generation_config.seed` | `generationConfig.seed` |
| `max_completion_tokens` | `max_tokens` | `max_output_tokens` | `generation_config.max_output_tokens` | `generationConfig.maxOutputTokens` |

- **`required` is refused for a Claude model that rejects it**: Opus and Sonnet from 5.5, and Fable and
  Mythos from 5.1. Others answer a forced call with no thinking.
- **`responses` always sends `strict`**, `false` when `strict_tools` is off. Left out, OpenAI makes the
  schema strict by itself, which changes what the model may leave out.
- **`caching.mode`** on `messages` is `markers` unless set, and `prefix` and `none` send no breakpoint.
  The other three cache by themselves, so `markers` is refused there.

## Contract changes

| Change | Why |
|---|---|
| `AssistantBlock::Text` can carry provider data | `phase` on `responses` and a signature on `generate_content` arrive on text, as they could already on reasoning and tool calls |
| `ModelDelta::Text` can carry provider data, and text and reasoning deltas name their block | Claude can send several thinking blocks in a row, each with its own signature. Joined into one, they keep only the last signature, which Claude then rejects |
| `ModelRequest` marks which thinking to send, and carries the output limit, cache lifetime, and cache key | The encoder reads only the request |
| `model.request` records those and the digest, and `thinking.dropped` is a new event | A resume has to decide the same way |
| `ProviderFactory` can list models | ADR-0053 |
| `caching.ttl` in config | Above |
| A provider's error can state its kind, and `ErrorKind` gains `rate_limit`, `overloaded`, `server`, `invalid_key`, and `invalid_request` | Only the encoder can read an API's own codes. Today core tells quota and length apart and calls the rest `http_status` |

**The first two changed published types** and are made: the text and reasoning variants of
`AssistantBlock` and `ModelDelta` hold structs, so a later field breaks no plugin. The third can be
added at any time. Provider data does not record who produced it, because the log already does;
its field is private, so recording it later would break nothing either.

**Seeing a sent request.** `servo session inspect request` rebuilds these requests too, when the
encoder version in the log is the one installed, and checks the result against the recorded hash.
For another version it says so. Core keeps every old `chat_completions` encoder; the plugins do
not, because four more sets are not worth keeping for a debugging command.

## Errors

Each encoder maps its API's errors to the kinds that retry and [backup](provider-setup.md#backup-models)
use. `chat_completions` does the same. `connect`, `timeout`, `stream`, and `decode` stay as they are.

| Kind | `messages` | `responses` | `interactions` | `generate_content` |
|---|---|---|---|---|
| `rate_limit` | `rate_limit_error` | `rate_limit_exceeded`, `slow_down` | `rate_limit_exceeded`, `too_many_requests` | `RESOURCE_EXHAUSTED` with 429 |
| `overloaded` | `overloaded_error` | `server_is_overloaded` | `service_unavailable` | `UNAVAILABLE` |
| `invalid_key` | `authentication_error` | 401 | `authentication` | `API_KEY_INVALID` in the details, or `PERMISSION_DENIED` |
| `quota` | `billing_error`, or `enforced_spend_limit_reached` | `credit_balance_exhausted`, a spend or usage limit, `billing_not_active` | `payment_required`, `quota_exceeded` | `RESOURCE_EXHAUSTED` with 402, or a spend limit |
| `context_length` | `invalid_request_error` that says the prompt is too long, or 413 | `context_length_exceeded` | Not documented† | `INTERNAL` that says the input is too long† |
| `server` | Any other 5xx | Same | Same | Same |
| `invalid_request` | Any other 4xx | Same | Same | Same |

- **The API's own code decides, never the status alone.** A 429 also means that there is no credit, and
  that is never retried.
- **An error inside a stream**, after a 200, is mapped the same way.
- **`model.error` and `model.retry` record the kind.** A log written before has `http_status`.
- **A refusal is an ending, not an error**, as today.
- Text from a provider is redacted and has control characters removed before it is shown.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Encoding a conversation of 200,000 tokens | At most 20 ms for each API | Criterion bench |
| Cached share of input over a 30-turn session with no edits | At least 80% on each API that reports it | The live check |

## Testing

| Area | Cases, for each API |
|---|---|
| Encoding | Recorded request bodies as snapshots; the same bytes after a resume; every block kind; several calls in one reply |
| Thinking | Sent back unchanged; several blocks in a row; a switch and back; a reply that broke off or was redacted |
| Thinking on `messages` | Left out after each cause listed above, with older and newer blocks kept; a rejection recovers and the next request does too, also after a resume |
| Thinking on Google | `context drop` in the middle of a turn; a call from another provider's model |
| Developer messages | A finished job that opens a turn, an agent's result in the middle of one, and one left first by `context drop` |
| Streaming | Text, thinking, and calls in pieces; each ending; a stream that breaks; an error inside a stream |
| Limits | Effort, output limit, files accepted and refused, structured answers |
| Caching | Where breakpoints go, a turn that adds more than 20 blocks, and usage counted once |
| Errors | Each kind, as a status and inside a stream |

**A live check** runs the same short session against real providers: a tool call, thinking, an
image, a cached second turn, a context edit, and a switch to another API. It is `task
test:live`, uses the keys in the environment, says what it will cost, and is never part of CI.
Mocks cannot show that a provider changed.

## Decisions

| Decision | Why |
|---|---|
| Compare what was sent, not what caused a change | One check covers every cause, including ones added later |
| Each API has its own thinking rule | Claude rejects thinking after an edit, and Google rejects a call without it |
| Developer messages are user text on `messages` | Claude refuses its own form where Servo needs it |
| Both Google APIs | Google recommends one and gateways serve the other |
| Nothing stored by the provider | The log must be able to rebuild every request |
| Each maker's API in one plugin | They share keys, listing, and errors |
