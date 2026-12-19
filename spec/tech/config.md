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
| 1 (lowest) | User config: `~/.servo/config.json` | `SERVO_CONFIG` replaces this path; `SERVO_HOME` replaces `~/.servo` |
| 2 | Project config: every `.servo.json` from the git repository root down to the cwd | Nearer files override farther ones. Outside a git repository, only the cwd is checked. A resumed session layers from the session's own `cwd`, not from wherever the resume was typed, so a resume runs with the configuration the workspace had. The surface a resume starts is chosen from those same layers, so they are read from the session's workspace before the surface is built: resuming project A from project B starts A's frontend, not B's. |
| 3 | Environment: `SERVO_MODEL`, `SERVO_BASE_URL`, `SERVO_API_KEY_ENV` (and `SERVO_LOG_LEVEL` for `logging.level`) | See environment overrides below |
| 4 | `-c <key>=<value>`, global and repeatable before the command | One invocation only: every config read in the process (the surface, a run, an in-process child, `/reload`) sees it, nothing writes it, and a command the session spawns does not inherit it. It is the person's command line, so it may set user-only keys and is not narrowed as a project is. A `SERVO_*` variable yields to a `-c` of the same key (`-c model.default` over `SERVO_MODEL`, `-c providers.<resolved>.base_url` over `SERVO_BASE_URL`, `-c providers.<resolved>.api_key_env`/`api_key_secret` over `SERVO_API_KEY_ENV`, `-c logging.level` over `SERVO_LOG_LEVEL`). It is checked as a user layer, and an error names `-c` as its source. Refused under `SERVO_BASH`. Key and value grammar as `servo config` below. |
| 5 (highest) | CLI flags: `-m/--model`, `--bash-verbosity LEVEL`, `--effort LEVEL`/`--thinking LEVEL`, `--approve never\|always` | Model value (`provider/model` or `model`); a `tui.bash_verbosity` level (`description`, `command`, `output`); or a reasoning effort level the resolved model declares (`--effort` and `--thinking` set the same override, which outranks `default_reasoning_effort` and, on resume, a stored override) |

Every config file is parsed as **JSONC**: `//` and `/* */` comments and trailing commas are valid. Other JSON5 extensions are not accepted; single quotes, bare property names, missing commas, and non-JSON numbers are syntax errors naming the file and line/column. A UTF-8 BOM is ignored, and a comments-only file is an empty settings object. The same parser is the intended parser for the dedicated keybind and theme files; wire payloads, session records, and plugin payloads remain strict JSON.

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
  "permissions": { "approval": { "headless": "never" } },
  "budgets": { "system_prompt_warn_limit": 4000 },
  "bash": {
    "default_timeout_s": 120,
    "max_timeout_s": 3600,
    "inline_output_bytes": 16384,
    "inline_output_lines": 400,
    "env_strip": []
  },
  // Built-ins and plugins are top-level entries keyed by id; there is no wrapper.
  "tui": { "disabled": false, "bash_verbosity": "command", "transcript_verbosity": "condensed", "submit_while_running": "steer" },
  // `mcp.servers` is a map keyed by server name; the entry shapes are in the MCP client spec.
  "mcp": { "servers": { "github": { "command": "github-mcp-server", "args": ["stdio"] } } }
}
```

The accepted `tui` shape is `{ "bash_verbosity": "command", "transcript_verbosity": "condensed", "submit_while_running": "steer", "disabled": false, "hook_timeout_s": 5 }`;
all five are optional, `bash_verbosity` defaults to `"command"`,
`transcript_verbosity` defaults to `"condensed"`, `submit_while_running` defaults
to `"steer"`, and an omitted `hook_timeout_s` uses the five-second hook default.
Keys reserved for later slices fail loudly with a hint naming the owning roadmap
item rather than being ignored or mistaken for plugin ids. For example:

```jsonc
{
  "providers": {
    "openai": {
      "pricing": { "input_per_mtok": 0.0, "output_per_mtok": 0.0 }
    }
  },
  "jobs": { "max_log_bytes": 52428800 }
}
```

`providers.openai.pricing` is refused with a hint pointing to explicit pricing
(`F12`/`S31`) and models.dev inference (`F118`/`S447`). `jobs` is structurally a
valid top-level plugin entry, because a plugin owns its keys, but this build
installs no jobs plugin, so plugin lookup refuses it with the installed-plugin list.
The setting arrives with background jobs (`F33`).

- **Providers are named endpoints.** `providers.<name>` holds:
  - `base_url` and a key source: where requests go and where the key comes from. `api_key_env` names an environment variable. `api_key_secret` names a logical secret in the `secrets` plugin's OS keychain store, normally `provider/<name>`; setting both `api_key_env` and `api_key_secret` on one provider is an error because the source is ambiguous. `SERVO_API_KEY_ENV` overrides either source for the resolved provider.
  - `api`: the provider factory that encodes for that endpoint. It defaults to `chat_completions`, which the required `core` plugin registers through the same `Registry::provider` path plugins use (the OpenAI-compatible Chat Completions wire format). Config extraction reads `api` structurally; after plugins load, every configured `providers.*.api` is validated against the enabled registrations, and an unknown id is an error naming the key and the registered ids. The planned Anthropic-compatible API name is `messages`; it is unsupported until its plugin ships and its error hint names `F9`/`S23`.
  - `extra_body`: merged into every request body (for example, reasoning params). A canonical `reasoning_effort` the session asks for overrides `extra_body` and `params` for that key, and an absent canonical effort removes any configured `reasoning_effort` from the body; other keys pass through untouched. A configured `extra_body.reasoning_effort` is therefore never sent, and a run warns about it, naming the keys that replace it.
  - `headers`: extra request headers, sent on every request to that endpoint. For gateways that route or cache on one, such as OpenCode's `x-opencode-session`, or for a client-specific `user-agent`. Header names are case-insensitive and stored lowercased. The encoder's own headers (`authorization`, `content-type`, `accept`), and the framing headers it must control (`host`, `content-length`, `connection`, `transfer-encoding`), cannot be replaced: setting one is an error at load rather than a duplicate on the wire.
  - `pricing`: reserved for cost display and evals; this build rejects it with a hint (`F12`/`S31`, `F118`/`S447`).
  - `caching` (provider and model): `{ "mode": "prefix" | "markers" | "none" }`, how the endpoint's prompt cache is fed (`F102`/`S348`). `prefix` is the default and sends nothing extra, `markers` adds the cache markers of `S347`, and `none` sends none and says nothing about cache invalidation. A model's mode overrides its endpoint's, an unknown mode is an error naming the key and the three values, and the key is user-only. `caching.read_per_mtok` and `caching.write_per_mtok` are rejected with a hint until explicit pricing ships (`F12`/`S31`).
  - `models.<id>`: per-model profile. `default_reasoning_effort` is the default reasoning effort for new sessions using that model: user-only, a free-form single-token level validated against the model's effective declared efforts, applied when a session has no override, and overridden by `--effort`/`--thinking`, `/effort`, and a resumed session's stored override. `context_window` is the model's context window, a positive whole number of tokens (`F10`): user-only, read by `context usage`, the tool-result meter, and automatic compaction. When it is unset the window comes from the models.dev catalog cache (`S456`), and when that does not list the model either it is unknown: nothing guesses one. The catalog is fetched at most once a day, by a background task that never delays or fails a turn (the attempt is recorded before the fetch, so an unreachable catalog is also tried once a day, and a stale cache that supplies a model's window is refreshed like any other), from `SERVO_MODELS_DEV_URL` (default `https://models.dev/api.json`; empty turns the fetch off), into `<servo home>/cache/models-dev.json`; a session reads only that file, so a window the cache gains is seen by the next session, and offline use keeps the last cache. A provider name the catalog does not use still matches when every provider that lists the model id agrees on its window. A model switch or a reload changes the window the meter measures against. Explicit pricing, with cache rates, remains planned and overrides models.dev inference (`F12`). There is no top-level `reasoning` root.
  - `capabilities` (provider and model): `capabilities.reasoning.efforts` declares the free-form single-token reasoning levels an endpoint and model accept, in declared order with duplicates collapsed. It is user-only. A model's `efforts` list overrides the provider's even when empty, so an empty model list disables reasoning there, while a model `reasoning` object without `efforts` inherits the provider's; with neither declared, effective supported levels are empty. The effective set is authoritative: every flag, slash command, and configured default is validated against it, and the selected encoder can refuse a level its dialect cannot carry; reasoning levels are never sniffed, so an undeclared endpoint supports none and the error points at this key. The system role, the reasoning echo shape, the request params an endpoint accepts, and audio input are declared the same way (`F112`/`S421`/`S424`/`S425`, [ADR-0028](../adr/0028-capabilities-are-declared-or-read-from-the-catalog.md)), all user-only and all with the same precedence as `parts`: a declaration, else the models.dev catalog cache's fact for the model (`S456`) where it publishes one, else the default. The echo shape, the tool and structured-output facts behind `request`, and the audio input fact for an undeclared `parts` are read from the catalog. Servo never probes an endpoint to learn a capability, and unknown means sent.
  - `capabilities.system_role`: `"system"` (default) or `"developer"`, the role the first message of the request carries.
  - `capabilities.reasoning.echo`: how a stored reasoning is sent back, one of `"reasoning_content"` (default), `"reasoning"`, `"reasoning_details"`, or `"none"`. A boolean is refused with a hint naming the four strings. `reasoning_details` with no stored details sends nothing rather than guessing from text. An undeclared echo takes the field the catalog lists for the model (`reasoning_content` or `reasoning_details`), else the default.
  - `capabilities.request_params`: the request knobs the model accepts, any of `tool_choice`, `parallel_tool_calls`, `response_format`, `strict_tools`, `max_completion_tokens`, `seed`. Undeclared means nothing is refused on declaration grounds. A model's list replaces its provider's.
  - `capabilities.parts` also accepts `"audio"`, sent as an `input_audio` part for a wav or mp3 attachment. A list that leaves it out refuses a recording before anything is sent; an undeclared list sends every kind, except that the catalog's audio input fact decides an undeclared list: a model it lists with other inputs but not audio resolves to `text`, `image`, and `pdf`, and the refusal names the catalog and the declaration that overrides it. A model it lists with audio or does not describe is sent every kind, and a declaration, model over provider, always wins.
  - `models.<id>.request` (user-only): the typed request knobs sent with every request to that model, and absent means none is sent. `tool_choice` is `"auto"`, `"none"`, or `"required"`; `parallel_tool_calls` is a boolean; `response_format` is `"text"`, `"json_object"`, or `{ "json_schema": { "name", "schema", "strict"? } }`; `strict_tools` is a boolean that rewrites each tool schema at encode time (`additionalProperties: false`, every property required, optional ones nullable); `max_completion_tokens` is a whole number above zero; `seed` is a whole number. A knob is refused at config load, naming the key, when a declaration or a catalog fact says the model lacks it: `request_params` declared and missing it, the catalog's `tool_call: false` for `tool_choice`, `parallel_tool_calls`, and `strict_tools`, or its `structured_output: false` for `response_format`; a `request_params` that names the knob overrides the catalog. `n` above 1 and the knobs whose answer Servo discards (`logprobs`, `top_logprobs`, `modalities`, `audio`, `web_search_options`) are not `request` keys: one set in `extra_body` is refused when the provider is built, and one in the merged body is refused at encode time, each naming the key.

  Two names can share an `api`. For example, `openai` and `github` both speak `chat_completions`. Servo ships no built-in provider definitions; plugins may contribute provider factories, and the required `core` plugin contributes the built-in `chat_completions` factory. Every provider is still defined in config or environment. Every configured provider's `api` is validated after plugin registration, even if it is not selected, so an unsupported encoder cannot sit dormant until selected. `sandbox.mode` is validated the same way against registered executor ids. Context policy selection stays host code (the highest-priority registered policy, `identity` when none is registered; [ADR-0019](../adr/0019-model-managed-context-by-edits-and-priority-selection.md)) and adds no `context.policy` key; plugin registration, reload, and enable/disable likewise add no config keys.
- **Model roles and resolution.** `model` is an object:
  - `default`: required after environment and flag precedence. It is the model for the session's primary work.
  - `summarizer`: optional, used when content is summarized; falls back to the resolved default.
  - `decision`: optional, used for lightweight decision-type calls such as Jev; falls back to the resolved default.
  - Every value is `<provider>/<model-id>` or a bare `<model-id>`. With a prefix, the text before the first `/` must name a defined provider. Everything after it is the model id sent on the wire, so `openrouter/meta-llama/llama-4` sends `meta-llama/llama-4` to `openrouter`. An unknown prefix is an error listing the defined provider names.
  - A bare id is matched against a family table in core: `gpt-*`, `o<digit>*`, `codex-*` → `openai`; `claude-*`, `sonnet-*`, `opus-*`, `haiku-*` → `anthropic`; `gemini-*` → `google`. The inferred name must be a defined provider. No match, or no such provider, is an error whose hint suggests the `<provider>/<model-id>` form.
  - Each explicitly configured role resolves and validates its provider and credentials; an error names `model.<role>` and the file that supplied it. Project files may set all roles.
  - The resolved provider name and model id are recorded in `meta.json` and in each `model.request` event.
- **Session titles.** `session.auto_title` (boolean, default `true`; user and project layers may set it) sends the first message of a session that starts from nothing to the summarizer role for a title of a few words. The request goes to `model.summarizer`, which falls back to the default model, through `Config::resolve_role`: a summarizer on the provider the default model uses is served from the same endpoint, overrides included, and one on another provider keeps its own endpoint and key, because `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` describe the default role. With `false` no request is made. A resumed or forked session and a child session are never titled. See [sessions](sessions.md).
- **Environment overrides.**
  - `SERVO_MODEL` and `-m/--model` override only the default role; configured `summarizer` and `decision` roles remain in effect.
  - `SERVO_BASE_URL` overrides the resolved provider's `base_url`; `SERVO_API_KEY_ENV` overrides its key source (`api_key_env` or `api_key_secret`).
  - If the resolved provider is not defined in any file, these variables define it. Setting `SERVO_MODEL`, `SERVO_BASE_URL`, and `SERVO_API_KEY_ENV` is therefore enough to run with no config file. An environment-only provider may stand in for the selected default role; a different explicitly configured role still needs a provider defined in config (or supplied by the environment only when it matches the selected default).
- **Environment variable inventory.** This is the complete list of environment variables Servo reads or sets. A new environment variable is a configuration-contract change: it requires owner approval before implementation and must be added to this inventory in the same change. No additional variables are planned; future secret references resolve through existing provider credential variables or a named credential source without adding named variables.

  Config and runtime controls, read from the process environment:

  | Variable | Meaning |
  |---|---|
  | `SERVO_CONFIG` | Replaces the user config file path (`~/.servo/config.json`). |
  | `SERVO_HOME` | Replaces `~/.servo` for config, sessions, history, logs, and future keybind and theme paths. An empty value counts as unset. |
  | `SERVO_MODEL` | Overrides `model` (or only the default role when `model` is a role object). |
  | `SERVO_BASE_URL` | Overrides the resolved provider's `base_url`. |
  | `SERVO_API_KEY_ENV` | Overrides the resolved provider's key source (`api_key_env` or `api_key_secret`); its value names another environment variable, it is not the key itself. |
  | `SERVO_LOG_LEVEL` | Overrides `logging.level` for the local log only. Empty counts as unset; an invalid value is an error. It never affects OTLP or `include_content`. |
  | `SERVO_THEME` | `light` selects the light palette. |
  | `SERVO_TUI_TRACE` | Names the file that receives TUI frame timings; unset writes nothing. |

  Terminal and runtime-directory conventions Servo observes but does not own: `NO_COLOR` (non-empty disables colour), `COLORTERM` (`truecolor`/`24bit` selects 24-bit colour), `TERM=dumb` (plain output), `HOME` (fallback for the user's home directory), `XDG_RUNTIME_DIR` / `TMPDIR` (choose the dispatcher socket root, with `/tmp` as the fallback; see [Sessions and storage](sessions.md)), and `VISUAL` / `EDITOR` (the editor `servo config edit` opens, `VISUAL` first; an empty value counts as unset). Provider credentials are arbitrary variable names named by a provider's `api_key_env` (for example `OPENAI_API_KEY` or `GITHUB_TOKEN`), or for the resolved provider by `SERVO_API_KEY_ENV`; Servo reads them for auth and strips every configured credential variable plus the resolved endpoint's effective variable from command environments.

  Servo sets these in the environment of every session command and command shim, overriding any inherited value: `SESSION` (the session directory), `SERVO_SESSION_ID`, `SERVO_SOCKET`, `SERVO_TOKEN`, `SERVO_BASH=1` (commands spawned by the bash tool, after `bash.env_strip` so config cannot remove it), `PAGER=cat`, `GIT_PAGER=cat`, and `TERM=dumb`, and prepends the session `bin/` directory to `PATH`. In `sandbox.network.mode = "allowlist"` under the `macos` executor it also sets `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and their lower-case forms to the per-command broker URL `http://servo:<token>@127.0.0.1:<port>` (replacing inherited values) and removes every case variant of `no_proxy`/`NO_PROXY`; it never sets `NO_PROXY`, because a proxy bypass would escape the allowlist. Other modes leave inherited proxy variables untouched. These are session wiring, not user configuration.

  Build and evaluation harness only, never runtime configuration: `SERVO_TARGET` is set by Cargo for Servo's build script and compiled into `--version`, `SERVO_BIN` selects the binary in the benchmark Taskfile, and `SERVO_SECRETS_TEST_BACKEND` is read only by the test-only `servo-fixture` binary to choose the fixture secret backend's path (defaulting to `secrets-backend.json` in the working directory); the production `servo` binary never reads it.
- **Merge and provenance:** objects merge key by key; scalars and arrays replace. The nearest file wins per leaf, and a replacing scalar or array drops the old subtree's origins. Errors and config writes name the file that supplied the offending value, not merely the merged object; a source is never labelled twice. Merging is by key, so a plugin whose entries must win whole (`mcp.servers.<name>`) is also handed each file's own block, carried under the host-reserved key `$layers` and stripped before the plugin reads its settings ([plugin system](plugin-system.md#core-traits)); the plugin then lets the nearest file's definition win whole, as `mcp` does.
- **Budgets.** `budgets.system_prompt_warn_limit` (default `4000`, non-negative integer; `0` is rejected because it would warn on every prompt) is a diagnostic threshold in estimated tokens. Exceeding it prints a warning naming the top contributors at startup and in `servo session inspect --system-prompt`; the session still starts and the prompt is not trimmed.
- **Sandbox.** `sandbox.mode` names the executor: `macos` (default on macOS,
  available when `/usr/bin/sandbox-exec` exists) or `none` (default elsewhere).
  `sandbox.network` is `{ mode, allow, deny }`: `mode` is `off` (alias `deny`),
  `allowlist`, or `open`, defaulting to `off`; `allow` and `deny` are host rules
  (`host`, `host:port`, `[ipv6]:port`, with a leading `*.` matching strict
  subdomains and an omitted port matching every port), and `deny` always beats
  `allow`. `open` with a non-empty `deny` is rejected as a configuration error
  because open mode cannot enforce deny rules, including when a project appends
  deny rules under a user `open` mode. A project `.servo.json` may narrow this
  block but never widen it: it may replace `sandbox.mode = "none"` with a
  confined executor, cannot remove or switch a confined executor, may lower
  `sandbox.network.mode` (`off < allowlist < open`), may only keep allow rules
  that a user allow rule covers, and may append deny rules subject to that
  rejection. Choosing a confined executor where the user allowed `none` is
  narrower; widening the network is user-only. The executor contract and denial
  audit are in [executors](executors.md#macos-containment). An absent
  `telemetry.otlp` disables tracing and exports nothing.
- **Permissions.** `permissions.approval.headless` is `never` (default) or
  `always`: how a request to rerun a command the sandbox refused is answered when
  there is nobody to ask, child sessions included. `always` grants only the narrow
  option. `servo run --approve` overrides it for one run. It is user-only, any
  other key under `permissions` is refused, and `permissions.rules` is refused
  with a hint naming `F38`/`S107`. See
  [executors](executors.md#escalation-on-denial).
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
    exported; credentials are never exported, even then. Config is reloaded for each
    session create or resume, so opt-in and `include_content` follow that session's
    config while the process's one exporter, queue, and failure latch stay shared.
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
- **Required, no defaults:** `model.default` (after `SERVO_MODEL`/`-m` precedence), plus the resolved provider's `base_url` and a usable key for every explicitly configured role. With `api_key_env`, the named variable must be set and non-empty. Without `api_key_env`, the provider reads `api_key_secret` when set or the default logical secret `provider/<name>` from the `secrets` plugin; the key is resolved at startup, so a missing secret or disabled/missing plugin fails before the first request with an error that names the secret and the plugin. Logical names are 1-200 characters from letters, digits, `.`, `_`, `/`, and `-`; the keychain account adds the `servo-agent/` prefix (`servo-agent/provider/openai`), and `servo secret` hides that prefix. Keychain values are stored per user and never written to config, a session log, or diagnostics. Every check runs at startup, so a missing key never fails on the first request. The prompt-inspection and TUI-config loaders validate every other domain without requiring a model or API key; when they load a config, they agree with the session loader.
- **User-only keys:** a project `.servo.json` may not set, whether or not the project is trusted:
  - `providers.*.base_url`, `providers.*.api_key_env`, `providers.*.api_key_secret`, `providers.*.api`, `providers.*.headers`, `providers.*.capabilities` (including `capabilities.reasoning.efforts`), or a provider model's `capabilities` / `default_reasoning_effort` / `context_window` / `request`
  - anything under `sandbox`
  - `bash.env_strip`
  - anything under `telemetry`
  - anything under `logging`
  - `experimental`
  - anything under `trust`
  - anything under `permissions`
  - host-owned plugin controls: `disabled` and `hook_timeout_s` in any plugin/built-in block, including `tui.disabled`, `tui.hook_timeout_s`, `sandbox.disabled`, and `sandbox.hook_timeout_s`
  - `tui.submit_while_running` (a session-behavior setting, not rendering)

  A cloned repository could otherwise send the API key or transcripts elsewhere, register code, or weaken sandboxing; setting one is an error naming the file and key, and these keys come only from user config, environment, or flags. `sandbox` is shape-checked in project files and then narrowed against the effective user settings as described under **Sandbox**; a project may tighten it but never widen it. A project may set `model` (all roles), `budgets`, `bash` limits, and TUI rendering keys (`tui.bash_verbosity`, `tui.transcript_verbosity`, and future `tui.components`), because those only choose among user-defined endpoints, size warnings, or how much is drawn.
- **Project trust gates plugin entries.** Any non-core top-level plugin/built-in entry in a project layer is trust-gated. Trust is user state, not a config boolean: the canonical local project root (symlinks resolved, nearest ancestor with `.git`, else the canonical cwd) is recorded in `$SERVO_HOME/trust.json` (falling back to `~/.servo/trust.json`), never in config. The file is `{"version": 1, "trusted_roots": [sorted absolute roots]}`, written owner-only (`0600` on Unix) through a temp file and rename under an exclusive lock. A missing store trusts nothing; a corrupt store, unknown version, or relative entry fails closed only when trust is consulted, for a headless project that sets a gated key or when the TUI asks its startup trust question. Without trust, headless surfaces refuse with an error naming the root and keys and a hint to run `servo trust grant`. Bare `servo` asks once inside the TUI before opening a session, in a startup question box that replaces the prompt field, for any untrusted project workspace (a repository or a directory with project config), even without gated keys. Accepting reloads the project's plugins and model catalogue under trust; declining follows the user-only `trust.deny_behavior` (`quit` default, or `no_config` to start with every layer of the untrusted project's config skipped and a visible notice naming all of its keys; a child session inherits the parent surface's policy). Once trusted, the project's plugin blocks are shape-validated and loaded; security-owned keys in the list above remain hard errors, and external subprocess `command`/`args` remain rejected until `F53`/`S142`. See [ADR-0017](../adr/0017-project-trust-store.md). A trusted project's `mcp` entries start programs on the host, outside the sandbox ([MCP client](mcp.md#containment)), so a trust grant covers them.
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
  two modes. The remaining planned rendering key is
  `tui.components.titleline` / `tui.components.statusline` (each with `left`,
  `center`, and `right` segment arrays); it is rejected with a hint until its
  slice ships. Host-owned keys in the same block (`disabled`, `hook_timeout_s`) are
  stripped before the TUI plugin reads its settings; presentation-only `tui` config
  is not passed to plugin settings, so a build without the TUI plugin linked still
  accepts `tui.bash_verbosity`, `tui.transcript_verbosity`, and
  `tui.submit_while_running`, while those host-owned keys require the TUI plugin. Likewise, the `sandbox` block is shared: the host owns `mode` and `network` (narrowable by a project), while the `sandbox` plugin reads only `disabled` and `hook_timeout_s`, and unknown keys are shape errors.
- **Dedicated user files.** Two surfaces do not live in `config.json`:
  - Keybinds live in `~/.servo/keybinds.json` (`$SERVO_HOME/keybinds.json` when
    `SERVO_HOME` is set). There is no `keybinds` config key and no project-level
    keybind file.
  - Themes live in `~/.servo/themes/<theme_name>.json` (`$SERVO_HOME/themes/` when
    set). The top-level `theme` selector is the file stem (without `.json`), never a
    project-supplied path. Theme selection is planned (`S75`/`S353`).

  Both files parse with the same strict JSONC parser as config. Config never points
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
  directly at the root: `jobs`, `secrets`, `mcp`, `budgeting`, `context`, `compaction`, `hooks`,
  `context_files`, or an external `<id>`. There is no `plugin`/`plugins` wrapper and
  no `external` marker; an external plugin entry uses host-owned `command` and
  `args` directly once the subprocess host exists (`F53`/`S142`), and until then an
  entry setting either field is rejected with a hint naming that ownership. Core
  validates and strips `disabled` and `hook_timeout_s` before the plugin reads its
  settings; the plugin validates the rest. A plugin id that collides with a current,
  planned, or legacy core root is rejected (the documented `tui` and `sandbox`
  shared roots are the exceptions). `mcp` ships: its `servers` entry is a map keyed
  by server name, with the entry keys, scopes, and precedence defined in the
  [MCP client](mcp.md) spec. An id that is not compiled into the build is an error listing the
  installed plugins and the core keys, so a typo cannot silently leave a plugin
  enabled.
- **Skills** (`F49`, [ADR-0024](../adr/0024-publish-the-skills-plugin.md)): the `skills` entry takes two optional lists, and an unknown key or a bad entry is a startup error naming it. A list that is present replaces its default, and `[]` turns that scope off.
  - `global_dirs`: absolute paths or `~/`-prefixed ones, searched in order. The default is `skills/` under Servo's home (`SERVO_HOME`, else `~/.servo`), then under `~/.agents`, `~/.claude`, `~/.pi`, `~/.codex`, `~/.gemini`, `~/.github`, `~/.copilot`, and `~/.cursor`. A `~/` entry on a session with no `HOME` is skipped with a warning.
  - `project_dirs`: paths relative to the project root (the trust identity: the nearest ancestor holding `.git`, else the working directory), which may not be absolute or use `..`. The default is `skills/` under `.servo`, `.agents`, `.claude`, `.pi`, `.codex`, `.gemini`, `.github`, `.copilot`, and `.cursor`.
  - A skill's name belongs to the first directory that has it: project directories before global ones, then list order. Project directories are read only when the project is trusted, and the `skills` block is a plugin entry, so a project layer may set it only for a trusted project like any other.
- **Disabled secrets plugin:** with `secrets.disabled: true`, or a build without the `secrets` plugin, there is no keychain storage or retrieval, no default or `api_key_secret` provider key resolution (startup fails with an error naming the plugin when a provider needs it), no `servo secret` operations (the command reports the disabled plugin), no redaction hooks, and no redactor contribution for the host boundary to apply. Telemetry's credential sanitizer remains independent and still applies to traces.
- **Experimental and planned keys.** `experimental` is an opaque object accepted
  only in user config and ignored by validation; no known key names inside it
  produce hints. Every planned core root is reserved now so a plugin cannot claim
  it: `permissions.rules` and the `session` keys this build does not read
  (`session.storage_limit`) get hints naming their owning slices, and
  `providers.*.pricing`, model pricing, cache rates under `caching`, capabilities
  beyond the ones above and planned plugin blocks are rejected with hints
  until the code that reads them ships. `sandbox`, `sandbox.network`, provider/model
  `capabilities.reasoning.efforts`, provider/model `caching.mode`, per-model
  `default_reasoning_effort`, and per-model `context_window` are read by this build. Unknown keys elsewhere
  are errors naming the accepted keys. JSONC syntax errors name the file and
  line/column.
- **Errors are actionable:** every config error uses the two-line standard shape
  naming the source (file path, environment variable, or flag), the key path, and
  the fix:

```text
Error: /repo/.servo.json sets providers.openai.base_url, which only user config may set
Hint: move it to ~/.servo/config.json or set SERVO_BASE_URL
```

## Future config structure

The shapes below are the agreed target for slices that have not shipped. Keys not
present in the "Configuration" example above remain rejected with a hint naming the
owning roadmap item; they are not accepted early.

```jsonc
{
  "model": {
    "default": "openai/gpt-5",
    "summarizer": "openai/gpt-5-mini",
    "decision": "openai/gpt-5-mini"
  },

  // PLANNED F38/S107 — user-only. Bash is the only model-facing tool, so rules
  // match commands (no `tool` field or per-tool matrix). Ordered first-match
  // rules never widen sandbox containment. `approval.headless` already ships.
  "permissions": {
    "rules": [
      { "command": "cargo *", "decision": "allow" },
      { "command": "git push *", "decision": "ask" },
      { "command": "rm -rf *", "decision": "deny" }
    ]
  },

  // PLANNED S75/S353 — theme file stem; loads ~/.servo/themes/<theme_name>.json.
  "theme": "dark",

  "providers": {
    "openai": {
      "api": "chat_completions",
      "base_url": "https://api.openai.com/v1",
      "api_key_env": "OPENAI_API_KEY",
      "extra_body": {},
      "headers": {},

      // `reasoning.efforts` (F87), `parts` (F14), and the keys below (F112,
      // ADR-0028) are shipped. The precedence is a declaration,
      // else the models.dev catalog cache's fact for the model, else the
      // default; an endpoint is never probed, and unknown means sent.
      "capabilities": {
        // Shipped (F14): the kinds of input the model takes, any of "text",
        // "image", "pdf", "audio". User-only. Undeclared means every kind is
        // sent, unless the models.dev catalog lists the model without audio
        // input, which refuses audio until a declaration says otherwise; an empty list means text only; "text" is always accepted. A
        // model's list replaces its provider's.
        "parts": ["text", "image", "pdf"],

        // F112/S425: "system" (default) or "developer".
        "system_role": "system",

        // F112/S424: the request knobs the model accepts: any of
        // tool_choice, parallel_tool_calls, response_format, strict_tools,
        // max_completion_tokens, seed. Undeclared refuses none.
        "request_params": ["tool_choice", "seed"],

        // `efforts` is shipped (F87). F112/S421: `echo` is
        // "reasoning_content" (default), "reasoning", "reasoning_details", or
        // "none".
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
          // override per session. S301 covers showing config-sourced values
          // read-only in the surface. There is no top-level `reasoning` root.
          "default_reasoning_effort": "medium",

          // Shipped F10 — tokens; user-only. Unset means unknown.
          "context_window": 200000,

          // PLANNED F12/S31 — explicit provider/model pricing wins over
          // models.dev inference (F118/S447).
          "pricing": { "input_per_mtok": 0.0, "output_per_mtok": 0.0 },

          // Shipped F102/S348 — how the prompt cache is fed: "prefix" (default),
          // "markers", or "none". The model's value overrides the endpoint's;
          // user-only. The rates are PLANNED F12/S31 and also win over inference.
          "caching": {
            "mode": "prefix"
            // "read_per_mtok": 0.0,
            // "write_per_mtok": 0.0
          }
        }
      }
    }
  },

  "budgets": { "system_prompt_warn_limit": 4000 },

  "bash": {
    "default_timeout_s": 120,
    "max_timeout_s": 3600,
    "inline_output_bytes": 16384,
    "inline_output_lines": 400,
    "env_strip": []
  },

  // F35/S303 — deny beats allow; `deny` is an alias for `off`.
  "sandbox": {
    "mode": "macos",
    "network": { "mode": "off", "allow": [], "deny": [] }
  },

  // PLANNED F101/S342/S443 — storage_limit accepts SI (KB/MB/GB/TB, powers of
  // 1000) and IEC (KiB/MiB/GiB/TiB, powers of 1024) size strings, case-insensitive
  // for the prefix (`"10mb"` and `"100KiB"` are valid). Bare byte numbers are
  // rejected. Proposed default: "32GiB".
  "session": {
    "worktree_root": "~/worktrees",
    "storage_limit": "32GiB"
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

    // PLANNED F114/S393/S430/S433 — each segment is an array.
    "components": {
      "titleline": { "left": [], "center": [], "right": [] },
      "statusline": { "left": [], "center": [], "right": [] }
    }
  },

  "logging": { "level": "info", "include_content": false },

  // `auto_title` ships (default true): the first message of a new session is
  // sent to the `model.summarizer` role (the default model when unset) for a
  // few-word title. PLANNED S443 — `storage_limit` is a size string such as
  // "32GiB"; it is rejected with a hint until the code that reads it ships.
  "session": { "auto_title": true },
  "telemetry": {
    "otlp": {
      "endpoint": "http://localhost:4317",
      "protocol": "grpc",
      "include_content": false
    }
  },

  // PLANNED plugin/built-in entries (top-level, user-only until project trust).
  "budgeting": { "limits": {}, "reminder": {} },
  "context": {},        // shipped: takes no settings, only `disabled`/`hook_timeout_s`
  "compaction": { "auto": false, "auto_threshold_percent": 80 }, // shipped (F11): and `hook_timeout_s`, default 120
  "hooks": { "handlers": [] },
  "context_files": {
    // Replaces the default list when set; paths are relative to the workspace root.
    "files": ["AGENTS.md", "CLAUDE.md", "GEMINI.md", "CONTEXT.md", ".github/copilot-instructions.md"],
    "read_nested": true,
    // Per-file read limits; the first reached applies. Tokens are bytes / 4.
    "max_context_read_tokens": 1500,
    "max_context_read_lines": 300,
    // Cursor-style *.mdc rules (S456) and Copilot-style *.instructions.md (S442).
    "rule_files": { "enabled": true, "directories": [".cursor/rules"] },
    "instruction_files": { "enabled": true, "directories": [".github/instructions"] }
  },

  // An external plugin uses host-owned command/args directly; no wrapper.
  "hello": { "command": "servo-plugin-hello", "args": [] }
}
```

Future domains, owned by existing roadmap slices, are:

- **Permissions** (`F38`): ordered command-centric `permissions.rules`
  (`{ command, decision: allow|ask|deny }`, no `tool` field). Rules never widen
  sandbox containment.
- **Providers and models** (`F12`/`F13`/`F87`/`F112`): explicit pricing and
  cache rates, and credential references. Reasoning defaults and
  `capabilities.reasoning.efforts` already ship (`F87`): they are user-only,
  never sniffed, and a model's declaration overrides the provider's even when
  empty. The rest of `capabilities` and the model `request` object ship with
  `F112`: a declaration is authoritative, else the models.dev catalog cache's
  fact for the model is read where it publishes one, else the default sends;
  Servo never probes the endpoint ([ADR-0028](../adr/0028-capabilities-are-declared-or-read-from-the-catalog.md)). `F118`/`S447` adds models.dev pricing as a fallback when
  no explicit pricing is configured, reusing the catalog fetch and cache that `S456` ships for context windows, with explicit values always winning, a local
  cache with refresh, and offline/failure behavior that never blocks a request.
- **Session** (`F101`): `session.worktree_root` and `session.storage_limit`. The
  storage limit grammar is a non-negative number followed by a case-insensitive
  unit: SI `KB`/`MB`/`GB`/`TB` (powers of 1000) or IEC `KiB`/`MiB`/`GiB`/`TiB`
  (powers of 1024), such as `"10mb"` or `"100KiB"`. Bare numbers are rejected; the
  proposed default is `"32GiB"`.
- **Plugins and built-ins** (`F33`/`F48`/`F53`/...): `budgeting.limits` (no limits
  means unbounded) and `budgeting.reminder`, `compaction.auto` (default `false`)
  with `compaction.auto_threshold_percent` (integer 1–100, default `80`, percentage
  of the resolved model's context window, used only when `auto` is true; both ship
  with `F11` and a value outside the range stops the build naming the key),
  `hooks.handlers`, `context_files.files`, `context_files.read_nested`,
  `context_files.max_context_read_tokens` / `context_files.max_context_read_lines`
  (integers of at least 1; the per-file read limits, defaults 1500 and 300),
  `context_files.rule_files`, and `context_files.instruction_files` (`F48`; unknown
  keys are refused, `directories` replaces its default list, each directory is
  scanned recursively, and a missing directory is not an error), and
  external plugins declared directly with `command` and `args` (`F53`/`S142`,
  rejected until the subprocess host exists).
- **TUI** (`F76`/`F114`/`F117`): dedicated `~/.servo/keybinds.json`, theme files in
  `~/.servo/themes/<theme_name>.json` selected by stem, `tui.transcript_verbosity`,
  and `tui.components.titleline`/`statusline` segments. `tui.submit_while_running`
  (`F92`) is user-only session behavior.
- **Writes:** config writers preserve JSONC and target user config, with one
  exception: the plugin settings writer (`servo_agent_core::edit_plugin_setting`, or
  `SessionManager::edit_plugin_setting` from a surface) may also write the trusted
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
  repository. Provider credentials are stored through the secrets plugin, never in config.
  `servo config set|unset` and `/config set|unset` (`F89`) edit one key through jsonc-parser's CST, so comments, trailing commas,
  key order, a byte-order mark, and the file mode survive; a key added to a
  one-line object lays that object and the objects around it out one property per
  line, missing blocks are created, and a removal keeps its block even when empty.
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
  or written. Each write reports when a running servo applies it, from one table
  (`core/src/config/apply.rs`): `after /reload` for what the reload refresher
  rebuilds (`providers`, `sandbox`, `bash`, `budgets`, `permissions`,
  `model.summarizer`/`model.decision`, plugin settings and hook timeouts),
  `next session` for what a session reads when it opens (`model.default`, `tui`
  presentation, `logging`, `telemetry.otlp.include_content`), and `restart` for
  what a process reads once (`telemetry` exporter settings, `trust`,
  `experimental`, and any key the table does not name). Plugin enable/disable writes only `<id>.disabled` in the
  user config: disable writes `"disabled": true`, enable removes that key, and every
  other key, comment, trailing comma, and formatting decision is left intact. The
  edit is a JSONC-aware targeted scan (not a parse-and-reserialize), writes through
  a temp file in the same directory and atomic rename (a symlinked config is written
  at its link's target, so the link survives), creates missing directories
  and files as `0700`/`0600`, preserves an existing file's mode, and leaves an
  absent file absent when enabling. Empty `SERVO_CONFIG` remains unset, matching
  config path rules. Refusals (unknown/required plugin, active frontend, a
  provider/executor in use, or the secret store a provider key in
  use is read from) happen before the file is touched, and
  the candidate plugin set is validated before writing.
- **Trust is not a config boolean.** Project trust (`F37`) records canonical project
  roots in `$SERVO_HOME/trust.json` via `servo trust status [--json] | grant | revoke`,
  or through the TUI's startup trust question. Config only adds the user-only `trust.deny_behavior`
  (`quit` default, `no_config`) that chooses what the TUI does after a decline;
  headless runs always refuse with the grant hint. See
  [ADR-0017](../adr/0017-project-trust-store.md).
