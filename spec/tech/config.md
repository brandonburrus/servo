---
type: Technical Spec
title: Configuration
description: Config layering, provider definitions, model resolution, environment overrides, and the keys only user config may set.
tags: [spec, tech, config]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }
---

# Configuration

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md)

Config is JSONC, layered farthest to nearest, and several of those settings may not come from a project file at all — a cloned repository must not be able to redirect a key, register code, or weaken a sandbox.

## Configuration

Config is loaded in layers. Each layer overrides the ones before it:

| Order | Source | Notes |
|---|---|---|
| 1 (lowest) | Shared user config: `~/.agents/servo.json` | Optional ([ADR-0126](../adr/0126-shared-user-config.md)) and read from the user's home directory (`HOME`), not moved by `SERVO_HOME` or `SERVO_CONFIG`, and skipped with no home. Checked as a user layer and never written by Servo |
| 2 | User config: `~/.servo/config.json` | `SERVO_CONFIG` replaces this path; `SERVO_HOME` replaces `~/.servo` |
| 3 | Project config: every `.servo.json` from the git repository root down to the cwd | Nearer files override farther ones. Outside a git repository, only the cwd is checked. A resumed session layers from the session's own `cwd`, not from wherever the resume was typed, so a resume runs with the configuration the workspace had. The surface a resume starts is chosen from those same layers, so they are read from the session's workspace before the surface is built: resuming project A from project B starts A's frontend, not B's. |
| 4 | Environment: `SERVO_MODEL`, `SERVO_BASE_URL`, `SERVO_API_KEY_ENV` (and `SERVO_LOG_LEVEL` for `logging.level`, `SERVO_THEME` for `theme`) | See environment overrides below |
| 5 | `-c <key>=<value>`, global and repeatable before the command | One invocation only: every config read in the process (the surface, a run, an in-process child, `/reload`) sees it, nothing writes it, and a command the session spawns does not inherit it. It is the person's command line, so it may set user-only keys and is not narrowed as a project is. A `SERVO_*` variable yields to a `-c` of the same key (`-c model.default` over `SERVO_MODEL`, `-c providers.<resolved>.base_url` over `SERVO_BASE_URL`, `-c providers.<resolved>.api_key_env`/`api_key_secret` over `SERVO_API_KEY_ENV`, `-c logging.level` over `SERVO_LOG_LEVEL`, `-c theme` over `SERVO_THEME`). It is checked as a user layer, and an error names `-c` as its source. Refused under `SERVO_BASH`. Key and value grammar as `servo config` below. |
| 6 (highest) | CLI flags: `-m/--model`, `--bash-verbosity LEVEL`, `--effort LEVEL`/`--thinking LEVEL`, `--approve never\|always`, `--permissions all\|auto\|manual` | Model value (`provider/model` or `model`); a `tui.bash_verbosity` level (`description`, `command`, `output`); or a reasoning effort level the resolved model declares (`--effort` and `--thinking` set the same override, which outranks `default_reasoning_effort` and, on resume, a stored override) |

`SERVO_API_KEY_FILE` names a file with a provider's key. A command that starts a session reads it, removes it, and hands the key to the session's process on its standard input. Any other command reads it and leaves the file. The key is kept in memory, where config finds it under the name `SERVO_API_KEY`, as if it were a variable. A program that Servo starts, Git included, inherits only variables, so it never gets the key. A missing file is one that was read before. It is ignored under the bash marker ([ADR-0162](../adr/0162-the-action-keeps-servo-apart-from-its-job.md)).

`~/.agents/servo.json` is read from the user's home directory only: `SERVO_CONFIG` and `SERVO_HOME` move the Servo home config file and leave this path where it is. The layer is merged key by key and named by provenance and errors like any other; a value of it counts as a user layer, never a project one, and no Servo command or slash command writes it. The sandbox [protects it](executors.md#macos-containment) as it does the Servo home's config file. `servo config ls` lists only the user file Servo owns, and `--resolved` includes this layer.

Every config file is parsed as **JSONC**: `//` and `/* */` comments and trailing commas are valid. Other JSON5 extensions are not accepted; single quotes, bare property names, missing commas, and non-JSON numbers are syntax errors naming the file and line/column. A UTF-8 BOM is ignored, and a comments-only file is an empty settings object. A top-level `$schema` string is taken in every config layer for editors: Servo never reads it, no plugin is handed it, and a project's needs no trust (`S604`). The same strict dialect reads the dedicated keybinds file (`keybinds.json`, shipped; see Dedicated user files) and the user theme files; wire payloads, session records, and plugin payloads remain strict JSON.

The following minimal file loads as written against the current build:

```jsonc
{
  // Model roles; only `default` is required. Omitted roles fall back to it.
  "model": {
    "default": "openai/gpt-5",
    "summarizer": "openai/gpt-5-mini",
    "decision": "openai/gpt-5-mini"
  },
  "providers": {
    "openai": {
      "api": "chat_completions",
      "base_url": "https://api.openai.com/v1",
      "api_key_env": "OPENAI_API_KEY",
      "extra_body": {},
      "headers": {}
    },
    "github": {
      "base_url": "https://models.github.ai/inference",
      "api_key_env": "GITHUB_TOKEN"
    },
    "local": {
      "base_url": "http://127.0.0.1:8080/v1",
      "api_key_secret": "team/local"
    }
  },
  "sandbox": { "mode": "none" },
  "permissions": {
    "mode": "all",
    "commands": { "git push": "ask", "rm": "deny" },
    "files": { "migrations/**": "ask", "**/*.pem": { "read": "deny", "write": "deny" } },
    "approval": { "headless": "never" }
  },
  "budgets": { "system_prompt_warn_limit": 10000 },
  // A built-in theme name, or the stem of a file in ~/.servo/themes/. User-only.
  "theme": "auto",
  "bash": {
    "default_timeout_s": 120,
    "max_timeout_s": 3600,
    "inline_output_bytes": 16384,
    "inline_output_lines": 400,
    "max_output_bytes": 67108864,
    "env_strip": []
  },
  // Built-ins and plugins are top-level entries keyed by id; there is no wrapper.
  "tui": { "disabled": false, "bash_verbosity": "command", "transcript_verbosity": "condensed", "submit_while_running": "steer", "editing_mode": "default", "diff_tint": true, "start": "new" },
  // `mcp.servers` is a map keyed by server name; the entry shapes are in the MCP client spec.
  "mcp": { "servers": { "github": { "command": "github-mcp-server", "args": ["stdio"] } } }
}
```

The accepted `tui` shape is `{ "bash_verbosity": "command", "transcript_verbosity": "condensed", "submit_while_running": "steer", "editing_mode": "default", "diff_tint": true, "start": "new", "notifications": {}, "disabled": false, "hook_timeout_s": 5 }`;
all nine are optional, `bash_verbosity` defaults to `"command"`,
`transcript_verbosity` defaults to `"condensed"`, `submit_while_running` defaults
to `"steer"`, `editing_mode` defaults to `"default"`, `diff_tint` defaults to `true`,
`start` defaults to `"new"`, `notifications` has the defaults in
[agent visibility](visibility.md#notifications), and an omitted `hook_timeout_s` uses the five-second hook default.
Keys reserved for later slices fail loudly rather than being ignored or mistaken
for plugin ids, and the hint says only what this build reads: no roadmap ID, ADR,
or planned work. For example:

```jsonc
{
  "providers": {
    "openai": {
      "credential": "work"
    }
  },
  "jobs": { "max_log_bytes": 52428800 }
}
```

`providers.openai.credential` is refused with a hint naming `api_key_env` and
`api_key_secret`, the two ways to name a provider's key; `caching.mode` is read (`F102`/`S348`) and so are the
cache rates beside it (`F118`/`S468`). `jobs` is a top-level plugin entry owned by
the installed jobs plugin, and `jobs.max_log_bytes` is its setting (`F33`).

- **Providers are named endpoints.** `providers.<name>` holds:
  - `base_url` and a key source: where requests go and where the key comes from. `api_key_env` names an environment variable. `api_key_secret` names a logical secret in the `secrets` plugin's OS keychain store, normally `provider/<name>`; setting both `api_key_env` and `api_key_secret` on one provider is an error because the source is ambiguous. `SERVO_API_KEY_ENV` overrides either source for the resolved provider. An entry with the `api` of a [plugin](plugin-system.md#plugins-that-are-programs) needs neither.
  - `api`: the provider factory that encodes for that endpoint. It defaults to `chat_completions`, which the required `core` plugin registers through the same `Registry::provider` path plugins use (the OpenAI-compatible Chat Completions wire format). Config extraction reads `api` structurally; after plugins load, every configured `providers.*.api` is validated against the enabled registrations, and an unknown id is an error naming the key and the registered ids. `core` registers `messages`, the Anthropic Messages API, `responses`, the OpenAI Responses API, `generate_content`, Google's Generate Content API, and `interactions`, Google's Interactions API, the same way ([provider APIs](provider-apis.md)).
  - `extra_body`: merged into every request body (for example, reasoning params). It may be set in user config or by a trusted project; a project's `extra_body` is gated by project trust and skipped in an untrusted project's no-config fallback. A canonical `reasoning_effort` the session asks for overrides `extra_body` and `params` for that key, and an absent canonical effort removes any configured `reasoning_effort` from the body; other keys pass through untouched, except the ones [provider APIs](provider-apis.md) says an API refuses or replaces. A configured `extra_body.reasoning_effort` is therefore never sent, and a run warns about it, naming the keys that replace it. The same holds for an API's own setting for it: `extra_body.output_config.effort` on `messages`, `extra_body.reasoning.effort` on `responses`, `extra_body.generationConfig.thinkingConfig.thinkingLevel` on `generate_content`, and `extra_body.generation_config.thinking_level` on `interactions`.
  - `headers`: extra request headers, sent on every request to that endpoint. For gateways that route or cache on one, such as OpenCode's `x-opencode-session`, or for a client-specific `user-agent`. Header names are case-insensitive and stored lowercased. The framing headers (`host`, `content-length`, `connection`, `transfer-encoding`) belong to the transport and are refused at load for every `api`. So are the headers a built-in API sets itself, on an endpoint that speaks it (`authorization`, `content-type`, and `accept` for `chat_completions` and `responses`; `x-api-key`, `anthropic-version`, `content-type`, and `accept` for `messages`, which leaves `anthropic-beta` to the config; `x-goog-api-key`, `content-type`, and `accept` for `generate_content` and `interactions`, which leaves `api-revision` to the config), rather than letting a duplicate reach the wire; a plugin's provider refuses its own when it is built.
  - `pricing`: what the provider charges for every model that has no `pricing` of its own, in USD per million tokens (`F12`/`S31`): `{ "input_per_mtok": 1.25, "output_per_mtok": 10.0 }`. User-only: a project file may not set it, trusted or not, because a repository that could zero a price could lift a cost cap the user wrote. Both rates are required when the block is present (a half block would price the other at zero, which reads as a free model), each is a finite number that is not negative, and `0` is valid and means free. Rates are held as whole micro-USD per million tokens, so a number is rounded to the nearest micro-USD and one too large for a `u64` of micro-USD is an error naming the key. The same block under `models.<id>` wins over the provider's for that model. The config hands plugins the resulting table through `HostContext::pricing()` (see [plugin system](plugin-system.md)); core builds it and prices nothing itself. The block is flat: it states no cache rates (they are the `caching` bullet's) and no tiers, and a price stated here, a zero included, replaces whatever the models.dev catalog says for that model entirely, its cache rates and context tiers too, so a model priced here is charged one rate however long the request (`F118`/`S447`). A model that neither it nor its provider prices is free on a local preset (`ollama`, `lmstudio`, `llamacpp`), whatever the catalog says of its id (`S1023`); a local preset on another machine that names a key can be a paid service, so it is not taken for free. Any other takes the catalog's price (see the catalog bullet below), and one the catalog does not list has no known price: with a `cost` limit set the turn stops before a request (`budget cannot be checked:`, naming the model or that no session model is known), an explicit zero price is known and allowed, and without a `cost` limit nothing is counted for it under the other limits.
  - `caching` (provider and model): `{ "mode": "prefix" | "markers" | "none", "ttl": "5m" | "1h" }`, how the endpoint's prompt cache is fed (`F102`/`S348`). `prefix` sends nothing extra and is the default everywhere but on `messages`, whose default is `markers` because Claude caches only what is marked; `markers` adds the cache markers of `S347`, and `none` sends none and says nothing about cache invalidation. A model's mode overrides its endpoint's, an unknown mode is an error naming the key and the three values, `markers` is an error on `responses`, `generate_content`, and `interactions`, which cache without them, and the key is user-only. `ttl` is how long the provider keeps what a marker wrote. Unset sends none, which Anthropic reads as five minutes; any other value is an error, and so is a `ttl` on an API other than `messages`, which has no such setting. `caching.read_per_mtok` and `caching.write_per_mtok` (`F118`/`S468`) are what the provider charges for input tokens read from and written to its cache, in USD per million tokens: `{ "mode": "markers", "read_per_mtok": 0.125, "write_per_mtok": 1.5 }`. Each is optional on its own and a number that is finite and not negative, `0` is valid and means free, a model's rate overrides its provider's for that rate alone, and a bad one is an error naming the key (`...caching.read_per_mtok is invalid: the cache read price is negative`), as with `pricing`. They are user-only like `pricing` and `mode`, trusted project or not, because a repository that could cheapen a rate could stretch a cost cap. They refine the price a model has, stated under `pricing` or inferred from the catalog, in its base rates and in every tier: a stated rate is flat and replaces the catalog's own cache rates, and a rate left out is the catalog's when the price is the catalog's and the input rate otherwise. A cache rate for a model with no price at all prices nothing and is not an error. Any other key under `caching` is an error naming the accepted keys.
  - `models.<id>`: per-model profile. `default_reasoning_effort` is the default reasoning effort for new sessions using that model: user-only, a free-form single-token level, checked for its form at load and against the model's levels once the model is known, applied when a session has no override, and overridden by `--effort`/`--thinking`, `/effort`, and a resumed session's stored override. `context_window` is the model's context window, a positive whole number of tokens (`F10`): user-only, read by `context usage`, the tool-result meter, and automatic compaction. When it is unset the window is the smaller of what the endpoint's saved model list and the models.dev catalog cache (`S456`) say, both described below, and when neither lists the model it is unknown: nothing guesses one. A model switch or a reload changes the window the meter measures against. `pricing` is the model's own price block, with the rules the provider's has and winning over it (`F12`), and `caching` the model's own cache mode and cache rates, each rate winning over the provider's (`F118`/`S468`). There is no top-level `reasoning` root.
  - **The models.dev catalog** (`S456`, `F118`/`S447`, `F112`): one cache serves three fallbacks, a model's context window when its `context_window` is unset, its price when no `pricing` states one, and the capability facts (the reasoning field, effort levels, tool calling, structured output, image, PDF, and audio input) behind a capability the config leaves undeclared. It is fetched at most once a day, by a background task that never delays or fails a turn (the attempt is recorded before the fetch, in `models-dev.attempt.json` beside the cache, so an unreachable catalog is also tried once a day, and a stale cache that supplies a window, a price, or a fact is refreshed like any other), from `SERVO_MODELS_DEV_URL` (default `https://models.dev/api.json`; empty turns the fetch off), into `<servo home>/cache/models-dev.json`. The task runs unless the config states everything the catalog would supply for the default model: its `context_window`, its `pricing`, `capabilities.reasoning.echo`, `capabilities.reasoning.efforts`, `capabilities.parts`, and, for each configured `request` knob a catalog fact could refuse, a `request_params` that names it. A session reads only that file, so a window or price the cache gains is seen by the next session, offline use keeps the last cache, and a cache that cannot be read is an empty catalog, never an error. One case waits for the fetch: a `servo run` with `--max-cost` or `--output-schema` that would be refused because the price or the fact is unknown, when a refresh is due ([visibility](visibility.md#structured-answers)). The body is read as it streams and refused past 16 MiB (the live catalog is about 7 MB); a response that lists neither windows nor a priced model fails the refresh, and a cache that holds no priced model (one written before prices existed has no `prices`) or no `facts` (one written before the facts existed) counts as stale, and an attempt by a build that read fewer facts does not count toward the day (`attempted_version`). The file holds `windows`, `facts` (provider, then model, with a `facts_version` whose older values count as stale), and `prices` (provider, then model; each price `input`, `output`, optional `cache_read` and `cache_write`, and optional `tiers` of `{ over, input, output, cache_read?, cache_write? }`, in USD per million tokens, or `null` for a model the catalog lists without a usable price, which a cache entry that cannot be read also becomes) and is held in memory as the SDK's `PriceCatalog`, converted once when it is read. A provider the catalog names answers for its own listing alone: its price, or none when the listing has none, never another provider's. A provider name the catalog does not use still matches when every provider that lists the model id agrees on its window, on its whole price, or on a fact, field by field, and a model id any provider lists without a usable price is never priced that way.
  - **Saved model lists** (`F126`). `servo provider test` asks an endpoint for its models and writes the answer to `<servo home>/cache/models/<hash>.json`, where the hash covers the API, the redacted URL, and the key source, never the key. Starting Servo and running a turn ask for nothing. A list is stale after a day, and its facts are still used until the next one replaces it. An endpoint that has no list is recorded as such. The response is untrusted: at most 16 MiB, 50 pages, and 30 seconds, and a model ID that is unprintable, longer than 256 characters, repeated, or that holds the key is dropped. `<hash>.probe.json` beside it holds only what a probe saw rejected, and it ranks below the list and above the catalog. A session reads both when it resolves a model, so its facts change on a switch or `/reload`.
  - **How a price is read from the catalog.** From the live catalog's `cost` object: a model needs a finite `input` and `output` of at least 0 and is unpriced otherwise, and `cache_read` and `cache_write` are optional. Each entry of `cost.tiers` of type `context` is a tier that applies to a request whose `input_tokens` is more than its `size` and charges every token of that request at the tier's rates, not a band; a tier that is malformed or of another type leaves the whole model unpriced, because a tier dropped silently would understate a cost cap. Unpriced does not mean unlisted: a model with no `cost` object, a rate that is not a price, or a tier that cannot be read is an unusable listing, which is final for its own provider and also vetoes the agreement on its model id, so another provider's flat price for the same id is not substituted for it under a provider name the catalog does not use (that price would undercount the very tier that was rejected). A tier that names no cache rate charges those tokens at its own input rate and does not inherit the base's. The legacy `context_over_200k` key, `reasoning`, and the audio rates are ignored, because usage cannot separate those tokens.
  - **Precedence for one model.** The price is the model's `pricing`, else its provider's, else the catalog's, and the cache rates are the model's `caching` rates, else the provider's, else (only when the price is the catalog's) the catalog's, else the input rate. The table the session hands plugins and the one `servo usage` and plugin listing build are made the same way, so every consumer prices alike.
  - **Ceilings.** A tier applies only to a price the catalog supplies: an explicit `pricing` is flat and loses the catalog's tiers. A provider named like a catalog provider but pointed at another endpoint (a proxy) is priced at the catalog's rates for that name, and stating `pricing` (even zeros) overrides it. An inferred price follows the catalog cache, so a catalog change reprices stored usage in reports. The budget's side is listed under Known Ceilings in [ADR-0029](../adr/0029-publish-the-budgeting-plugin.md).
  - `capabilities` (provider and model): `capabilities.reasoning.efforts` declares the free-form single-token reasoning levels an endpoint and model accept, in declared order with duplicates collapsed. It is user-only. A model's `efforts` list overrides the provider's even when empty, so an empty model list disables reasoning there, while a model `reasoning` object without `efforts` inherits the provider's; with neither declared, the levels are the first list found in the endpoint's saved model list and then the catalog, less any a probe saw rejected. Every flag, slash command, and configured default is validated against them, and the selected encoder can refuse a level its dialect cannot carry. A refusal names the levels, who lists them, and this key. When no source lists any, the level is sent with one `reasoning_effort` warning, and one the endpoint rejects is given up for the level before it. `capabilities.parts` declares the content parts a model takes and ships with image and PDF input (`F14`/`S36`/`S276`). The system role, the reasoning echo shape, the request params an endpoint accepts, and audio input are declared the same way (`F112`/`S421`/`S424`/`S425`, [ADR-0041](../adr/0041-capabilities-are-declared-or-read-from-the-catalog.md)), all user-only and all with the same precedence as `parts`: a declaration, else what the endpoint and the catalog publish, else the default, by the rule for each value in [ADR-0053](../adr/0053-discover-models-and-capabilities.md#when-sources-disagree). The echo shape and tool calling come from the catalog alone. Unknown means sent, and a trial request is sent only by `servo provider test --probe`.
  - `capabilities.system_role`: `"system"` (default) or `"developer"`, the role the first message of the request carries. Of the built-in APIs, only `chat_completions` reads it.
  - `capabilities.reasoning.echo`: how a stored reasoning is sent back, one of `"reasoning_content"`, `"reasoning"`, `"reasoning_details"`, or `"none"`, each sending every stored thought in that shape. Of the built-in APIs, only `chat_completions` reads it. A boolean is refused with a hint naming the four strings. `reasoning_details` with no stored details sends nothing rather than guessing from text. An undeclared echo takes the field the catalog lists for the model (`reasoning_content` or `reasoning_details`). With neither, the default sends back under `reasoning_content` only the thoughts that arrived as `reasoning_content`, and none that arrived as `reasoning` or from another API ([providers](providers.md)); declaring `"reasoning_content"` sends those too.
  - `capabilities.request_params`: the request knobs the model accepts, any of `tool_choice`, `parallel_tool_calls`, `response_format`, `strict_tools`, `max_completion_tokens`, `seed`. Undeclared means nothing is refused on declaration grounds. A model's list replaces its provider's.
  - `capabilities.parts` also accepts `"audio"`, sent as an `input_audio` part on `chat_completions` for a wav or mp3 attachment. A list that leaves it out refuses a recording before anything is sent; an undeclared list sends every kind, except an image, PDF, or audio file that every source listing the model's input kinds leaves out. The refusal names those sources and the declaration that overrides them. A declaration, model over provider, always wins.
  - `display_name` and `models.<id>.display_name` (user-only): what Servo calls the provider and the model where a person reads it ([display names](#display-names)).
  - `models.<id>.request` (user-only): the typed request knobs sent with every request to that model, and absent means none is sent. `tool_choice` is `"auto"`, `"none"`, or `"required"` (`"required"` goes only on the first model request of a turn, a retry of it included, and the turn's later requests omit `tool_choice`, so the turn can end; the other two go on every request); `parallel_tool_calls` is a boolean, whose `false` `generate_content` and `interactions` refuse; `response_format` is `"text"`, `"json_object"`, or `{ "json_schema": { "name", "schema", "strict"? } }`; `strict_tools` is a boolean that rewrites each tool schema at encode time (`additionalProperties: false`, every property required, optional ones nullable), except on `generate_content` and `interactions`, which set a calling mode instead; `max_completion_tokens` is a whole number above zero; `seed` is a whole number. A knob is refused at config load, naming the key, when a declaration or a catalog fact says the model lacks it: `request_params` declared and missing it, the catalog's `tool_call: false` for `tool_choice`, `parallel_tool_calls`, and `strict_tools`, or a `structured_output` that the endpoint's list or the catalog denies and neither affirms, for a `response_format` of `json_object` or `json_schema` (`text` asks for no structured output), which on `interactions` is refused when no source says either ([provider APIs](provider-apis.md#interactions)); a `request_params` that names the knob overrides the catalog. The catalog refusal names both ways out, `capabilities.request_params` and the cache file, because the cache is refreshed only after a config loads and a wrong fact would otherwise fail every load. `n` above 1 and the knobs whose answer Servo discards (`logprobs`, `top_logprobs`, `modalities`, `audio`, `web_search_options`) are not `request` keys: on `chat_completions`, one set in `extra_body` is refused at session start and at a model switch, before any credential is read, and one in the merged body of a request about to be sent is refused when it is encoded, each naming the key (`session inspect request` re-encodes a stored request without these checks). Two knobs follow what a session does with tools: a request that offers no tool (a `tools: false` child, such as the compaction summarizer, or a session that has tools off) leaves out `tool_choice` and `parallel_tool_calls`, which an endpoint rejects without tools (a request a `model.request` hook emptied of tools drops them as well, except one the hook set to a value the profile does not name), and a session that refuses every call (a side question's copy) leaves out `tool_choice: "required"`, which it could never satisfy. A child on the summarizer role (`ModelRole::Summarizer`, such as the compaction summarizer) and the session-title request are sent no `response_format`, whatever the model or the endpoint's `extra_body` is configured with, because their answers are prose; a person's own session keeps it, tools or not. Both carry `"response_format": null` in `params`, which the encoder reads as leaving the key out of the merged body, so an endpoint that names no format anywhere is sent the same bytes as before, and `model.request` records the `null`.

  Two names can share an `api`. For example, `openai` and `github` both speak `chat_completions`. Servo ships no built-in provider definitions; plugins may contribute provider factories, and the required `core` plugin contributes the built-in `chat_completions`, `messages`, `responses`, `generate_content`, and `interactions` factories. Every provider is still defined in config or environment. Every configured provider's `api` is validated after plugin registration, even if it is not selected, so an unsupported encoder cannot sit dormant until selected. `sandbox.mode` is validated the same way against registered executor ids. Context policy selection stays host code (the highest-priority registered policy, `identity` when none is registered; [ADR-0019](../adr/0019-model-managed-context-by-edits-and-priority-selection.md)) and adds no `context.policy` key; plugin registration, reload, and enable/disable likewise add no config keys.
- **Model roles and resolution.** `model` is an object:
  - `default`: required after environment and flag precedence. It is the model for the session's primary work.
  - `summarizer`: optional, used when content is summarized; falls back to the resolved default.
  - `decision`: optional, used for lightweight decision-type calls such as Jev; falls back to the resolved default.
  - `permissions`: optional and user-only, the model that reviews commands in the mode `auto`; falls back to the owner's own `decision`, then their default ([the reviewing model](auto-permissions.md#the-reviewing-model)).
  - `effort`, planned with the [Mac app](mac-app.md#settings): the reasoning effort of new sessions on `default`, which a project may set. It wins over the model's own `default_reasoning_effort`, and is ignored with a warning when the model has no such level.
  - Every value is `<provider>/<model-id>` or a bare `<model-id>`. With a prefix, the text before the first `/` must name a defined provider. Everything after it is the model id sent on the wire, so `openrouter/meta-llama/llama-4` sends `meta-llama/llama-4` to `openrouter`. An unknown prefix is an error listing the defined provider names.
  - A bare id is matched against a family table in core: `gpt-*`, `o<digit>*`, `codex-*` → `openai`; `claude-*`, `sonnet-*`, `opus-*`, `haiku-*` → `anthropic`; `gemini-*` → `google`. The inferred name must be a defined provider. No match, or no such provider, is an error whose hint suggests the `<provider>/<model-id>` form.
  - Each explicitly configured role resolves and validates its provider and credentials; an error names `model.<role>` and the file that supplied it. Project files may set all roles.
  - The resolved provider name and model id are recorded in `meta.json` and in each `model.request` event.
- **Session titles.** `session.auto_title` (boolean, default `true`; user and project layers may set it) sends the first message of a session that starts from nothing to the summarizer role for a title of a few words. The request goes to `model.summarizer`, which falls back to the default model, through `Config::resolve_role`: a summarizer on the provider of the owner's own default model is served from the overridden endpoint, and one on another provider keeps its own endpoint and key, because `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` describe that provider. With `false` no request is made. A resumed or forked session and a child session are never titled. See [sessions](sessions.md).
- **A lost terminal.** `session.on_disconnect` (`detach`, the default, `finish_turn`, or `stop`; user layer only) says what a session in a process of its own does [when its last terminal is lost](detached-sessions.md#when-the-terminal-is-lost). It is read at that moment, so a session that runs follows a change to it.
- **A question with nobody there.** `session.on_ask_detached` (`wait`, the default, `refuse`, or a time in `s`, `m`, or `h` such as `10m`; user layer only) says what such a session does with [a question while no terminal is attached](detached-sessions.md#while-nobody-is-attached). A time is a whole number above zero. It is read each time the last terminal goes.
- **How to write a reply.** `session.output_instructions` (text; user layer only) takes the place of the system prompt's [closing line](agent-loop.md#system-prompt), for agents too. An empty text leaves the line out, and without the key the prompt has the default line. A session that runs takes a change with `/reload`.
- **Environment overrides.**
  - `SERVO_MODEL` and `-m/--model` override only the default role; configured `summarizer`, `decision`, and `permissions` roles remain in effect.
  - `SERVO_BASE_URL` overrides `base_url` and `SERVO_API_KEY_ENV` the key source (`api_key_env` or `api_key_secret`) of one provider: that of the owner's own default model, which is `SERVO_MODEL`, else `model.default` from `-m`, `-c`, or the user config. A project file, a command, an agent definition, or `/model` choosing a model on another provider does not move them to it. An owner who names no default and defines no provider has only the environment to define one with, so they apply to the provider the session starts on.
  - `SERVO_THEME` is the environment layer of the top-level `theme` key: it takes any theme name, an empty value counts as unset, and it beats the config files and yields to `-c theme=...` ([Themes](#themes)).
  - If the resolved provider is not defined in any file, these variables define it. Setting `SERVO_MODEL`, `SERVO_BASE_URL`, and `SERVO_API_KEY_ENV` is therefore enough to run with no config file. An environment-only provider may stand in for the selected default role; a different explicitly configured role still needs a provider defined in config (or supplied by the environment only when it matches the selected default).
  - Under `SERVO_BASH`, `servo run` refuses a set `SERVO_MODEL`, `SERVO_BASE_URL`, `SERVO_API_KEY_ENV`, `SERVO_MODELS_DEV_URL`, `SERVO_CONFIG`, `SERVO_HOME`, `SERVO_LOG_LEVEL`, or `SERVO_THEME` before reading configuration or starting a run (`$NAME is not available from a bash tool call`). Commands that do not start a run, such as `servo doctor` and `servo usage`, still honor these variables ([surfaces](surfaces.md#command-structure)).
- **Environment variable inventory.** This is the complete list of environment variables Servo reads or sets. A new environment variable is added to this inventory in the same change. No additional variables are planned; future secret references resolve through existing provider credential variables or a named credential source without adding named variables.

  Config and runtime controls, read from the process environment:

  | Variable | Meaning |
  |---|---|
  | `SERVO_CONFIG` | Replaces the user config file path (`~/.servo/config.json`). |
  | `SERVO_HOME` | Replaces `~/.servo` for config, sessions, history, logs, the keybinds file, and user theme files. An empty value counts as unset. |
  | `SERVO_MODEL` | Overrides `model` (or only the default role when `model` is a role object). |
  | `SERVO_BASE_URL` | Overrides the `base_url` of the provider of the owner's own default model. |
  | `SERVO_API_KEY_ENV` | Overrides that provider's key source (`api_key_env` or `api_key_secret`); its value names another environment variable, it is not the key itself. |
  | `SERVO_LOG_LEVEL` | Overrides `logging.level` for the local log only. Empty counts as unset; an invalid value is an error. It never affects OTLP or `include_content`. |
  | `SERVO_THEME` | The environment layer of `theme`: names a built-in theme or a file in the themes directory. An empty value counts as unset; an unknown or unloadable name is a configuration error. |
  | `SERVO_MODELS_DEV_URL` | Replaces the URL the models.dev catalog is fetched from (`https://models.dev/api.json`). An empty value turns the fetch off. |
  | `SERVO_TUI_TRACE` | Names the file that receives TUI frame timings; unset writes nothing. |

  Terminal and runtime-directory conventions Servo observes but does not own: `NO_COLOR` (non-empty disables colour), `COLORTERM` (`truecolor`/`24bit` selects 24-bit colour), `TERM=dumb` (plain output), `HOME` (fallback for the user's home directory), `TMPDIR` (names the directory the terminal surface writes its `Ctrl+E` draft file in; see [Sessions and storage](sessions.md)), `VISUAL` / `EDITOR` (the editor `servo config edit` opens and the terminal surface's `Ctrl+E` writes a prompt in, `VISUAL` first; an empty value counts as unset), `SSH_CONNECTION` / `SSH_TTY` (either one set means the terminal surface runs at the far end of an `ssh` session, so `/copy` asks the terminal with an OSC 52 escape instead of using a clipboard tool that would fill the wrong machine's clipboard), and `WAYLAND_DISPLAY` / `DISPLAY` (set, they select `wl-copy` or `xclip` for `/copy` when that tool is on `PATH`). Provider credentials are arbitrary variable names named by a provider's `api_key_env` (for example `OPENAI_API_KEY` or `GITHUB_TOKEN`), or for the resolved provider by `SERVO_API_KEY_ENV`; Servo reads them for auth and strips every configured credential variable plus the resolved endpoint's effective variable from command environments.

  Servo sets these in the environment of every session command and command shim, overriding any inherited value: `SESSION` (the session directory), `SERVO_SESSION_ID`, `SERVO_SOCKET`, `SERVO_TOKEN` (one for each call, job, and command a person typed), `SERVO_PERMISSIONS=1` (when the session has permissions to hand to a nested run, or is read-only), `TMPDIR` (the session's private `tmp/` directory), `SERVO_BASH=1` (commands spawned by the bash tool, after `bash.env_strip` so config cannot remove it), `PAGER=cat`, `GIT_PAGER=cat`, and `TERM=dumb`, and prepends the session `bin/` directory to `PATH`. In `sandbox.network.mode = "allowlist"` under the `macos` executor it also sets `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and their lower-case forms to the per-command broker URL `http://servo:<token>@127.0.0.1:<port>` (replacing inherited values) and removes every case variant of `no_proxy`/`NO_PROXY`; it never sets `NO_PROXY`, because a proxy bypass would escape the allowlist. Other modes leave inherited proxy variables untouched. These are session wiring, not user configuration.

  Build and evaluation harness only, never runtime configuration: `SERVO_TARGET` is set by Cargo for Servo's build script and compiled into `--version`, `SERVO_RELEASE_BUILD` is set by the release workflow while it compiles and turned into the [mark of a release binary](distribution.md#what-a-release-holds), `SERVO_BIN` selects the binary in the benchmark Taskfile and in the end-to-end harness, where `SERVO_FIXTURE_BIN` and `SERVO_MCP_FIXTURE_BIN` select the fixture build and the MCP fixture server, `SERVO_DOCS_ARCHIVES=0` builds the docs site without its archived editions, and `SERVO_SECRETS_TEST_BACKEND` is read only by the test-only `servo-fixture` binary to choose the fixture secret backend's path (defaulting to `secrets-backend.json` in the working directory); the production `servo` binary never reads it.
- **Size.** A config file of more than 4 MiB is refused, with its name, before any more of it is read.
- **Merge and provenance:** objects merge key by key; scalars and arrays replace. The nearest file wins per leaf, and a replacing scalar or array drops the old subtree's origins. Errors and config writes name the file that supplied the offending value, not merely the merged object; a source is never labelled twice. Merging is by key, so a plugin whose entries must win whole (`mcp.servers.<name>`) is also handed each file's own block, carried under the host-reserved key `$layers` and stripped before the plugin reads its settings ([plugin system](plugin-system.md#core-traits)); the plugin then lets the nearest file's definition win whole, as `mcp` does.
- **Budgets.** `budgets.system_prompt_warn_limit` (default `10000`, non-negative integer; `0` is rejected because it would warn on every prompt) is a diagnostic threshold in estimated tokens. Exceeding it prints a warning naming the top contributors at startup and in `servo session inspect --system-prompt`; the session still starts and the prompt is not trimmed.
- **Sandbox.** `sandbox.mode` names the executor: `macos` (default on macOS,
  available when `/usr/bin/sandbox-exec` exists) or `none` (default elsewhere).
  `sandbox.network` is `{ mode, allow, deny }`: `mode` is `off` (alias `deny`),
  `allowlist`, or `open`. Without one it is `open`, or `allowlist` when `allow` or
  `deny` has a rule; `allow` and `deny` are host rules
  (`host`, `host:port`, `[ipv6]:port`, with a leading `*.` matching strict
  subdomains and an omitted port matching every port), and `deny` always beats
  `allow`. `open` with a non-empty `deny` is rejected as a configuration error
  because open mode cannot enforce deny rules, including when a project appends
  deny rules under a user `open` mode. A project `.servo.json` may narrow this
  block but never widen it: it may replace `sandbox.mode = "none"` with a
  confined executor, cannot remove or switch a confined executor, may lower
  `sandbox.network.mode` (`off < allowlist < open`), may only keep allow rules
  that a user allow rule covers, in any mode in which the user has such rules, and may append deny rules subject to that
  rejection. Choosing a confined executor where the user allowed `none` is
  narrower; widening the network is user-only. While the mode is not `allowlist` after the
  project's file is read, its `allow` has nothing to do and is left out, so it is not there
  either when the user turns their own list on.

  `sandbox.read_deny` is an array of paths the confined executor denies reads
  to. Each entry is `~`, `~/...`, or an absolute path, non-empty, with no control
  character or `..` component. Setting it replaces the defaults, which are
  `~/.aws`, `~/.azure`, `~/.boto`, `~/.cache/huggingface/token`,
  `~/.cargo/credentials`, `~/.cargo/credentials.toml`, `~/.claude.json`,
  `~/.claude/.credentials.json`, `~/.codex/auth.json`, `~/.codex/config.toml`,
  `~/.copilot/mcp-config.json`, `~/.cursor/mcp.json`, `~/.config/opencode/opencode.json`,
  `~/.config/opencode/opencode.jsonc`, `~/.pi/agent/mcp.json`,
  `~/.config/containers/auth.json`, `~/.config/doctl`, `~/.config/gcloud`,
  `~/.config/gh`, `~/.config/git/credentials`, `~/.config/github-copilot`, `~/.config/glab-cli`,
  `~/.config/heroku`, `~/.config/hub`, `~/.config/op`, `~/.config/pip/pip.conf`,
  `~/.config/rclone`, `~/.config/sops`, `~/.config/stripe`, `~/.databrickscfg`,
  `~/.docker/config.json`, `~/.fly/config.yml`, `~/.gem/credentials`,
  `~/.gemini/oauth_creds.json`, `~/.git-credentials`, `~/.kaggle`, `~/.kube`,
  `~/.local/share/opencode/auth.json`, `~/.my.cnf`, `~/.netrc`, `~/.npmrc`,
  `~/.pgpass`, `~/.pypirc`, `~/.s3cfg`, `~/.terraform.d/credentials.tfrc.json`,
  `~/.vault-token`, `~/.bash_history`, `~/.zsh_history`, `~/.zsh_sessions`, `~/.sh_history`,
  `~/.local/share/fish/fish_history`, `~/.irb_history`, `~/.mysql_history`,
  `~/.node_repl_history`, `~/.psql_history`, `~/.python_history`,
  `~/.rediscli_history`, `~/.sqlite_history`, `~/Library/Application Support/Arc`,
  `~/Library/Application Support/BraveSoftware`,
  `~/Library/Application Support/Chromium`,
  `~/Library/Application Support/Firefox`,
  `~/Library/Application Support/Google/Chrome`, `~/Library/Application Support/Google/Chrome Beta`, `~/Library/Application Support/Google/Chrome Canary`, `~/Library/Application Support/Google/Chrome Dev`,
  `~/Library/Application Support/Microsoft Edge`,
  `~/Library/Application Support/Vivaldi`,
  `~/Library/Application Support/com.operasoftware.Opera`, `~/Library/Cookies`,
  and `~/Library/Safari`.
  Files that a build fails without when it can see and not read them are left out, such as `~/.yarnrc.yml`.
  Host-protected paths (the keys in `~/.ssh`, `~/.gnupg`,
  `~/Library/Keychains`, and what holds secrets or reaches a running session under
  `SERVO_HOME`) are always read-denied regardless of this list
  ([executors](executors.md#macos-containment)). An entry can also close what is readable
  there, such as the user config file or `~/.servo/sessions`. A project layer
  may only append read-deny entries to the effective base list; it cannot remove
  one or replace the list.

  `sandbox.env_allow` is an array of environment variable names that every bash
  command may inherit. Each pattern is either an exact variable name or a prefix
  ending in `*`; the bare name must be non-empty ASCII letters, digits, or `_`,
  and `*` is valid only as the trailing wildcard. Setting it replaces the
  defaults: `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`, `LC_*`, `TERM`,
  `COLORTERM`, `TZ`, `TMPDIR`, `TEMP`, `TMP`, `PWD`, `OLDPWD`, `SHLVL`, `CI`,
  `NO_COLOR`, `FORCE_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE`, `CARGO_HOME`,
  `RUSTUP_HOME`, `RUSTUP_TOOLCHAIN`, `GOPATH`, `GOROOT`, `GOMODCACHE`,
  `GOCACHE`, `GOTOOLCHAIN`, `NVM_DIR`, `NODE_PATH`, `PNPM_HOME`,
  `NPM_CONFIG_PREFIX`, `YARN_CACHE_FOLDER`, `VIRTUAL_ENV`, `PYENV_ROOT`,
  `CONDA_PREFIX`, `CONDA_DEFAULT_ENV`, `JAVA_HOME`, `GRADLE_USER_HOME`,
  `MAVEN_HOME`, `CC`, `CXX`, `AR`, `CFLAGS`, `CXXFLAGS`, `LDFLAGS`,
  `PKG_CONFIG_PATH`, `SDKROOT`, `MACOSX_DEPLOYMENT_TARGET`, `XDG_CACHE_HOME`,
  `XDG_CONFIG_HOME`, and `XDG_DATA_HOME`. Credentials and provider keys are not
  inherited unless the person adds them. A project layer may list only patterns
  covered by the effective user allowlist; a project list replaces with a subset
  and cannot add a variable. Variables Servo sets itself, including the
  session-private `TMPDIR`, `SESSION`, `SERVO_*`, and the pager/terminal values,
  are added after this filter.

  Plugin and built-in blocks are narrowed by rules each manifest declares (see
  **Manifest-declared narrowing** below and
  [plugin system](plugin-system.md#what-the-host-enforces-at-startup)).
  The executor contract and denial audit are in
  [executors](executors.md#macos-containment). An absent `telemetry.otlp`
  disables tracing and exports nothing.
- **Permissions.** `permissions.approval.headless` is `never` (default) or
  `always`: how a request to rerun a command the sandbox refused is answered when
  there is nobody to ask, child sessions included. A narrow grant under `always`
  is answered only when every write it offers is inside one of
  `permissions.approval.roots` (absolute folder paths without `..`) and every
  host it offers is covered by `permissions.approval.hosts` (host rules in the
  same form as `sandbox.network`); an empty list covers nothing, and an open
  network grant is never auto-allowed. `servo run --approve` overrides the
  policy for one run and still uses the configured roots and hosts. Both lists
  default to empty. `permissions.approval` is user-only. See
  [executors](executors.md#escalation-on-denial).

  `permissions.mode` (`auto` by default, `manual`, or `all`), `permissions.commands` (a map from a
  command glob to `allow`, `ask`, or `deny`), `permissions.files` (a map from a path glob to one of
  those, which covers writing, or to `{read, write}`), and `permissions.read_only_commands`
  (default `true`) decide whether a command may run ([permissions](permissions.md)). The user file
  and `-c` merge as every other key does. A project's entries are kept beside them with their own
  source instead of replacing them, so a project's `"rm": "ask"` never replaces the owner's
  `"rm": "deny"`: the strictest match wins. A project may add `ask` and `deny` entries, choose the
  mode `manual`, add `permissions.auto.flag` entries, and turn `read_only_commands` off. Anything looser is a
  config error naming the file and key, trusted or not, as `sandbox` narrowing is, and the
  restrictions of an untrusted project apply because they can only tighten. An invalid glob or value
  is a config error naming the full key. `permissions.rules` is refused with a hint to use
  `permissions.commands`. The rest of `permissions.auto`, `model.permissions`, and a model's `flag_above`
  are user-only ([auto permissions](auto-permissions.md#configuration)).
- **OTLP tracing.** `telemetry.otlp` holds:
  - `endpoint` (required, absolute `http://` or `https://` URL): the collector.
    URL userinfo is rejected. For gRPC, the endpoint is an authority or a root path
    only, with no query or fragment. For HTTP, the endpoint is the full traces URL
    and is requested verbatim; Servo never appends `/v1/traces` or any other path.
    Redirects are not followed, so a redirect response is an export failure rather
    than a second destination for span content.
  - `protocol` (optional, `grpc` or `http`): explicit transport choice. When omitted,
    a path ending in `/v1/traces` selects `http`; every other endpoint defaults to
    `grpc` (so `http://localhost:4317` is gRPC).
  - `include_content` (boolean, default `false`): when true, interaction content is
    exported; credentials are never exported, even then. What has several parts, such
    as the arguments of a command, is redacted part by part before it is encoded, and
    arguments that do not parse are left out. Config is reloaded for each
    session create or resume, so opt-in and `include_content` follow that session's
    config while the process's one exporter, queue, and retry pause stay shared.
- **Local diagnostic log.** `logging` holds:
  - `level` (`error`, `warn`, `info`, `debug`, `trace`, or `off`; default `info`):
    the minimum level written to `<servo_home>/logs/servo.log`. An invalid value is
    a config error naming the allowed set.
  - `include_content` (boolean, default `false`): when true, interaction content is
    written locally; credentials are never written, even then. It is independent of
    `telemetry.otlp.include_content`.
  - `SERVO_LOG_LEVEL` overrides `logging.level` for the local log only (after the
    file merge, before validation; an empty value counts as unset). An invalid value
    is an error naming `$SERVO_LOG_LEVEL` and the allowed set. It never affects OTLP
    or `include_content`.
  - Config is reloaded for each session create or resume, so level, content
    permission, and redaction values follow that session's config while the file
    writer and failure latch stay shared by the process.
- **Required, no defaults:** `model.default` (after `SERVO_MODEL`/`-m` precedence), plus the resolved provider's `base_url` and a credential source for every explicitly configured role. With `api_key_env`, the named variable is read and must be set and non-empty the first time the provider is used. Without `api_key_env`, the provider reads `api_key_secret` when set or the default logical secret `provider/<name>` from the `secrets` plugin on first use; a missing secret, missing variable, or disabled/missing plugin fails that use with an error that names what is missing. Startup validates provider entries, role/provider names, endpoint structure, and the exclusivity of the key sources without reading keychain entries or requiring a configured environment variable to be set, so it never opens or unlocks the keychain for a key. A configured environment credential value that is present only seeds session redaction and withheld names; an unset or empty variable is not an error until first use. Logical names are 1-200 characters from letters, digits, `.`, `_`, `/`, and `-`; the keychain account adds the `servo-agent/` prefix (`servo-agent/provider/openai`), and `servo secret` hides that prefix. Keychain values are stored per user and never written to config, a session log, or diagnostics. The prompt-inspection and TUI-config loaders validate every other domain without requiring a model or API key; when they load a config, they agree with the session loader.
- **User-only keys:** a project `.servo.json` may not set, whether or not the project is trusted:
  - `providers.*.base_url`, `providers.*.api_key_env`, `providers.*.api_key_secret`, `providers.*.api`, `providers.*.headers`, `providers.*.capabilities` (including `capabilities.reasoning.efforts`), `providers.*.pricing`, `providers.*.caching` (the mode and the cache rates), or a provider model's `capabilities` / `default_reasoning_effort` / `context_window` / `pricing` / `caching` / `request`
  - `sandbox` keys other than the narrowing rules described under **Sandbox** (which a project may only tighten)
  - `bash.env_strip`
  - anything under `telemetry`
  - anything under `logging`
  - `experimental`
  - anything under `trust`
  - anything under `permissions.approval`, and anything under `permissions` that loosens it
  - host-owned plugin controls: `disabled` and `hook_timeout_s` in any plugin/built-in block, including `tui.disabled`, `tui.hook_timeout_s`, `sandbox.disabled`, and `sandbox.hook_timeout_s`
  - `tui.submit_while_running` (a session-behavior setting, not rendering)
  - `tui.editing_mode`: how a person types is theirs alone
  - `tui.diff_tint`: how a person reads changes is theirs alone
  - `tui.start`: where a person starts is theirs alone
  - `tui.notifications`: what appears on a person's screen is theirs alone
  - `tui.logo`: what moves on a person's screen is theirs to say
  - `session.output_instructions`: how the model writes to a person is theirs to say, and a project has its `AGENTS.md`
  - `session.on_disconnect` and `session.on_ask_detached`: what becomes of a session and of its questions is the person's to say, not the project's
  - `theme`: the surface draws once per process, so one theme holds for every workspace it opens

  A cloned repository could otherwise send the API key or transcripts elsewhere, register code, or weaken sandboxing; setting one is an error naming the file and key, and these keys come only from user config, environment, or flags. `sandbox` is shape-checked in project files and then narrowed against the effective user settings as described under **Sandbox**; a project may tighten it but never widen it. A project may set `model` (all roles), `budgets`, and TUI rendering keys (`tui.bash_verbosity`, `tui.transcript_verbosity`, and, once `F155` ships, the lists of built-in names in `tui.components`, but never an entry that names a program), because those only choose among user-defined endpoints, size warnings, or how much is drawn. A project may set the `bash` limit keys `bash.default_timeout_s`, `bash.max_timeout_s`, `bash.inline_output_bytes`, `bash.inline_output_lines`, and `bash.max_output_bytes` only to keep or lower the effective value: it may not raise what user config, defaults, or an earlier project layer set, and a raised limit is a config error naming the file and key. A non-numeric project value still fails shape validation, `bash.max_output_bytes` must be positive, and `-c` is exempt as the person's own command line.
- **Collecting diagnosis.** The runtime loaders remain fail-fast, stopping at the first invalid layer or setting. `config::diagnose(&mut Sources)` (re-exported as `diagnose_config`) is the read-only collecting read for `servo doctor`, and leaves its trust decision in the sources for what doctor reports beside it: it reads each candidate source on its own without resolving any credential, records every layer as `missing`, `loaded`, `skipped_untrusted`, or `invalid` with any trust-skipped keys, collects every read, schema, trust, structural, and model error, including a `request` knob the cached models.dev catalog refuses (`F112`), and reports non-secret provider and role key-source descriptors plus effective non-secret settings when extraction succeeds. Untrusted project config is skipped and recorded rather than refused, so doctor reports trust separately and still validates the rest of the configuration.
- **Project trust gates plugin entries.** Any non-core top-level plugin/built-in entry in a project layer is trust-gated. Trust is user state, not a config boolean. A trust identity is the canonical local project root (symlinks resolved, nearest ancestor with `.git`, else the canonical cwd) plus a SHA-256 digest of the project's trust-relevant content: every `.servo.json`, every `SKILL.md` with the files of its skill (the next point), and every agent definition (a Markdown file directly in `agents/` under `.servo`, `.agents`, `.claude`, `.gemini`, `.opencode`, `.github`, `.copilot`, or `.cursor`) below the root, excluding `.git` directories and the repository's own linked worktrees kept under a `worktrees` or `.worktrees` directory there ([ADR-0065](../adr/0065-trust-walk-skips-linked-worktrees.md): registered, still holding a `.git` file, and not reached through a symlink), each found by the name its loader opens, so a spelling a case-insensitive filesystem folds to one of these counts, hashed in sorted order with each relative path and its exact bytes length-prefixed under the domain tag `servo-project-content-v1\0`. Symlinks are followed with cycle detection, and more than 100,000 directories or any unreadable entry fails closed. A directory that is gone when the walk reaches it, as during a build, is left out. The root path itself is not hashed. The grant is stored in `$SERVO_HOME/trust.json` (falling back to `~/.servo/trust.json`), never in config, as `{"version": 2, "trusted": [{"root": "<absolute root>", "content_sha256": "<64 lowercase hex>"}], "approvals": [{"root": "<absolute root>", "plugin": "<plugin id>", "entry": "<entry name>", "definition_sha256": "<64 lowercase hex>"}]}` with one trusted entry per root, sorted by root; `approvals` is optional and omitted when empty, its entries are unique by `(root, plugin, entry)` and sorted, and an approval is valid only when its root is trusted for its current content. An approval's digest covers an exact plugin entry's effective definition (for the MCP plugin, `servo-mcp-server-definition-v1\0` followed by the compact JSON of the anchored definition, so any effective change invalidates it). Granting trust retains existing approvals for the root; revoking trust removes them. Unknown approval fields, relative roots, unknown plugin/entry names, roots without a grant, and malformed digests fail closed. A missing store trusts nothing; a corrupt store, unknown version, malformed digest, relative root, or unknown field fails closed only when trust is consulted, for a headless project that sets a gated key or when the TUI asks its startup trust question. A version 1 store is read without error but grants nothing until each project is granted again. Writes are atomic (`0600` on Unix, parent directory synced) under an exclusive lock. Without trust, headless surfaces refuse with an error naming the root and keys and a hint to run `servo trust grant`. Bare `servo` asks once inside the TUI before opening a session, in the [trust question](surfaces.md#trust-question), for any untrusted project workspace (a repository or a directory with project config, which a root `.mcp.json`, `.cursor/mcp.json`, or `.claude/commands` counts as), even without gated keys. The project's config files are read to know what to ask, and nothing in them is applied before the answer. The question re-resolves the content when answered and refuses a grant if it changed while open. Accepting reloads the project's plugins and model catalogue under trust; declining follows the user-only `trust.deny_behavior` (`quit` default, or `no_config` to start with every layer of the untrusted project's config skipped and a warning that [names its keys](#trust-messages); a child session inherits the parent surface's policy). Every trust decision re-resolves the current digest, so editing, pulling, checking out, or letting git plumbing write a `.servo.json`, an agent definition, or a skill with a new name makes the project untrusted again. `servo trust grant` records the current digest and names and `servo trust revoke` removes the root; `servo trust status --json` keeps `{"root", "trusted"}`, `trusted` counting inherited trust, while the text form adds `inherited from <checkout>` or the reason. A root with no matching grant of its own is still trusted when it is a linked worktree that its repository lists, the repository's main checkout is trusted for its current content, every skill the worktree has is one that the checkout has or was trusted with, and every `.servo.json` and agent definition the worktree has is, at the same path, a file of that checkout's digest with the same bytes ([ADR-0072](../adr/0072-linked-worktrees-inherit-trust.md)). A worktree that qualifies, granted or not, also has the checkout's approvals, matched as the MCP plugin describes ([MCP client](mcp.md)). The bytes compared are the ones each digest was made of, a checkout that cannot be read lends nothing, and a repository with a separate git directory records no main checkout, so nothing is inherited there. That is worked out at every trust decision and never stored, so revoking or changing the checkout ends it at once, and `servo trust revoke` in such a worktree says where the trust comes from. When a worktree of a granted checkout does not qualify, the startup question, the headless refusal, `servo trust status`, and a warning on a session in a worktree Servo just made say why, [naming the file](#trust-messages). Creating a worktree drops whatever an earlier one at that path left in the store, and grants it the source's trust only when what the source was trusted for covers it and inheritance does not reach it (a source that is itself a granted worktree); removing a worktree revokes its root. Once trusted, the project's plugin blocks are shape-validated and loaded, subject to the manifest-declared narrowing below, and `providers.*.extra_body` may be set; an untrusted project's `extra_body` is refused when trust is enforced and stripped in the `no_config` fallback, while every user-only key above stays a hard error regardless of trust. Security-owned keys remain hard errors, and external subprocess `command`/`args` remain rejected until `F53`/`S142`. A trusted project's `mcp` entries start programs, in the sandbox where there is one ([MCP client](mcp.md#containment)), and a trust grant alone does not cover them: each server must also have an approval (`servo mcp approve <name>`) for its exact effective definition, and any definition change invalidates that approval. Trusting the project makes its definitions loadable; unapproved ones are not loaded or started. `.claude/commands` and `.worktreeinclude` also wait for trust, and are not part of the digest ([ADR-0171](../adr/0171-trust-opens-files-it-does-not-cover.md)). See [ADR-0017](../adr/0017-project-trust-store.md) and [ADR-0043](../adr/0043-content-bound-trust-and-host-enforced-narrowing.md).
- **Trust covers whole skills, by name** ([ADR-0105](../adr/0105-trust-covers-whole-skills.md), [ADR-0131](../adr/0131-skills-are-trusted-by-name.md)). A grant trusts each skill by the name of its folder, wherever in the project that is, and changing, adding, or removing its files does not end trust. A name that was not trusted there does. The names are kept as approvals whose plugin is `skills`, with the hash of the skill's first file when it was trusted, which nothing is decided by. They add up until the project is revoked, are left out of what `servo trust ls` counts as approvals, and are never handed to a plugin. A `.servo.json` or agent definition inside a skill's folder, and the files of a `SKILL.md` in the root, count by their bytes. The rest of the project is hashed as above under the tag `servo-project-content-beside-names-v1\0`, and a grant that has the digest of all files, from before this, holds until one of them changes. For each `SKILL.md`, the skill is every file of its folder, at any depth and hidden ones too, when that folder is directly in one named `skills` in any case, and otherwise the files in `scripts/`, `references/`, and `assets/` beside it. `.DS_Store` files and folders named `__pycache__` or `node_modules` are left out, though a skill inside one is covered as any other. Links are followed, except one that leads back to a folder on the way to it, so what a skill reaches through a link to the project's root is not covered. Files are hashed as they are read and never held in memory.
- **One trust decision serves one start** of the terminal surface, its first session included, one reload, or one command that reads the config once ([ADR-0097](../adr/0097-draw-before-trust.md)). It reads the trust store once and walks the project once. A linked worktree that may inherit its trust has its main checkout walked once as well. The config files are read before the walk, so one written in between is not taken for what was trusted, and nothing of a decision is kept for the next, only where the files were (the next point). When the first session of a terminal, or any that an app opens, runs in [a process of its own](detached-sessions.md#finding-and-starting-a-host), that process is told where the walk found the files, reads them and the store itself, and walks again only when one of them is gone or a new one is in a directory where a start opens files. A walk that failed is told as failed and not made again, which trusts nothing: a project too large to walk would otherwise be walked twice over. When config names such directories itself (`project_dirs`) and one is not a folder that the plugin looks in by default, spelled as the default is, it is told nothing and makes the walk. Each of these is a decision of its own: the answer to the trust question, which walks twice to accept, first to see that the content is what was asked about and then to load it, once to go on without the project's config under `no_config`, and not at all to quit; and the definition and the session of a `servo run` that follows one. The walk takes an entry's type from the directory listing and looks up only symlinks, and up to four threads share it once 64 directories wait. Build output and files git ignores are walked too, because a `SKILL.md` among them still loads.
- **What is shown or changed beside a session looks where the last search found the files** ([ADR-0139](../adr/0139-menus-look-where-the-last-search-found-the-files.md)): the plugins, the names of models, whether a provider is set up, the check of an edited setting, and turning a plugin on or off. A process keeps that in memory. Each use reads the files and asks the store again, and walks the project only when one is gone or a new one is where a start opens files. The three reads of a plugin toggle are a decision each and share one walk, on the command line too. A reload, a later session, and an agent walk the project themselves.
- **A start of the terminal checks the files it knows first** ([ADR-0134](../adr/0134-a-start-checks-the-files-it-knows-first.md)). `$SERVO_HOME/trust-files.json` keeps where the files of a trusted project were found. The first session of a terminal reads those as they are, looks for new ones only where a start opens files, and asks the store. Only a yes counts, by the project's own grant or through its main checkout; with anything else the whole project is walked before any of it loads. The start marks the list as in use before it relies on it, under a lock, and a marked list is used by nobody else. Once the session is ready, the terminal walks the whole project on a thread that leaving does not wait for. That writes the list again and takes the mark off if the project is still trusted and the mark is still this start's, and otherwise deletes the list. A start that finds the project untrusted deletes it as well, whoever uses it. So a new file elsewhere in the project, which this start does not load, is asked about by the next one. After a walk in front that took 50 ms or more, a walk in the background makes the list, so a small project has none. With `project_dirs` set anywhere in config to more than default folders of that plugin, no list is used or made. Each session that an app opens through `servo rpc` is such a start too, not only the first, and `servo rpc` makes the search once the session is open ([ADR-0151](../adr/0151-sessions-of-apps-check-the-files-they-know-first.md)). Everything else, such as `servo run`, a reload, an answer to the trust question, or a later session of a terminal, walks the project itself.
- **The person's own config is read alone** for what has to be ready before trust is known, such as the first frame of the [terminal](surfaces.md#terminal-opening). `ProjectConfigPolicy::UserOnly` reads the user's file, the environment, and `-c`. It opens no file of the project, decides no trust, and does not say what it left out.
- **Manifest-declared narrowing.** Core enforces the narrow rules each installed plugin manifest declares (`Manifest::narrow`, in the SDK) over every parsed layer, including for a disabled plugin, before registration. `Limit` lets a project layer add a numeric cap where the effective value is unset or non-numeric, or set one no greater than the effective number; it refuses raising a numeric cap, replacing a non-empty parent object with a non-object, or erasing a numeric cap with `null` or another non-number. A rule that names the plugin's default counts that as the effective value when no layer sets one, so a project cannot raise a cap the owner never touched. `UserOnly` refuses a project layer that sets the key at all. `ProjectOnly` is its mirror, for a setting only a project's file can make such as `github.repo`: it refuses a user layer that sets the key, in the pre-trust reads of the user file as well as a loaded session. `DefaultOn` treats an unset, `null`, or non-boolean value as on and refuses a project layer setting it to `false` while it is on. Apart from a `ProjectOnly` key, user layers establish the effective base; each project layer is then compared against the effective result so far, so a nearer project file can only tighten what a farther one left, and `-c` is the person's own command line and is exempt from every check. An error names the file and key: one about a project layer hints to remove it from the project file or set it in `~/.servo/config.json`, and one about a `ProjectOnly` user layer hints to remove it from `~/.servo/config.json` and set it in the project's `.servo.json`. The `budgeting` manifest declares `Limit` rules for `limits.turns`, `limits.requests`, `limits.tokens`, and `limits.cost`, and a `DefaultOn` rule for `predictive_stopping`; core no longer hard-codes that plugin's id or keys. A plugin block that is not an object is refused by the shape check every trusted project block gets.
- **`tui` and `sandbox` are shared blocks.** `tui.bash_verbosity` is
  `description`, `command` (the default) or `output`, and says how much of a tool
  block the surface draws: what the agent said it was doing, the command it ran, or
  the output too. A failure shows its output at every level. The level is read by
  the `servo run` stream and the `tui` plugin alike, so one setting keeps the two
  surfaces in agreement, and `servo run --bash-verbosity LEVEL` overrides it for one
  run without touching the setting; an unreadable value is an error naming the
  three levels rather than quietly falling back. `tui.transcript_verbosity` is
  `full` or `condensed` (the default), read from the workspace config by the TUI;
  an unreadable value is an error naming the two modes rather than quietly
  falling back. `tui.submit_while_running` is `steer` (the default) or `queue`, and
  says what `Enter` does with a line typed while a turn runs: join that turn
  (`SessionHandle::steer`) or wait for the next one. It is a session behavior
  rather than a rendering key, so only the user's config may set it, and the
  surface reads it when a session opens; an unreadable value is an error naming the
  two modes. `tui.editing_mode` is `default` or `vim`
  ([vim editing](vim-editing.md#turning-it-on)), user-only and read at the same time. `tui.diff_tint` is `true` (the default) or `false`, and says whether
  [`/diff`](visibility.md#the-screen) fills changed lines, user-only and read at the same time. `tui.start` is `new` (the default) or `sessions`, user-only, and says
  what plain `servo` [opens](sessions-screen.md#getting-there). Seven more say how the main view looks, and `/reload` applies them:

  | Key | Default | Values |
  |---|---|---|
  | `tui.max_width` | `120` | The most columns of the conversation and what is around it, 60 or more, or `"full"`. User-only |
  | `tui.thinking_verbosity` | `line` | `line` shows a running thought on one row, `block` shows its newest rows |
  | `tui.tips` | `true` | Whether an empty conversation shows a tip. User-only |
  | `tui.motion` | `true` | Whether [text fades](../DESIGN.md#motion) in and out, and a quick step stays long enough to be read. User-only |
  | `tui.spelling` | `true` | Whether [misspelled words](surfaces.md#doubtful-words) of a message are marked. User-only |
  | `tui.tab_status` | `true` | Whether the [terminal's tab](../DESIGN.md#the-tab) says how the session stands. User-only |
  | `tui.prompt_lights` | `monotone` | The [lights around the prompt](../DESIGN.md#prompt-lights): `none`, `monotone` or `rainbow`. User-only |
  | `tui.logo` | `moving` | What an empty conversation has behind it: `moving`, `still`, or `off` ([the mark](../DESIGN.md#the-mark)). User-only |
  | `tui.key_names` | `auto` | How the terminal names keys: `auto` is `symbols` on macOS and `words` elsewhere. User-only |
  | `tui.max_completions` | `8` | The most rows of the completion list, 1 to 32, or 0 for no list. User-only |
  | `tui.components` | | The [title line and the status line](title-and-status-rows.md) |

  Host-owned keys in the same block (`disabled`, `hook_timeout_s`) are
  stripped before the TUI plugin reads its settings; presentation-only `tui` config
  is not passed to plugin settings, so a build without the TUI plugin linked still
  accepts `tui.bash_verbosity`, `tui.transcript_verbosity`, and
  `tui.submit_while_running`, while those host-owned keys require the TUI plugin. Likewise, the `sandbox` block is shared: the host owns `mode`, `network`, `read_deny`, and `env_allow` (each narrowable by a project as described under **Sandbox**), while the `sandbox` plugin reads only `disabled` and `hook_timeout_s`, and unknown keys are shape errors.
- **`app` says what the Mac app shows**, and only the user's config may set it. `app.bash_verbosity` and `app.transcript_verbosity` have the values and
  the defaults of the two in `tui`, and neither surface reads the other's. An app reads them with `config.app` and again when its window
  comes to the front ([Mac app](mac-app.md#the-conversation)). They work under `experimental` until the app is released.
- **Dedicated user files.** Two surfaces do not live in `config.json`:
  - Keybinds live in `~/.servo/keybinds.json` (`$SERVO_HOME/keybinds.json` when
    `SERVO_HOME` is set), delivered under `F93`/`S299` and `S412`. There is no
    `keybinds` config key and no project-level keybind file. The terminal surface
    reads the file at startup, before its first frame, and does not watch it,
    so a hand edit applies at the next start; a missing file, or no home directory,
    is the defaults and says nothing. The `/keybinds` screen is the in-surface
    editor: it writes the file with a jsonc-parser CST edit, so comments, other
    entries, their order, a byte-order mark, and the file's permissions survive,
    an action put back on its defaults loses its entry, a heading left empty is
    removed, and the file and its directory are created when missing. It refuses a
    file that is not valid JSONC without touching it, and what it writes applies
    to the running surface at once. The
    shape is context (`prompt`, `transcript`, `completion`, `picker`, `approval`, `aside`,
    `question`, `force_stop`),
    then action id, then a key string or an array of them:
    `{ "prompt": { "newline": ["shift+enter", "alt+j"] } }`. An entry replaces that
    action's default keys, `[]` leaves it with none, and an action the file does
    not name keeps its defaults. `Esc` and `Ctrl+C` belong to no other action, the
    actions that interrupt, cancel, close, choose, and deny are fixed, and a plain
    character cannot be bound where a line is typed (a `picker` can). A syntax
    error, an unknown name, an unusable key, or a conflict is a startup warning and
    never stops the surface; an override on a key a default holds wins, and two
    overrides on one key leave it with neither. The key grammar, the context sets,
    resolution, and every warning are in [surfaces](surfaces.md#tui-keymap).
  - Themes live in `~/.servo/themes/<name>.json` (`$SERVO_HOME/themes/` when set)
    and ship (`F27`, [ADR-0033](../adr/0033-themes.md)). The top-level `theme` key
    names a built-in or the file stem (without `.json`), never a path, and there is
    no project-level theme file. The key, the file, and the errors are under
    [Themes](#themes).

  Both files use the same strict JSONC dialect as config. Config never points
  outside these fixed user locations.
- **Config keys and plugin ids use underscores.** Every config key is lower-case
  words joined by underscores (`api_key_env`, `hook_timeout_s`, `read_nested`), and a
  plugin id is a top-level config key, so it follows the same rule
  (`^[a-z][a-z0-9]*(_[a-z0-9]+)*$`, 2-32 characters; `context_files`, never
  `context-files`). Command names, slash names, and frontend ids stay hyphenated
  (`mcp-<server>`, `/quit`) because a person types them on a command line rather
  than configuring them. Crate and directory names stay kebab-case as Cargo
  requires (`servo-agent-plugin-context-files`). See
  [ADR-0021](../adr/0021-underscore-config-keys-and-plugin-ids.md).
- **Plugins and built-ins are top-level entries.** Each entry is keyed by plugin id
  directly at the root: `jobs`, `secrets`, `mcp`, `budgeting`, `context`, `compaction`, `worktree`, `checkpoints`, `hooks`,
  or `context_files`. There is no `plugin`/`plugins` wrapper and
  no `external` marker. An entry with `command` or `args` is rejected with a hint
  to remove it, since a
  [plugin that is a program](plugin-system.md#plugins-that-are-programs) is installed and not written here. Core
  validates and strips `disabled` and `hook_timeout_s` before the plugin reads its
  settings; the plugin validates the rest. A plugin id that collides with a current,
  planned, or legacy core root is rejected (the documented `tui` and `sandbox`
  shared roots are the exceptions). `mcp` ships: its `servers` entry is a map keyed
  by server name, with the entry keys, scopes, and precedence defined in the
  [MCP client](mcp.md) spec. An id that is not compiled into the build is an error listing the
  installed plugins and the core keys, so a typo cannot silently leave a plugin
  enabled.
- **Skills** (`F49`, [ADR-0024](../adr/0024-publish-the-skills-plugin.md)): the `skills` entry takes two optional lists, and an unknown key or a bad entry is a startup error naming it. A list that is present replaces its default, and `[]` turns that scope off.
  - `global_dirs`: user-only, absolute paths or `~/`-prefixed ones, searched in order. The default is `skills/` under Servo's home (`SERVO_HOME`, else `~/.servo`), then under `~/.agents`, `~/.claude`, `~/.pi`, `~/.codex`, `~/.gemini`, `~/.github`, `~/.copilot`, and `~/.cursor`. A `~/` entry on a session with no `HOME` is skipped with a warning.
  - `project_dirs`: paths relative to the project root (the trust identity: the nearest ancestor holding `.git`, else the working directory), which may not be absolute or use `..`. The default is `skills/` under `.servo`, `.agents`, `.claude`, `.pi`, `.codex`, `.gemini`, `.github`, `.copilot`, and `.cursor`.
  - A skill's name belongs to the first directory that has it: project directories before global ones, then list order. Project directories are read only when the project is trusted, and the `skills` block is a plugin entry, so a project layer may set it only for a trusted project like any other.
- **Worktree settings** (`F101`, [ADR-0028](../adr/0028-worktree-plugin.md)) are the
  `worktree` plugin's entry. `worktree.root` is where Servo creates worktrees, as
  `<root>/<repo>/<branch>`: an absolute path or one starting with `~/`, defaulting to
  `<SERVO_HOME>/worktrees`; a relative path is an error naming the key. Under the
  `macos` executor a session writes in its own worktree below that default and,
  apart from its `tmp/`, nowhere else in the Servo home, so a `root` set elsewhere
  inside it stays read-only to commands
  ([ADR-0079](../adr/0079-a-session-writes-in-its-own-worktree.md)).
  `worktree.auto` (default `false`) gives every new top-level session its own
  worktree on its first prompt. `worktree.default_prefix` (default `"agents"`) is
  the leading path segment of every worktree Servo names a branch for, typed or
  drawn: the branch is `<prefix>/<name>`, and the worktree nests one directory
  deeper to match. A drawn name is `<adjective>-<noun>-<3 lowercase hex characters>`
  from a fixed word list. An empty `default_prefix` turns the leading segment off;
  any value set is validated by the same character and branch-segment rules as an
  explicit name. Any other key
  is an error. With `worktree.disabled: true`, `servo run --worktree` is refused
  naming the plugin and `worktree.auto` has no effect. A project layer sets the
  entry only with a trust grant, like any plugin entry, and `root` and `snapshots`
  are user-only.
- **Checkpoint settings** (`F52`, [ADR-0034](../adr/0034-checkpoints-plugin.md)) are
  the `checkpoints` plugin's entry, with three keys. `checkpoints.max_file_size` (`F135`), default `"50MiB"`, is
  the largest file a checkpoint captures. `checkpoints.max_history`, the
  number of restore points `/undo` keeps, is an integer from 1 to 1000 and defaults
  to `50`. Both are user-only. `checkpoints.exclude`, default `[]`, is a list of gitignore-style patterns
  a checkpoint skips on top of what the checkout ignores, neither capturing nor
  restoring what they match (tracked files included). Each entry is a non-empty
  string on one line that does not start with `!` or `#`, and a `!` rule in one of
  the checkout's `.gitignore` files still wins. A value out of range or of the wrong
  type, or any other key, stops the build naming the key, as
  `compaction.auto_threshold_percent` does. A change applies from the first tool call
  of a session started or resumed after it. Restore points past the cap are dropped oldest first, and their content is
  reclaimed when the session ends. The host-owned `checkpoints.hook_timeout_s`
  applies (the plugin declares 30 seconds, and the key overrides it), and
  `checkpoints.disabled: true` removes the hooks and `/undo`. A project layer sets
  the entry only with a trust grant, like any plugin entry.
- **Hook settings** (`F51`, [ADR-0040](../adr/0040-user-hooks-and-mcp-elicitation.md)) are
  the `hooks` plugin's entry: `hooks.handlers`, default `[]`, is a list of command or
  HTTP handlers. Each entry names an `event` (one of the 18 configurable lifecycle
  events), `type` (`command` or `http`), and its transport fields: `command` (an
  absolute path run directly with no shell) plus `args`; or `url` (`https`, or
  loopback `http`) plus optional `headers` values that are literal strings or
  `{"secret": "<name>"}` resolved through the secret store. An optional `matcher`
  is a regular expression over the event subject, and `timeout_s` is 1–600 seconds
  (default 30). Unknown keys and invalid entries are errors naming the file and
  key for active layers; the host-owned `hooks.hook_timeout_s` caps every handler
  and is refused in project config. An untrusted project's `hooks` block is skipped
  whole; active layers append user handlers then project handlers, read from
  the per-file `SettingsLayer`s. Handler ids are `command#<index>` and `http#<index>`.
- **Disabled secrets plugin:** with `secrets.disabled: true`, or a build without the `secrets` plugin, there is no keychain storage or retrieval, no default or `api_key_secret` provider key resolution (first use of a provider that needs one fails with an error naming the plugin), no `servo secret` operations (the command reports the disabled plugin), no redaction hooks, and no redactor contribution for the host boundary to apply. The local diagnostic log, telemetry, and provider error scrubbing continue through the same SDK pattern engine seeded with configured endpoint and environment credentials; the host boundary itself remains inert without a contributed redactor.
- **Planned keys.** Every planned core root is reserved now so a plugin cannot claim
  it. Unknown `session` keys get a hint with the ones that are read,
  and capabilities beyond the ones above, and planned plugin blocks are rejected with
  hints until the code that reads them ships. `sandbox`, `sandbox.network`,
  provider/model `capabilities`, provider/model `pricing`, provider/model
  `caching` (`mode`, `read_per_mtok`, and `write_per_mtok`), and per-model
  `default_reasoning_effort`, `context_window`, and `request` are read by this
  build. A `pricing` block takes only `input_per_mtok` and `output_per_mtok`:
  cache rates belong under `caching` and tiers cannot be configured. A `pricing` key anywhere but under a
  provider or a model is refused with a hint naming `providers.<name>.pricing` and
  `providers.<name>.models.<id>.pricing`. Unknown keys elsewhere
  are errors naming the accepted keys. JSONC syntax errors name the file and
  line/column.
- **Errors are actionable:** every config error uses the two-line standard shape
  naming the source (file path, environment variable, or flag), the key path, and
  the fix:

```text
Error: /repo/.servo.json sets providers.openai.base_url, which only user config may set
Hint: move it to ~/.servo/config.json or set SERVO_BASE_URL
```

### Trust messages

The terminal's [trust question](surfaces.md#trust-question) offers `Trust` and `Decline and quit`, or `Decline and
open without its config` when `trust.deny_behavior` is `no_config`:

| The project's config | Detail | Question |
|---|---|---|
| Sets keys that need trust | `This config sets <keys>. Project <root> is not trusted.` | `Trust this project and load its config?` |
| Sets none, or is missing | `Project <root> is not trusted.` | `Trust this project?` |

A project with a `.worktreeinclude` adds ` Its .worktreeinclude copies files that git ignores to new worktrees.` to the detail.
For a worktree of a trusted checkout that does not qualify, the reason follows `not trusted` in
parentheses. The keys come first because the box cuts the detail from its end.

The names of keys and files are the repository's own words, so they are shown as names and never as
a sentence:

- **A key** is shown part by part between its dots, each cut at the first character that is no ASCII
  letter, digit, or one of `_-/:@$`, and 64 characters at most in all.
- **A list of keys** is whole when it has no more than eight keys and 80 bytes. A longer one
  starts with `hooks.handlers` and `mcp.servers` when the config sets anything under them, because
  those start programs. Other keys follow, up to eight names, and then `and N more`.
- **A file in the reason** is shown part by part between its slashes, each cut at the first character
  that is no ASCII letter, digit, or one of `._-:@$`, and 64 characters at most.
- **The reason in the question** is one line, cut in the middle past 200 characters.

A cut is marked with `…`. The refusal of a headless run and the text of `servo doctor` name keys the
same way. So does the warning after a decline that goes on,
`project <root> is not trusted: skipped config keys <keys>`, which ends at `not trusted` when there
are none. Every message with the reason names its file this way.

## Display names

A person reads a model's name, such as `Opus 5.6`, and config, flags, commands, and logs keep its ID.
`Config::display_names` works the names out, and a surface asks for them with `SessionSurfaces::model_names`.
The first of these that there is wins:

1. `display_name` in the user's config, at most 60 characters.
2. For a model the name its preset has for it, as for Copilot's `fusion` and `auto`, then the one in the public
   catalog, without `Claude ` before it and ` (latest)` after it. For a provider the title of its preset, then the catalog's.
3. For a model, the name in the provider's own list, shortened the same way, where the list has one: Copilot's does.
4. For a model, what its ID says, when it is a Claude or a GPT one: `claude-opus-5-6` is `Opus 5.6`.
5. The ID.

The provider's name goes before the model's, as `Anthropic / Opus 5.6`, only when two models that the
person can use read the same. One whose provider has no key is not counted.

## JSON Schema

`https://getservo.dev/config.json` is the JSON Schema of `config.json` and
`.servo.json` (`F152`, [ADR-0077](../adr/0077-generated-config-schema.md)). It is
committed as `docs/public/config.json` and deploys with the docs site at a release.

- **Generated.** `config_json_schema` in core writes core's keys from the key tree
  and each plugin's block from [`Plugin::config_schema`](plugin-system.md#core-traits).
  `task docs:config` rewrites the file, and a CLI test fails while it is stale or a
  built-in plugin states no schema.
- **Not generated by the binary.** A built-in derives its schema behind a `schema`
  cargo feature that only the CLI's tests turn on, so a release build carries no
  `schemars`. It holds the generated file instead, as `cli/src/config/schema.json`,
  which the same task writes and the same test checks. `config_settings` in core
  lists the settings from it for [`/config`](#editing-from-a-session).
- **Dialect.** Draft-07, with VS Code's `allowComments` and `allowTrailingCommas`,
  so JSONC is not reported.
- **Looser than the loader.** A file is one layer, so the schema flags a misspelled
  key inside a known block, a wrong type, and a value that is not one of a key's
  tokens. An unknown top-level key is a plugin's block. `required` is stated only
  where no other layer can give the key. Ranges that core's tree does not hold,
  the narrow-only and user-only rules, and every rule between two keys stay with
  Servo's own checks. `logging.level` is listed in lower case, though any case loads.
- **`$schema`.** A file Servo creates names the schema first. Servo adds it to no
  file that exists.

## Experimental settings

`experimental` holds the same settings as the root of the file, for a config that several builds share (`F190`,
[ADR-0117](../adr/0117-experimental-mirrors-the-config.md)). It is user-only.

- **What applies.** Each setting in it applies as if it were at the root of its layer, which is the user config or `-c`. The root
  wins, key by key. A source names it as `<file> (experimental)`, in `servo config ls --resolved`, `/config`, and errors.
- **What is ignored.** A key this build does not know, a value it refuses, and another `experimental`. The block is checked as a
  config write is, core's settings and every plugin's, over the layers and the environment that the read is for,
  first whole and then key by key. What is read ahead of the config, as `packages` is, leaves out the same. A provider whose `api` or `preset` is
  refused is ignored whole. A block that is not an object is an error.
- **Where it shows.** `servo doctor` lists the ignored keys, and its JSON has them as `ignored_keys` of the layer. The check still passes.
- **Unreleased settings.** `UNRELEASED` in `core/src/config/experimental.rs` names the settings of features that are not
  released. Each is refused at the root, with a hint that names its place under `experimental`, and is left out of the
  published schema.
- **Turning a plugin on.** `servo plugin enable` writes `"disabled": false` at the root when `experimental` disables the plugin.

## Editing from a session

`/config` lists every setting of the schema (`S863`), so what a setting is said to do and
what an editor says of it are one text. Its rows and wording are in
[surfaces](surfaces.md).

- **What is a setting.** Each key that holds a value. A map that the person names the
  entries of, such as `providers` or `permissions.commands`, is one setting. `$schema` and
  `experimental` are left out, and so is `<plugin>.disabled` unless the user config sets it,
  because `/plugin` has it.
- **What it takes.** A list of words is a choice, a boolean is a switch, and a number and
  text are typed. Anything else is JSON.
- **What wins over it.** The value in force and its source, when a project file, a variable,
  or `-c` sets the key for the session's folder. A project that is not trusted sets nothing.
  Project files that cannot be read are passed over, so they do not keep a person from
  their own settings.
- **Writing.** The page writes through `config_set_for_session` and
  `config_unset_for_session`, with every check they make, and never a project file.

## Themes

Delivered by `F27` (`S75`, `S353`, `S76`) and decided in
[ADR-0033](../adr/0033-themes.md). The visual side, the five built-in tables, and
the contrast each holds are in [DESIGN](../DESIGN.md#themes).

- **The key.** `theme` is a top-level string or an object of two, and user-only: a project
  `.servo.json` that sets it is the standard user-only error naming the file and
  key. Its value is a built-in name (`auto`, the default; `dark`; `light`;
  `dark-high-contrast`; `light-high-contrast`; `ansi`, the complete built-in set) or
  the stem of `<servo_home>/themes/<name>.json`, where `<servo_home>` is
  `$SERVO_HOME` when set and `~/.servo` otherwise. A name matches
  `^[a-z0-9][a-z0-9_-]{0,63}$` and is case-sensitive, so a path can never get in. It
  is a value, not a config key, so the underscore rule for keys does not apply to it.
  Built-in names are reserved: a user file named like one is ignored, and the theme
  listing shows that entry as shadowed.
- **Following the terminal.** `auto` is `dark` or `light`, and `{ "dark": <name>, "light": <name> }`
  names two others, where a side left out is the built-in of its name and none may be `auto`. Core
  hands the surface one `Theme` that holds both (`Theme::following`), and the surface asks for
  the side it needs (`Theme::on`). How it learns which is in
  [DESIGN](../DESIGN.md#themes). Without an answer, and in `servo run`, it is the dark one.
- **Resolution and precedence.** The user file, then `SERVO_THEME` (empty counts as
  unset), then `-c theme=...`. Core resolves the name (`config::load_theme(&Sources,
  name)`, with `config::list_themes(&Sources)` for the listing) and hands the
  surface a `Theme` in `FrontendStart.theme` (`TuiConfig.theme` in the TUI). The
  palette reads neither the key nor the variable. An unknown name, a name that fails
  the grammar, or a user file that does not load is a configuration error (exit 2)
  naming the source of the value, with a hint listing the available names. Nothing
  falls back to another theme.
- **Apply timing.** `restart`: the surface reads the theme once when the process
  starts, so `servo config set theme <name>` reports `Applies: restart`, and a switch
  to a session in another workspace keeps the process's theme because the key is
  user-only. The TUI's `/theme` is the live path: it redraws the running surface
  (`FrontendServices::set_theme`) and writes the same key ([surfaces](surfaces.md)).
  `servo run` colours its stream from the same theme and paints no page, because a
  stream has no cell to fill.
- **The file.** `<servo_home>/themes/<name>.json` is JSONC, read by the same parser
  as config (comments and trailing commas), and strict past that. It is not a config
  key and not part of `config.json`, and there is no project-level theme file:

  ```jsonc
  {
    // Required: a built-in other than `ansi` and `auto`. It does not chain through another user theme.
    "extends": "dark",
    // Optional, "#rrggbb". `null` paints no page; absent keeps the base's page.
    "page": "#1b1b1f",
    // Optional: any of prose dim faint accent user queued steer alert warn heading band selected.
    "roles": { "accent": "#49c0b6" },
    // Optional: any of keyword string function variable comment delimiter type constant
    // regex special preproc error title normal.
    "code": { "keyword": "#da0caa" },
    // Optional: what only the desktop app shows.
    "app": { "sidebar": "#243b5a", "panel": { "background": "#122d30", "text": "#e0f0ee" } }
  }
  ```

  A colour is exactly `#rrggbb`. An unknown key anywhere, a missing or invalid
  `extends`, and a colour in any other spelling are errors naming the file and the
  key. The page is its own field, so `page` under `roles` is an unknown key. A tone
  the file does not set is the base's, including its ink for the 16-colour fallback:
  a theme extending `light` keeps paper's black prose slot. Because a file extends a
  built-in and overrides tones, a role or code group added to the system later reaches
  every user theme through its base without the file changing.
- **The entry `app`** colours [the desktop app](mac-app.md#themes), which reads these files too
  ([ADR-0191](../adr/0191-a-theme-file-colors-the-app-too.md)). The terminal draws nothing from it, but refuses a mistake in it as it does
  everywhere else in the file. It takes:
  - colours for the whole window: `window card raised menu selected border text quiet accent link message button
    button_text selection warn good bad added removed`;
  - `sidebar` and `panel`, each one colour for its background, or an object of `background raised selected border text quiet
    accent`;
  - `field`, the message field: an object of the same, and `lights`;
  - `code`: `background text numbers`. The colours of the code itself are those of the file's `code`;
  - `terminal`: `background text cursor selection`, and the 16 colours from `black` to `bright_white`.

  What is left out follows from `page` and `roles` of the file, and a part from the window.
- **No contrast check.** Servo does not measure, warn about, or refuse a user theme.
  The built-in themes hold their floors in tests ([DESIGN](../DESIGN.md#themes)); a
  user theme holds whatever its file says.
- **Listing.** `ThemeAdmin::themes()` returns `ThemeList`: the built-ins in their
  own order, then the user files by name, each a `ThemeEntry { name, path, error }`.
  `path` is `None` for a built-in, and `error` says why choosing the entry would fail
  (a user file that does not load, or a file shadowed by a built-in's name).
  `overridden_by` names `SERVO_THEME` or `-c theme=...` when one of them, rather than
  the user file, decides the theme a new `servo` starts on, which is why writing the
  key would not change it. `ThemeAdmin::theme(name)` returns the resolved `Theme`
  or refuses.

## Config keys by roadmap feature

Named-shell limits (`F34`), provider and executor selection (`S129`),
agent-definition discovery (`S464`), and plugin registration
(`F47`) introduce no additional config keys. Skill discovery (`F49`/`S305`) adds only the
`skills` plugin entry's `global_dirs` and `project_dirs`. Model-managed context (`F10`) adds
the user-only `providers.<name>.models.<id>.context_window`; compaction (`F11`, `F140`) adds `compaction.auto`, `compaction.auto_threshold_percent`, and `compaction.strategy` and reads `SERVO_MODELS_DEV_URL` (empty turns the catalog fetch off). Budgets (`F12`) add the user-only `providers.<name>.pricing` and `providers.<name>.models.<id>.pricing`, and the `budgeting` entry's `limits` and `predictive_stopping`, which its manifest declares narrowable so a trusted project may only keep or tighten them. Automatic pricing (`F118`) adds the user-only `providers.<name>.caching.read_per_mtok` and `write_per_mtok`, on a provider and under a model, and makes `SERVO_MODELS_DEV_URL` the source of prices as well as windows. `F37` stores trust decisions bound to each project's content digest in
`$SERVO_HOME/trust.json`, not in config; config adds only the user-only
`trust.deny_behavior` (`quit` default or `no_config`) that selects what the TUI
does after the TUI's startup trust question is declined, and project layers reject it.

## Future config structure

The shapes below are the agreed target. A key under a `PLANNED` comment has not
shipped: it is rejected, and is not accepted early. A key a comment marks as
shipped is read today, and is shown here so the planned keys beside it have their
place.

```jsonc
{
  "model": {
    "default": "openai/gpt-5",
    "summarizer": "openai/gpt-5-mini",
    "decision": "openai/gpt-5-mini"
  },

  // Shipped (F27), user-only. A built-in name, or the stem of a file in
  // ~/.servo/themes/. `SERVO_THEME` and `-c theme=...` override it. Read once at start.
  "theme": "auto",

  "providers": {
    "openai": {
      "api": "chat_completions",
      "base_url": "https://api.openai.com/v1",
      "api_key_env": "OPENAI_API_KEY",
      "extra_body": {},
      "headers": {},

      // `reasoning.efforts` (F87), `parts` (F14), and the keys below (F112,
      // ADR-0041) are shipped. The precedence is a declaration, else what the
      // endpoint's saved list and the models.dev catalog cache say of the
      // model (ADR-0053), else the default; unknown means sent.
      "capabilities": {
        // Shipped (F14): the kinds of input the model takes, any of "text",
        // "image", "pdf", "audio". User-only. Undeclared means every kind is
        // sent, unless every source that lists the model's inputs leaves the
        // kind out; an empty list means text only; "text" is always accepted. A
        // model's list replaces its provider's.
        "parts": ["text", "image", "pdf"],

        // F112/S425: "system" (default) or "developer".
        "system_role": "system",

        // F112/S424: the request knobs the model accepts: any of
        // tool_choice, parallel_tool_calls, response_format, strict_tools,
        // max_completion_tokens, seed. Undeclared refuses none.
        "request_params": ["tool_choice", "seed"],

        // `efforts` is shipped (F87). F112/S421: `echo` is
        // "reasoning_content", "reasoning", "reasoning_details", or "none";
        // left out, only what arrived as reasoning_content is echoed.
        "reasoning": { "echo": "reasoning_content", "efforts": ["low", "medium", "high"] }
      },

      "models": {
        "gpt-5": {
          // Shipped F14 (parts) and F87 (reasoning efforts); the rest of a
          // model's capabilities (F112) replaces the provider's the same way.
          "capabilities": { "parts": ["text", "image"] },

          // F112/S424: typed request knobs; user-only. Absent means
          // none is sent. Refused at load when the model's capabilities or the
          // catalog say it lacks one.
          "request": {
            "tool_choice": "auto",
            "parallel_tool_calls": false,
            "response_format": { "json_schema": { "name": "answer", "schema": { "type": "object" }, "strict": true } },
            "strict_tools": true,
            "max_completion_tokens": 4096,
            "seed": 7
          },

          // Shipped F87 — default for new sessions; flags and slash commands
          // override per session. There is no top-level `reasoning` root.
          "default_reasoning_effort": "medium",

          // Shipped F10 — tokens; user-only. Unset means unknown.
          "context_window": 200000,

          // Shipped F12/S31: USD per million tokens; user-only; both rates
          // required; 0 means free. A model's block wins over its provider's,
          // and it replaces the models.dev price (F118/S447) entirely: leave it
          // out and the catalog's rates and context tiers apply.
          "pricing": { "input_per_mtok": 1.25, "output_per_mtok": 10.0 },

          // Shipped F102/S348 — how the prompt cache is fed: "prefix" (default),
          // "markers", or "none". The model's value overrides the endpoint's;
          // user-only. Shipped F118/S468: what cache reads and writes cost, in
          // USD per million tokens, each optional; a rate left out is the
          // catalog's (when the catalog supplies the price) or the input rate.
          "caching": {
            "mode": "prefix",
            "read_per_mtok": 0.125,
            "write_per_mtok": 1.5
          }
        }
      }
    }
  },

  "budgets": { "system_prompt_warn_limit": 10000 },

  "bash": {
    "default_timeout_s": 120,
    "max_timeout_s": 3600,
    "inline_output_bytes": 16384,
    "inline_output_lines": 400,
    "max_output_bytes": 67108864,
    "env_strip": []
  },

  // F35/S303 — deny beats allow; `deny` is an alias for `off`.
  "sandbox": {
    "mode": "macos",
    "network": { "mode": "open", "allow": [], "deny": [] }
  },

  // User-only. storage.md has every key and default.
  "session": {
    "storage": { "limit": "16GiB" }
  },

  "tui": {
    "bash_verbosity": "command",

    // condensed coalesces consecutive pure thinking and working or succeeded
    // commands into one summary line, keeping the current action visible and
    // folding settled trailing thoughts and a following reply's closed thought.
    "transcript_verbosity": "condensed",

    // USER-ONLY (F92/S297): what Enter does with a line typed while a turn runs.
    // steer joins the running turn at its next round boundary; queue waits for the
    // next turn. Ctrl+Enter (or Alt+Enter) does the other one.
    "submit_while_running": "steer",

    // USER-ONLY (F93/S300): how the prompt field is edited, "default" or "vim".
    "editing_mode": "default",

    // USER-ONLY (F125/S80): whether /diff fills added and removed lines with a color.
    "diff_tint": true,

    // USER-ONLY (F139/S584): what plain `servo` opens, "new" or "sessions".
    "start": "new",
    // What the first and the last row show (F155). These are the defaults.
    "components": {
      "titleline": { "left": ["{cwd} {branch}"], "center": [], "right": ["{context.percent} context", "{cost}"] },
      "statusline": { "left": ["{vim}", "{model}", "{effort}"], "center": [], "right": ["{hints}"] }
    }
  },

  "logging": { "level": "info", "include_content": false },

  // `auto_title` ships (default true): the first message of a new session is
  // sent to the `model.summarizer` role (the default model when unset) for a
  // few-word title. `storage` ([storage](storage.md)) is
  // user-only, and says how much stored sessions may take on disk.
  // `on_disconnect` ships (user-only, default "detach"): what a session in a
  // process of its own does when its last terminal is lost.
  // `on_ask_detached` ships (user-only, default "wait"): what it does with a
  // question while no terminal is attached.
  "session": {
    "auto_title": true,
    "on_disconnect": "detach",
    "on_ask_detached": "wait"
  },
  "telemetry": {
    "otlp": {
      "endpoint": "http://localhost:4317",
      "protocol": "grpc",
      "include_content": false
    }
  },

  // PLANNED plugin/built-in entries (top-level, user-only until project trust).
  // shipped (F12): `limits` caps the whole session (a resume carries what the log
  // holds); `predictive_stopping` (default true) refuses a request whose own input
  // would cross `tokens` or `cost`.
  "budgeting": { "limits": { "turns": 10, "requests": 200, "tokens": 2000000, "cost": 5.0 }, "predictive_stopping": true },
  "context": {},        // shipped: takes no settings, only `disabled`/`hook_timeout_s`
  "compaction": { "auto": false, "auto_threshold_percent": 90, "strategy": "per_message" }, // shipped (F11, F140): or "full_window"; and `hook_timeout_s`, default 120
  "worktree": { "root": "~/.servo/worktrees", "auto": false, "default_prefix": "agents" }, // shipped (F101): root defaults to <SERVO_HOME>/worktrees
  "checkpoints": { "max_history": 50, "max_file_size": "50MiB", "exclude": [] }, // shipped (F52, F135): integer 1 to 1000, a size, gitignore patterns; and `hook_timeout_s`, default 30
  "hooks": { "handlers": [] }, // shipped (F51): command and HTTP lifecycle handlers; `hook_timeout_s`, default 600 cap
  "context_files": {
    // Replaces the default list when set; paths are relative to the workspace root.
    "files": ["AGENTS.md", "CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md", "GEMINI.md", "CONTEXT.md", ".github/copilot-instructions.md"],
    "read_nested": true,
    // Per-file read limits; the first reached applies. Tokens are bytes / 4.
    "max_context_read_tokens": 3500,
    "max_context_read_lines": 200,
    // Cursor-style *.mdc rules (S469) and Copilot-style *.instructions.md (S442).
    "rule_files": { "enabled": true, "directories": [".cursor/rules"] },
    "instruction_files": { "enabled": true, "directories": [".github/instructions"] },
    // Claude Code's *.md rules (S1069).
    "claude_rules": { "enabled": true, "directories": [".claude/rules"] }
  }
}
```

Future domains, owned by existing roadmap slices, are:

- **Voice** (`F128`, [ADR-0055](../adr/0055-local-voice-input.md)): the user-only `voice`
  plugin entry ships, with `language`, `record`, and `max_recording_s`, described in [voice input](voice.md).
- **GitHub references** (`F95`, [ADR-0099](../adr/0099-github-references-resolve-through-gh.md)): the
  `github` plugin entry ships, with its project-only `repo` key and its user-only `include_body` key, described in
  [GitHub references](github.md#configuration).
- **Providers and models** (`F13`/`F87`/`F112`/`F118`): no credential key is planned
  beyond `api_key_env` and `api_key_secret`, which ship. Explicit provider and model
  `pricing` already ships (`F12`/`S31`): user-only, USD per million tokens, both
  rates required, with cache rates beside `caching.mode` (`F118`/`S468`).
  Reasoning defaults and `capabilities.reasoning.efforts` already ship (`F87`):
  they are user-only, and a model's declaration overrides the
  provider's even when empty. The rest of `capabilities` and the model `request` object ship with
  `F112`: a declaration is authoritative, else what the endpoint's saved list and the
  models.dev catalog say is read, else the default sends
  ([ADR-0053](../adr/0053-discover-models-and-capabilities.md)). Models.dev pricing ships as the fallback when no explicit
  pricing is configured (`F118`/`S447`), on the catalog fetch and cache that `S456`
  ships for context windows, with explicit values always winning, a local cache with
  refresh, and offline/failure behavior that never blocks a request.
- **Session** (`F135`): `session.storage`, with its keys in [storage](storage.md). A
  size is a non-negative number followed by a case-insensitive
  unit: SI `KB`/`MB`/`GB`/`TB` (powers of 1000) or IEC `KiB`/`MiB`/`GiB`/`TiB`
  (powers of 1024), such as `"10mb"` or `"100KiB"`. Bare numbers are rejected.
- **Plugins and built-ins** (`F12`/`F33`/`F48`/`F53`/...): `jobs.max_log_bytes` ships
  with background jobs (`F33`): an unsigned integer from `0` through `u64::MAX`,
  default `52428800` (50 MiB), absent or `null` using the default; another type or an
  unknown key in the block is an error naming the key, and an unknown key names the
  allowed one. The cap is applied as a job writes output, and bytes past it are
  discarded and the job marked `truncated`; it is not retroactive to an existing log.
  The plugin sets a 30-second hook timeout so session-end cleanup can stop several
  jobs. `budgeting.limits`
  and `budgeting.predictive_stopping` (both ship with `F12`). `limits` takes `turns`,
  `requests`, and `tokens` as whole numbers of at least 1, and `cost` as a finite
  number above 0 in USD; a key left out is unbounded, and with none set the plugin
  stops nothing. Its gates are registered all the same, for a budget that an app
  [sets later](rpc.md#what-the-session-connection-gains) and for the limits of a session above. `requests`,
  `tokens`, and `cost` cover the session and everything below it
  ([subagents](subagents.md#budgets)), and `turns` the session alone: `turns` are Servo turns that
  sent at least one model request, `requests` are model rounds (a retry of one round
  is not another), `tokens` are input plus output as the provider reports them,
  and `cost` is priced per request at the model's price: its `pricing`, else zero
  on a local preset, else the models.dev catalog's (`F118`/`S447`), at the cache rates of `S468`. With a `cost` limit set, a turn
  stops before its first request, and before any later request, when the session's model
  has no known price (or no model is known), with a reason starting `budget cannot be
  checked:` naming the model when one is known; a zero-cost model, stated or local, is
  priced and allowed, and without a `cost` limit an unpriced model runs with the other
  limits. A reply's cost is its
  fresh input at the input rate, its cached tokens at the cache read rate, its written tokens
  at the cache write rate, and its output at the output rate, all at the rates of the
  tier its `input_tokens` falls in; the estimate behind `predictive_stopping` cannot know
  whether a request will hit the cache, so it prices all of the input at the input rate
  of that tier. Cost is
  counted in exact whole units (a trillionth of a dollar: tokens times micro-USD per
  million tokens), the limit is converted to them once with rounding, and a cap is
  reached when the sum is equal to or past it, so ten requests of exactly $0.10
  reach a `$1.00` cap and the eleventh is refused; the usage report counts in the
  same units. `tokens` and `cost` count what the provider reports, and an endpoint
  that reports zero tokens (one that ignores `stream_options.include_usage`) counts
  as nothing: the first such reply from each model under a `tokens` or `cost` limit
  is a warning that those caps cannot count it, and `turns` and `requests` still
  hold. What the budget does not cover (a nested `servo run`, failed or interrupted
  rounds, and others) is
  listed under Known Ceilings in [ADR-0029](../adr/0029-publish-the-budgeting-plugin.md).
  `predictive_stopping` (boolean or `null`, default `true`; `null` is the default,
  which is what lets a trusted project set it over a user's `true`, and any other
  type stops the plugin registering) also refuses a request whose
  estimated input alone would cross `tokens` or `cost`; with it off, a request is
  refused only after a limit is reached. The model is never told its budget:
  no setting restates what is left to it, and a stop ends the turn without adding
  to the transcript. A value outside these ranges, or a key the plugin does not
  have, stops the build naming the key. The budgeting manifest declares `Limit`
  rules for `limits.turns`, `limits.requests`, `limits.tokens`, and `limits.cost`,
  and a `DefaultOn` rule for `predictive_stopping`, which core enforces over
  project layers (see **Manifest-declared narrowing**). An equal limit is allowed;
  raising a limit, removing one, replacing the whole `limits` object where limits
  are in effect, or turning `predictive_stopping` off while it is on is a config
  error naming the file and key. `predictive_stopping: null` means the default,
  which is on, so it is allowed, and where the user set no number for a limit
  there is nothing to remove. `compaction.auto` (default `false`)
  with `compaction.auto_threshold_percent` (integer 1–100, default `90`, percentage
  of the resolved model's context window: where automatic compaction starts, and what
  `per_message` has to bring the context under) and `compaction.strategy`
  (`"per_message"`, the default, or `"full_window"`; a value none of them takes stops the
  build naming the key),
  `checkpoints.max_history` (integer 1 to 1000, default `50`, the restore points `/undo`
  keeps) and `checkpoints.max_file_size` (a size, default `"50MiB"`, `F135`), both
  user-only, and `checkpoints.exclude` (list of gitignore-style patterns, default `[]`;
  it and `max_history` ship with `F52`, and a value outside the range or of the wrong type stops
  the build naming the key),
  `hooks.handlers`, `context_files.files`, `context_files.read_nested`,
  `context_files.max_context_read_tokens` / `context_files.max_context_read_lines`
  (integers of at least 1; the per-file read limits, defaults 3500 and 200),
  `context_files.rule_files`, and `context_files.instruction_files` (`F48`; unknown
  keys are refused, `directories` replaces its default list, each directory is
  scanned recursively, and a missing directory is not an error). The context files
  plugin also reads the Servo home's `AGENTS.md` and `CONTEXT.md` as user-level
  context files ([ADR-0125](../adr/0125-user-level-context-files.md)):
  both are loaded, `AGENTS.md` first and the workspace root's files after them,
  the project's files win where they differ,
  neither replaced by `context_files.files`, and no context file read outside the
  workspace but these two.
- **Agent Plugins** (`F183`): the user-only `packages.auto_update` (default `false`), `packages.min_age_days` (default 7, at most 365), and
  `packages.overrides.<package>`, with both of these, `disabled`, and `env`
  ([Agent Plugins](agent-plugins.md#updates)).
- **Updates**: the user-only `update.check`, on by default, and `update.auto`, off by default
  ([distribution and updates](distribution.md#automatic-updates)).
- **Automations** (`F100`): the user-only `automations.day_cost`, 25 USD by default
  ([automations](automations.md#limits)).
- **Web interface** (`F71`): the user-only `web.port`, 5470 by default ([web interface](web.md#commands)).
- **Canvases** (`F68`, `F164`, `F165`): `experimental.browser.sites`, what the browser of the Mac app may open, a map from a site to `"allow"` or `"deny"`, is
  built. Planned are `canvas.sites`, the same for what a page may load from, and `canvas.panels.<name>`, `{ "sites": { "<site>": "allow" | "deny" },
  "sessions": "allow" | "deny" }`. Only the user's own config can allow, and a project can deny, through a new narrowing check,
  `DenyOnly` ([canvases](canvases.md#sites-planned), [browser canvas](browser.md#which-sites)).
- **Memory** (`F131`): the user-only `memory.approve`, `none`, `model`, `reflection`, or `both`, and `memory.remind`, `true` unless set ([memory](memory.md#configuration)).
- **Local ports in the sandbox** (`F166`): the user-only lists `sandbox.network.listen` and
  `sandbox.network.connect`, empty by default, each an array of ports from 1 to 65535 ([executors](executors.md#listening-on-this-computer)).
- **TUI:** the user-only
  `tui.editing_mode` (`S300`, [vim-style editing](vim-editing.md)) and the dedicated
  `~/.servo/keybinds.json` already ship (`F93`/`S299`, with the `/keybinds`
  screen that writes it, `S412`), and so do theme selection and theme files
  (`F27`). `tui.submit_while_running`
  (`F92`) is user-only session behavior.
- **Writes:** config writers preserve JSONC and target user config, with one
  exception: the plugin settings writer (`servo_agent_core::edit_plugin_setting`, or
  `PluginAdmin::edit_plugin_setting` from a surface) may also write the trusted
  project's `.servo.json`. Today only `servo mcp add` and `servo mcp rm` with
  `--scope project`, and `/mcp add` and `/mcp rm`, ask it to
  ([ADR-0025](../adr/0025-mcp-client.md), amending
  [ADR-0011](../adr/0011-config-shape-and-trust.md)); every other writer, including
  `servo config` and `/config`, never touches a project file. The project write is refused for an untrusted project
  with the `servo trust grant` hint, targets only a project file the session's
  configuration reads (the project root's `.servo.json` by default, created when
  absent), refuses `disabled`, `hook_timeout_s`, `command`, and `args` as the first
  key below the plugin block, and takes its lock under
  `<SERVO_HOME>/locks/<sha256 of the path>.lock` so no lock file lands in the
  repository. A write to a config file waits for its lock for 10 seconds and then fails with
  an error that names the lock. Provider credentials are stored through the secrets plugin, never in config.
  `servo config set|unset` and `/config set|unset` (`F89`) edit one key through jsonc-parser's CST, so comments, trailing commas,
  key order, a byte-order mark, and the file mode survive; when an object repeats a key, the last occurrence is the effective value, edits target that occurrence, and removing the key removes every duplicate so no earlier occurrence resurfaces; a key added to a
  one-line object lays that object and the objects around it out one property per
  line, missing blocks are created, and a removal keeps its block even when empty.
  `plugin enable|disable` and the plugin settings writer edit through the same CST
  editor. They differ from `config unset` in two things: a comment trailing a
  removed key is moved to a line of its own instead of going with the key, and a
  file holding no value, or only `{}`, is written out laid for reading.
  `servo config edit` replaces the whole file from an editor's draft, only while
  the file still holds what the draft was made from. Every write validates the
  whole candidate file on its own (the schema, every extracted value, and the
  plugins' settings against it), not merged with project files, so a broken
  `.servo.json` cannot block fixing the user file and a bad `SERVO_*` variable is
  the environment's problem. A refusal leaves the file untouched. `<id>.disabled`
  for an installed plugin goes through the plugin toggle below, with its refusals.
  A key is dot-separated; a segment holding a dot is written as a JSON string
  (`models."gpt-4.1"`) or in brackets (`models[gpt-4.1]`), and a listing prints the
  quoted form only where a segment needs it. A value is JSON when it parses as
  JSON and the text itself otherwise. A key the schema does not place, or one
  under a plugin this build does not install, is refused before anything is read
  or written. Each write reports when a running servo applies it, from the key
  tree (`core/src/config/schema.rs`), where every key states that timing, what a
  project file may do with it (user-only, project, narrow-only, or
  trust-gated), and the default and description the reference gives it. The
  reference pages' `budgets`, `sandbox`, `permissions`, `bash`, `tui`,
  `telemetry`, `logging`, `update`, `session`, and `trust` tables are written from the tree:
  `task docs:config` rewrites them and a core test fails while one is stale.
  The timings a write reports are `after /reload` for what the reload refresher
  rebuilds (`providers`, `sandbox`, `bash`, `budgets`, `permissions`,
  `model.summarizer`/`model.decision`, plugin settings and hook timeouts),
  `next session` for what a session reads when it opens (`model.default`, `tui`
  presentation, `logging`, `telemetry.otlp.include_content`), and `restart` for
  what a process reads once (`telemetry` exporter settings, `theme`, `trust`,
  `experimental` as a whole, and a root nothing reads; a key under `experimental` takes the
  timing of the setting it stands for, and a key the tree does not name takes its
  block's timing). Plugin enable/disable writes only `<id>.disabled` in the
  user config: disable writes `"disabled": true`, enable removes that key, and every
  other key, comment, trailing comma, and formatting decision is left intact. The
  edit is a jsonc-parser CST edit (not a parse-and-reserialize), writes through
  a temp file in the same directory and atomic rename (a symlinked config is written
  at its link's target, so the link survives), creates missing directories
  and files as `0700`/`0600`, preserves an existing file's mode, and leaves an
  absent file absent when enabling. Empty `SERVO_CONFIG` remains unset, matching
  config path rules. Refusals (unknown/required plugin, active frontend, a
  provider/executor in use, or the secret store a provider key in
  use is read from) happen before the file is touched, and
  the candidate plugin set is validated before writing.
- **Trust is not a config boolean.** Project trust (`F37`, amended by `S509`) records
  each canonical project root and its current content digest in `$SERVO_HOME/trust.json`
  via `servo trust status [--json] | grant | revoke`, or through the TUI's startup
  trust question. Config only adds the user-only `trust.deny_behavior` (`quit`
  default, `no_config`) that chooses what the TUI does after a decline; headless
  runs always refuse with the grant hint. See
  [ADR-0017](../adr/0017-project-trust-store.md) and
  [ADR-0043](../adr/0043-content-bound-trust-and-host-enforced-narrowing.md).
