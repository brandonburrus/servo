---
type: Technical Spec
title: Providers
description: The Provider encoder contract, retry policy, prompt caching, and how a model id resolves to a named endpoint.
tags: [spec, tech, providers]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:26:31Z" }
---

# Providers

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0004](../adr/0004-chat-completions-only-core.md)

A provider is a thin deterministic encoder from the canonical transcript to one wire format. It is not the place for policy, retries beyond transport failure, or conversation state.

## Providers

The core ships one provider, `chat_completions`: the OpenAI-compatible `/v1/chat/completions` wire format, `messages[]` plus `tools[]` with SSE streaming. OpenAI, OpenRouter, LiteLLM, vLLM, Ollama, Azure, and GitHub Models all speak it ([ADR-0004](../adr/0004-chat-completions-only-core.md)). Other providers are plugins implementing the same trait plus a `ProviderFactory` registered through `Registry::provider`, keyed by the `api` value. A configured endpoint (`providers.<name>`, see [Configuration](config.md#configuration)) names its implementation through `api`; the host resolves the endpoint's URL, key, `extra_body`, and headers, then asks the registered factory to build a provider for that endpoint and model. An error a factory returns is scrubbed of the credentials it was handed (the key, header and `extra_body` values, base URL userinfo and query) before it reaches a diagnostic, with or without a redactor, because no redaction boundary knows those values yet. One factory serves many endpoints, and the built-in `chat_completions` provider is registered through the same path as a plugin (by the required `core` plugin). No API id is special-cased in config extraction: structural config loading reads `providers.*.api` as a string, and post-registration validation in `PluginSet::validate_config`/`validate_runtime` refuses an `api` no enabled plugin implements, naming the configured key and the registered api ids; the `messages` hint names the planned Anthropic provider (`F9`/`S23`).

`ProviderEndpoint`'s `Debug` output redacts the key and every header and
`extra_body` value, showing only their names, and the userinfo, query, and
fragment of the base URL, so a plugin that logs one leaks no credential. The
host's own `Endpoint` and `ProviderConfig`, and the built-in provider, follow
the same rule through `redacted_url`.

```rust
pub struct ProviderEndpoint {
    pub api: String,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub extra_body: Map<String, Value>,
    pub headers: BTreeMap<String, String>,
}

pub trait ProviderFactory: Send + Sync {
    fn api(&self) -> &str;
    fn create(&self, endpoint: &ProviderEndpoint, model: &str)
        -> Result<Arc<dyn Provider>>;
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> &str;
    /// Deterministic: same request + encoder_version => identical bytes.
    fn encode(&self, req: &ModelRequest) -> Result<WireRequest>;
    fn encoder_version(&self) -> u32;
    fn accepts_reasoning_effort(&self, effort: &ReasoningEffort) -> Result<()> { Ok(()) }
    async fn send(&self, wire: WireRequest, cancel: CancellationToken)
        -> Result<BoxStream<'static, Result<ModelDelta>>>;
}
```

Every async trait method in `servo-agent-sdk` is written as `async fn` under `#[async_trait]`. A plugin author writes the obvious signature and the macro does the boxing; a hand-rolled `BoxFuture` return made each implementation pin its own future and read as a lifetime puzzle in the spec.

- `encode` must be deterministic. Structs serialize in field order and `HashMap` is forbidden in wire types, so the stored hash can be checked by re-encoding.
- **A failure names what it was talking to.** A non-2xx answer records the URL it earned alongside the excerpt of the body, because a status alone does not say whether the host, the path, or the model was wrong — and a 404 is almost always the path. A transport failure keeps the client's own message, which already carries the URL.
- **Reasoning effort is canonical on the request.** `ModelRequest.reasoning_effort` carries the one level the turn asks for, or nothing when no control applies. The core validates the level against the model's configured levels and `Provider::accepts_reasoning_effort` before building the request, and a provider refusing it means the round fails without sending anything; the trait default accepts every valid level, and a dialect with no such knob overrides it to refuse. `chat_completions` (encoder version 4) writes `reasoning_effort` only from the canonical field: when present the canonical level wins over `extra_body`/`params` for that key, and when absent the key is removed so a stale configured value cannot turn reasoning on. An absent effort puts no field in the body, so endpoints without reasoning control see unchanged bytes. Older encoder version 3 logs fail replay with the encoder-version mismatch.
- **Prompt caching is an encoder concern, not transcript content.** The same conversation must produce the same cached prefix, so each request is the previous one with more after it: the system prompt, the tool schema, and every earlier message encode to the same bytes, and nothing volatile (clock, session and request ids, the tool's working directory) is in any of them (`S346`; the `extends_previous` scenario assertion holds the E2E suite to it). The prompt's `date` is the day it was rendered, so a resume or `/reload` on a later day renders it again. Provider cache markers exist on the wire only: they never enter `events.jsonl`, and the transcript records only the usage a reply returned, never whether a request hit. A miss changes cost and latency, never what the model reads.
  - **Caching is declared, not guessed.** `providers.<name>.caching.mode` and the model's own override say how the endpoint's cache is fed: `prefix` (the default) caches the longest shared prefix by itself and is sent nothing extra, `markers` caches only where it is told to, and `none` is the same bytes as `prefix` with no notice about what invalidates a cache. The resolved mode rides the model's `ReasoningProfile` through start, switch, reload, and child, and the session puts it on each `ModelRequest` as `cache_markers`, which a `ModelRequest` hook may change and the record keeps (`model.request.cache_markers`, absent when off), so a replay encodes the same bytes.
  - **Reads and writes are carried as reported.** The reply's usage goes onto `model.response` as `input_tokens` (the whole prompt), `cached_tokens`, and `cache_write_tokens`, in the spellings of [protocols](protocols.md#event-schema), and F102 shows no hit rate: anything the model reads would then depend on whether a request hit, which `S350` forbids. Hit rate and discounted cost belong to the cost surfaces of `F12` (`S74`, `S328`, `S330`), which read these two fields.
  - **Markers.** In `markers` mode `chat_completions` writes every system, user, and tool message as a list of text parts, whether or not it carries a breakpoint, and puts `cache_control: {"type":"ephemeral"}` on the last text part of at most three: the system message, the message before the newest assistant message (where the previous request ended, so the provider finds the entry it wrote), and the last message. Assistant messages and empty texts are never marked, and the count never exceeds Anthropic's limit of four. Byte identity across requests holds in `prefix` and `none` mode; in `markers` mode it holds up to the breakpoints, which move one request at a time and change nothing else. Whether a gateway honors a marker on a tool message is not documented by the gateways this was written against, so the mode is opt-in. LiteLLM documents that a marker on a Gemini request moves that prefix out of Gemini's implicit cache, so keep those endpoints on `prefix`.
- **Headers are transport, not encoded content.** The encoder sets `authorization`, `content-type`, and `accept`, and an endpoint may add more from `providers.<name>.headers`; none of them enter `encode`'s bytes, so the stored body hash stays verifiable and a header can never change what the transcript records. Names and values are checked when the provider is built at startup, so a malformed one fails there instead of on the first request.
- **Retry** (core, wrapping `send`):
  - Retries on connect/timeout errors and HTTP 408, 409, 429, 5xx, and 529.
  - Backoff is exponential: base 1s, factor 2, full jitter, at most 60s per wait, at most 6 attempts. `Retry-After` is honored.
  - A failure before the first delta reaches the loop retries the whole request. After that the turn fails instead: the transcript already holds text a retry would repeat, so the provider reports it as a non-retryable error ("the reply broke off"). Text counts as sent once it is queued for the screen, not only once it has been drawn, so a read that carries one whole event and breaks off in the next one is already past the point of no return.
  - **Deltas are display-only; the text they spell out is not.** Broadcast deltas are never persisted, because a partial word is not a record of anything. When the reply breaks off, the loop commits the text it did accumulate as one `model.response` before the turn ends with an error: the unfinished tool calls in it are not executed, `finish` reason is `error` rather than `stop` (the reply did not stop, so recording a stop would describe a turn that ended normally), and a resume shows exactly what the model had said. Without that commit a resume would show a turn that produced nothing, which is not what happened.
- **Malformed tool call:** if the arguments JSON is invalid, or `command` or `description` is missing, the model gets a tool result `invalid arguments: <serde error>` and the turn continues. A `description` that arrived as blanks is refused the same way, with `invalid arguments: `description` is required and was empty`, because a value that says nothing is the missing label it was meant to be.
- **Deprecated tool-call shape.** An endpoint older than `tool_calls` answers with one `message.function_call` or `delta.function_call` object and ends with `finish_reason: "function_call"` (older vLLM, Ollama, and LM Studio builds). It is read as the one call it is: the name and argument fragments become a tool-call delta, the ending is recorded as `tool_calls` rather than an unknown ending, and the call is named `call_legacy_0` because the older shape carries no id. `tool_calls` wins when a single message carries both, and a stream that mixes them follows the shape that carried the first call, so one call is not drawn or run twice. An endpoint that sends neither shape decodes exactly as it did before.
- **Streaming is the default.** The provider sends `stream: true` and reads the reply as it arrives, decoding each SSE event into the same deltas a whole body produces — text, one delta per tool call, then `finish` — so the loop cannot tell which mode produced them. A chunk's reasoning field is decoded rather than parsed past: `reasoning_content` becomes its own delta kind, and an assistant message's reasoning is echoed back, because a thinking-mode endpoint that is sent tools rejects a request that drops it (`S394`, `S395`). A reply that carried none encodes with no field at all, so an endpoint that never reasons sees exactly the bytes it saw before. It also sends `stream_options.include_usage` so the token counts still arrive, in the final chunk. `--no-stream` (and the evals) send `stream: false` and decode the one body at once. The encoder decides `stream`, so a hook or an endpoint's `extra_body` cannot turn it on or off by accident; the flag travels in `params`, which is also where the record of what was sent keeps it.
- A streamed reply states `finish_reason` in one chunk and its usage in a later one, so `finish` is held back until the stream ends and is emitted once with both.
- A single request times out after 600s of wall clock, covering the whole stream, surfacing as a timeout (and so a retry only if no delta arrived).
- **The model can change mid-session.** A switch resolves the new name against the same config the run started with, builds the provider for the endpoint it lands on, and commits `model.changed{provider, model, api}` before the next turn asks anything; the provider is replaced between turns, never during one, so the reply a turn is waiting on is finished by the encoder that was asked for it. A name that does not resolve, or an endpoint whose key is not set, fails the switch and leaves the session on the model it was using: nothing is committed until the new provider exists. Asking for the model already in use commits nothing. A switch whose resulting effort the new provider refuses (`accepts_reasoning_effort`) fails the same way. A switch also resolves the new model's reasoning profile and restores the level remembered for that provider/model when the new model declares it; a remembered level it no longer declares is dropped, and without a remembered level the new model's configured default (or no control) applies. `reasoning.changed` is committed after `model.changed` whenever the effective override changes or a remembered level is dropped. The last `model.changed` in the log is the session's model, so `meta.json`, `session ls`, and a resume all read the switch rather than the model the run began with. A switch also selects the registered factory for the endpoint's `api`, and an unknown factory fails the switch like any other unresolved name. `/reload` rebuilds the provider from the refreshed config/plugin set while keeping the selected model/provider names; if the endpoint's api is no longer registered, the reload fails and the old provider stays. `servo session inspect request` replays the built-in `chat_completions` encoder and reports an unsupported api rather than guessing; custom API encoders are not part of the stored-request replay contract.
