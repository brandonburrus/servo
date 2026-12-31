---
type: Technical Spec
title: Provider APIs
description: "The built-in messages, responses, interactions, and generate_content encoders: how each carries the conversation, thinking, effort, caching, files, and structured answers, and when thinking can be sent back."
tags: [spec, tech, providers]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Provider APIs

**Status**: Approved by the owner on 2026-12-22. All four are built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F9`) · **Decisions**: [ADR-0063](../adr/0063-provider-apis-and-thinking.md), [ADR-0089](../adr/0089-provider-apis-are-built-into-core.md)

Beside `chat_completions`, core speaks four more APIs, each built into it behind the same
[`Provider` trait](providers.md), so a model can be used with its maker's own thinking,
caching, and file support. A plugin can still add another.

| `api` | For |
|---|---|
| `messages` | Anthropic, MiniMax, Claude models on gateways |
| `responses` | OpenAI, xAI, GPT and Grok models on gateways |
| `interactions` | Google |
| `generate_content` | Gemini models on gateways that serve them this way |

Google recommends Interactions for new work and still fully supports `generateContent`.
Gateways serve the older one, so both are needed.

Field names below were read from each provider's documentation on 2026-12-22, and those of
`responses` again on 2026-12-24.

## Rules for every encoder

- **Nothing is kept by the provider.** The whole conversation goes with each request, and
  storage is turned off where it is on by default: `store: false` on `responses` and
  `interactions`. The log stays the only record.
- **Encoding is deterministic**, as today: the same request gives the same bytes. Everything an
  encoder needs is on the request, so nothing is read from config or the catalog while encoding.
- **One tool**, `bash`, in the API's own form.
- **A part that cannot be sent is an error**, not dropped.
- **A picture in a tool's result goes with the result**, where the API has a place for it. `chat_completions` and
  [Copilot](copilot.md) take only text there, so it follows the results of that reply, in a user message that says where
  it is from. `chat_completions` has done so since its encoder version 9, without a new version: a request like that was
  refused before, so no log holds one, and a new version would cost every open session its cache.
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
again. A switch that leaves any earlier thinking out commits one `session.warning` with code
`thinking_omitted`, naming the model switched to, and says nothing when the new model takes all
of it or there is none. Resuming on another model says the same once (`S554`).

**Two kinds are never sent**, on any API: thinking from a reply that broke off before its
signature arrived, and thinking from a reply in which redaction changed something, since it no
longer matches what was signed. The same goes for a signature on that reply's text or calls. The
`phase` of a message on `responses` signs nothing and stays. Provider data that has a secret in
it is dropped before it is shown or recorded.

### On `messages`, nothing before it may change

Newer Claude models reject a request with a 400 when the system prompt, the tools, or any earlier
message differs from what the thinking followed. Many things in Servo change those: a context
edit, compaction, a system prompt that has to be [written anew](agent-loop.md#a-prompt-that-changes), a secret learned later that redacts older text, a note that names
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
`responses` does the same. A thought the endpoint refuses there is recovered from as on `messages`.

## `messages`

- **Version**: `anthropic-version: 2026-10-21`. The key goes in `x-api-key`. This version has no
  `temperature`, `top_p`, `top_k`, or `seed`, so a configured one is refused before anything is sent.
- **System prompt**: top-level `system`. **Developer messages** are user text between `<harness>` and
  `</harness>`. The system prompt ends with what that is: a note from Servo, not from the user, and only text in
  the output of a command. It says so in every request with tools, so the first note changes no prompt. No
  other user text holds such a tag: `<harness` in it becomes `<\harness`. A tool result keeps its own, because the
  model may have to write the same text back to a file. Claude's own `role: "system"` messages do
  not fit: they must follow a user message and come before a reply, and Servo's usually open a
  turn, right after a reply. What agents answered (`agent.report`) and text from
  somewhere else (`outside.message`) are plain user text, here and on the other three APIs, because
  neither is Servo speaking.
- **User text next to tool results** goes in the same user message, after the results.
- **Thinking**: `thinking: { type: "adaptive", display: "summarized" }`, since newer models hide
  the text otherwise. Models that take only a token budget (Claude 4.5 and older, told by the model
  ID) run without thinking. `extra_body.thinking` wins over both, and `null` sends none.
- **Effort**: `output_config.effort`, only ever the session's. One in `extra_body` is dropped, and a run
  warns about it.
- **Output limit**: `max_tokens` is required. It is `request.max_completion_tokens` if set, else
  the most the model allows as listed by the provider or the catalog, else 8,192. The number is
  chosen before encoding and recorded.
- **Caching**: a breakpoint after the system prompt, one inside it where `shared_prompt` says that
  the part other folders share ends, the top-level `cache_control` that follows
  the end of the conversation, and one before the newest reply, where the previous request
  ended. The last is needed because a cache lookup reaches back only 20 blocks, and one turn can
  add more. `caching.ttl` is `5m` or `1h`. Without one, a session at Anthropic itself asks for an hour from the first pause of
  more than five minutes on, if it has at least 20,000 input tokens then and is not an agent's
  ([ADR-0156](../adr/0156-a-paused-session-keeps-claudes-cache-for-an-hour.md)).
- **Calls from another provider**: a character that Claude refuses in a call ID becomes `_`, and an
  ID that repeats gets a number, in the call and its result alike. Arguments that are not a JSON
  object are sent as `{"invalid_arguments": "<raw>"}`, so one bad call does not block the session.
- **Files**: images and PDFs as `image` and `document` blocks. Audio is refused.
- **Structured answers**: `output_config.format`.
- **Endings**: `refusal` is a refusal. `max_tokens` and `model_context_window_exceeded` are cut
  off. `schema_enforcement_failed` is an error, so the calls in that reply never run.

## `responses`

- **System prompt**: the first `developer` item in `input`. Developer messages are `developer`
  items in place.
- **Thinking**: reasoning items come back with `encrypted_content`, and go back in their original
  place before the call or message they led to. One that led to nothing is left out. An endpoint
  that does not encrypt sends the thought itself in `content`, which goes back the same way.
  `reasoning.summary` is `auto`. `extra_body.reasoning` is merged over that, except for its
  `effort`, and `null` sends no `reasoning`, effort included, for a model that does not reason.
- **What is kept**: the item as it came, with each readable part's length in place of its text. The
  text is the block's own, where redaction finds it, and the encoder puts it back by length. An item
  whose text is not the one that was streamed is not kept.
- **Phase**: assistant messages carry a `phase` of `commentary` or `final_answer`, which must go
  back unchanged.
- **Effort**: `reasoning.effort`, only ever the session's. One in `extra_body` is dropped, and a run
  warns about it.
- **Tool**: `function_call` and `function_call_output`, paired by `call_id`. `strict` is always
  stated, since the API may turn it on where it is not.
- **Calls from another provider**: an ID is cut to 64 characters, and one that repeats gets a number,
  in the call and its result alike. A character that a function name may not have becomes `_`.
- **Output limit**: `max_output_tokens`, sent only when configured.
- **Caching**: automatic, so the `markers` mode and `ttl` are refused. `prompt_cache_key` is the ID of
  the session at the top of the tree, and a fork keeps its source's. Older OpenAI models and xAI use
  it to find the cache. From GPT-5.6 on it separates caches, so sessions with a key of their own do not
  share the cache of a common prefix, and a fork without its source's key would start from nothing.
  `extra_body.prompt_cache_key` replaces it, and `null` sends none.
- **Files**: `input_image` and `input_file`, with base64 data. Audio is refused.
- **Structured answers**: `text.format` with `json_schema`, and `strict: true` unless the schema's own
  `strict` says otherwise.
- **Refused settings**: `store`, `previous_response_id`, `conversation`, and `background` keep the
  conversation on the server. `seed` and `n` do not exist. `context_management`, `logprobs`, and
  `top_logprobs` add output that Servo would discard.
- **Endings**: `response.completed`, `response.incomplete` with its reason, and
  `response.failed`. A `refusal` part is a refusal.

## `interactions`

- **Version**: the stable `v1` in the URL. No `Api-Revision` header is sent, because Google no longer
  asks for one and turns old revisions off. A config can still set it. The key goes in
  `x-goog-api-key`.
- **Nothing stored**: every request says `store: false`. A configured `store: true`, `background: true`,
  `previous_interaction_id`, or `continuation_token` is refused before anything is sent. So are
  `temperature`, `top_p`, and `top_k`, which newer models ignore or reject.
- **System prompt**: `system_instruction`. Developer messages are user text between tags, as on
  `messages`. Google's `system_input` step does not fit: it is a preview for a few models, must come
  right before a user message, and cannot go with tool results.
- **Order**: between two replies, every tool result in call order, then the user's text and files.
- **Thinking**: `generation_config.thinking_level`, with `thinking_summaries: "auto"`. `thought`
  steps go back in their place with their signature, and so does a signature on a `function_call`
  step. The summary goes back as one text part. An image in it is not kept, because nothing would
  redact it.
- **Calls from another provider** are sent with no signature and no placeholder. Google's reference
  lists no signature on a call, and does not say how it treats a call its model did not make.
  Repeated call IDs and arguments that are not a JSON object are handled as on `messages`.
- **Tool**: `function_call` and `function_result`, paired by `call_id`. `strict_tools` is the tool
  choice `validated`. `parallel_tool_calls: false` is refused, since there is no such setting.
- **Output limit**: `generation_config.max_output_tokens`, sent only when configured. It counts
  thinking too.
- **Caching**: automatic, with nothing to send, so `caching.mode: markers` is refused.
  `store: false` does not turn it off: Google may keep an encrypted cached prefix for up to 12
  hours for Gemini 4 models.
- **Files**: `image`, `document` (PDF), and `audio` parts with base64 data, in a message and in a
  tool result.
- **Structured answers**: `response_format` with a schema. Google calls its use together with
  tools a preview, so a model counts as supporting it only where the catalog or the owner says
  so. Anywhere else a configured one is refused when the config loads, except before the catalog
  was first fetched, which happens only after a config loads.
- **Endings**: `completed`, `requires_action`, and `incomplete`, which is cut off. `safety`,
  `recitation`, `language`, `prohibited_content`, `spii`, `blocklist`, and `content_blocked` are
  refusals, read from an error event, the final interaction, or an HTTP error, because Google does
  not say which it uses. A malformed call is an error, tried again when
  nothing of the reply has arrived yet.
- **Usage**: Google counts thinking apart from output, and Servo adds the two.
- **Too long** is not told apart from other invalid requests, because Google documents no code for it.

## `generate_content`

- **Request**: `POST {base_url}/models/{model}:streamGenerateContent?alt=sse`, or `:generateContent`
  for a whole reply. The body names neither the model nor the choice to stream. Google's base
  URL is `https://generativelanguage.googleapis.com/v1beta`, which a provider entry has to name. The key goes in `x-goog-api-key` and
  never in the URL, which Google's samples also show.
- **System prompt**: `systemInstruction`. Developer messages are user text between tags, as on `messages`.
- **Thinking**: `generationConfig.thinkingConfig` with `includeThoughts`, and `thinkingLevel` when an
  effort is set. A configured `thinkingConfig` is merged with it, except its `thinkingLevel`, which only
  the effort sets, and `null` sends none. Gemini 2.5
  takes a `thinkingBudget` and refuses a level, which only `extra_body` can say.
- **Signatures**: `thoughtSignature` goes back on the exact part it came on. In a stream that part
  can be an empty text at the very end, so a signed part is a block of its own. The first call of
  each step in the current turn must have one. Where there is none to send, such as after a
  backup switch in the middle of a turn, it gets `skip_thought_signature_validator`, the
  placeholder that Google documents for calls its model did not make. A turn starts at the last
  user message with no result in it: Google does not say how it counts one that has both.
- **Tool**: every `functionCall` of a reply, then every `functionResponse`, in the same order.
  Mixing them is an error on Google's side. A result is `{"output": ...}`, or `{"error": ...}` for a
  failed call. IDs that repeat and arguments that are not an object are handled as on `messages`. A
  call that comes without an ID gets one.
- **Request settings**: `tool_choice` and `strict_tools` choose the function calling mode, where
  strict is `VALIDATED`. `parallel_tool_calls: false` is refused, since the API has no such setting.
  So are `cachedContent` and `continuationToken`, which need data stored at Google, and a
  `candidateCount` above 1.
- **Output limit**: `maxOutputTokens`, sent only when configured. Google's default is the model's own.
- **Caching**: automatic, with nothing to send. `caching.mode: markers` is refused.
- **Files**: `inlineData` parts, audio included. A file in a result goes inside its
  `functionResponse`.
- **Structured answers**: on Google's own hosts, `generationConfig.responseFormat.text` with `mimeType`
  and `schema`, the form Google's guide teaches. On any other host, the older `responseMimeType` with
  `responseJsonSchema`, which a gateway is likelier to know. Google's hosts are `googleapis.com` and
  its subdomains. The log holds no URL, so the choice is made before encoding and recorded in
  `dialect.google_response_format`.
- **Usage**: `promptTokenCount` is the whole prompt. Output is `candidatesTokenCount` plus
  `thoughtsTokenCount`. Google reports no cache writes.
- **Endings**: `MAX_TOKENS` is cut off, and so is `CONTINUATION`, an answer above 65,536 tokens that
  Google would continue in another request. `SAFETY`, `RECITATION`, `BLOCKLIST`,
  `PROHIBITED_CONTENT`, `SPII`, and a blocked prompt are refusals. `MALFORMED_FUNCTION_CALL`,
  `MALFORMED_RESPONSE`, and `UNEXPECTED_TOOL_CALL` are errors that are retried only while nothing of
  the reply has been shown, thinking included.
  `MISSING_THOUGHT_SIGNATURE` and `TOO_MANY_TOOL_CALLS` are errors that cannot. Any other keeps its
  name.
- **Errors**: Google answers an unknown key with a 400 and the reason `API_KEY_INVALID`. It is
  reported as a 401, which is what the advice about a key goes by. A `data: [DONE]` line, which
  a gateway can end a stream with, is passed over. Google
  lists a context that is too long only as one cause of a 500, which is its code for any failure of
  its own, so Servo cannot tell the two apart and retries it.

## Request settings

The settings a person already has for `chat_completions` ([providers](providers.md#providers)) mean the
same on each API. One an API has no way to carry is refused, when config loads or before the request is
sent. The fields were checked against each vendor's documentation on 2026-12-24.

| Setting | `messages` | `responses` | `interactions` | `generate_content` |
|---|---|---|---|---|
| `tool_choice`: `auto`, `none`, `required` | `tool_choice.type`: `auto`, `none`, `any` | `tool_choice`, same words | `generation_config.tool_choice`: `auto`, `none`, `any` | `toolConfig.functionCallingConfig.mode`: `AUTO`, `NONE`, `ANY` |
| `parallel_tool_calls: false` | `tool_choice.disable_parallel_tool_use: true` | `parallel_tool_calls` | Refused | Refused |
| `strict_tools` | `strict` on the tool | `strict` on the tool | `generation_config.tool_choice`: `validated` | `toolConfig.functionCallingConfig.mode`: `VALIDATED` |
| `seed` | Refused | Refused | `generation_config.seed` | `generationConfig.seed` |
| `max_completion_tokens` | `max_tokens` | `max_output_tokens` | `generation_config.max_output_tokens` | `generationConfig.maxOutputTokens` |

- **`required` is refused for a Claude model that rejects it**: Opus and Sonnet from 5.5, and Fable and
  Mythos from 5.1, whatever their thinking setting. So is a forced call that `extra_body` or a hook writes in
  the API's own form. The refusal comes when a session starts or changes model, and before a request a hook
  changed. A model name Servo cannot read a version from is sent. Others answer a forced call with no thinking.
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
| `ProviderFactory` can list models | [ADR-0053](../adr/0053-discover-models-and-capabilities.md) |
| `caching.ttl` in config | Above |
| A provider's error can state its kind, and `ErrorKind` gains `rate_limit`, `overloaded`, `server`, `invalid_key`, `no_model`, and `invalid_request` | Only the provider can read an API's own codes. `ApiError.error_kind` carries it, so a provider plugin can state one too |

**The first two changed published types** and are made: the text and reasoning variants of
`AssistantBlock` and `ModelDelta` hold structs, so a later field breaks no plugin. The third can be
added at any time. Provider data does not record who produced it, because the log already does;
its field is private, so recording it later would break nothing either.

**Seeing a sent request.** `servo session inspect request` rebuilds these requests too, when the
build has the encoder version in the log, and checks the result against the recorded hash. Core
keeps every released encoder version of each API, as it does for `chat_completions`.

## Errors

Each encoder maps its API's errors to the kinds that retry and [backup](provider-setup.md#backup-models)
use. `chat_completions` does the same, by the words gateways copy from the APIs below. `connect`, `timeout`,
`stream`, and `decode` are failures without an error from the API.

| Kind | `messages` | `responses` | `interactions` | `generate_content` |
|---|---|---|---|---|
| `rate_limit` | `rate_limit_error` | `rate_limit_exceeded`, `slow_down` | `rate_limit_exceeded`, `too_many_requests` | `RESOURCE_EXHAUSTED` with 429 |
| `overloaded` | `overloaded_error` | `server_is_overloaded` | `service_unavailable` | `UNAVAILABLE` |
| `invalid_key` | `authentication_error` | 401 | `authentication` | `API_KEY_INVALID` in the details, or `PERMISSION_DENIED` |
| `quota` | `billing_error`, or `enforced_spend_limit_reached` | `credit_balance_exhausted`, a spend or usage limit, `billing_not_active` | `payment_required`, `quota_exceeded` | Only the 402 |
| `context_length` | `invalid_request_error` that says the prompt is too long, or 413 | `context_length_exceeded` | Not documented | Not told apart from `server` ([above](#generate_content)) |
| `server` | Any other 5xx | Same | Same | Same |
| `no_model` | 404 with `not_found_error` | 404 with `model_not_found` or `not_found_error` | 404 with `model_not_found` | 404 with `NOT_FOUND` |
| `invalid_request` | Any other 4xx | Same | Same | Same |

- **A 402 is `quota` on every API**, `chat_completions` included, whatever its body says.
- **An error that names no type, code, or status is a `stream` failure**, which is retried: one inside
  a stream, and a final `interactions` reply that failed without saying why. One that names something
  Servo does not know is a `decode` failure, which is not.
- **The API's own code decides over the status.** A 429 also means that there is no credit, and
  that is never retried. Where the error has no code Servo knows, such as a proxy's page, 401 is
  `invalid_key`, 429 is `rate_limit`, and the last two rows cover the rest.
- **Google does not say when a 429 is a spend limit**, so it is a `rate_limit` and is retried.
- **An error inside a stream**, after a 200, is mapped the same way.
- **`model.error` and `model.retry` record the kind.** `http_status` is a log written before, or a
  provider plugin that stated no kind. Whether to retry goes by the status and `quota`
  ([providers](providers.md)).
- **A refusal is an ending, not an error**, as today.
- Text from a provider is redacted and has control characters removed before it is shown.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Encoding a conversation of 200,000 tokens | At most 20 ms for each API | Criterion bench `encode/200k_tokens` in `core/benches/encode.rs` |

## Testing

| Area | Cases, for each API |
|---|---|
| Encoding | Recorded request bodies as snapshots; the same bytes after a resume; every block kind; several calls in one reply |
| One session through every API | Each request comes out of a copy of the log byte for byte, holds the whole conversation, and names none that a server kept; the same conversation is recorded the same whichever API carried it |
| Thinking | Sent back unchanged; several blocks in a row; a switch and back; a reply that broke off or was redacted; a switch that leaves some out warns once, and one that keeps it all, or has none, does not; a resume on another model says the same |
| Thinking on `messages` | Left out after each cause listed above, with older and newer blocks kept; a rejection recovers and the next request does too, also after a resume |
| Thinking on Google | `context drop` in the middle of a turn; a call from another provider's model |
| Developer messages | A finished job that opens a turn, an agent's result in the middle of one, and one left first by `context drop` |
| Streaming | Text, thinking, and calls in pieces; each ending; a stream that breaks; an error inside a stream |
| Limits | Effort, output limit, files accepted and refused, structured answers |
| Caching | Where breakpoints go, a turn that adds more than 20 blocks, and usage counted once |
| Errors | Each kind, as a status and inside a stream |

No test calls a real provider. The owner tries each API by hand when it is ready, because mocks
cannot show that a provider changed.

## Decisions

| Decision | Why |
|---|---|
| Compare what was sent, not what caused a change | One check covers every cause, including ones added later |
| Each API has its own thinking rule | Claude rejects thinking after an edit, and Google rejects a call without it |
| Developer messages are user text on `messages` | Claude refuses its own form where Servo needs it |
| Tags around them, explained once in the system prompt | Shorter than a sentence before each, and the end of a note is clear too |
| Both Google APIs | Google recommends one and gateways serve the other |
| Nothing stored by the provider | The log must be able to rebuild every request |
| Built into core | One copy of the transport, redaction, and frozen encoders ([ADR-0089](../adr/0089-provider-apis-are-built-into-core.md)) |
