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

Config is JSON, layered farthest to nearest, and four of those layers may not come from a project file at all — a cloned repository must not be able to redirect a key or weaken a sandbox.

## Configuration

Config is JSON, loaded in layers. Each layer overrides the ones before it:

| Order | Source | Notes |
|---|---|---|
| 1 (lowest) | User config: `~/.servo/config.json` | `SERVO_CONFIG` replaces this path; `SERVO_HOME` replaces `~/.servo` |
| 2 | Project config: every `.servo.json` from the git repository root down to the cwd | Nearer files override farther ones. Outside a git repository, only the cwd is checked. A resumed session layers from the session's own `cwd`, not from wherever the resume was typed, so a resume runs with the configuration the workspace had. The surface a resume starts is chosen from those same layers, so they are read from the session's workspace before the surface is built: resuming project A from project B starts A's frontend, not B's. |
| 3 | Environment: `SERVO_MODEL`, `SERVO_BASE_URL`, `SERVO_API_KEY_ENV` | See environment overrides below |
| 4 (highest) | CLI flags: `-m/--model` | Same syntax as `model` |

```json
{
  "model": "openai/gpt-5",
  "providers": {
    "openai": {
      "api": "chat-completions",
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
  "prompt": { "soft_budget_tokens": 2000 },
  "tui": { "commands": "command" },
  "bash": {
    "default_timeout_s": 120,
    "max_timeout_s": 3600,
    "inline_output_bytes": 16384,
    "inline_output_lines": 400,
    "env_strip": []
  },
  "plugin": {
    "tui": { "disabled": true }
  }
}
```

This example loads as written against the current build. Keys that are specified
but rejected today are shown separately, because they fail loudly instead of being
ignored:

```json
{
  "providers": {
    "openai": {
      "pricing": { "input_per_mtok": 0.0, "output_per_mtok": 0.0 }
    }
  },
  "plugin": {
    "jobs": { "max_log_bytes": 52428800 }
  }
}
```

`providers.<name>.pricing` arrives with the budgeting plugin (`F12`). Until then the
schema refuses it, with a message saying the key is read in a later milestone, so a
config written against it fails loudly rather than silently losing a setting.
`plugin.jobs` is different: the schema accepts it, because a plugin validates its own
keys, but this build installs no jobs plugin, so loading refuses the block with an
error saying no plugin in this build is named `jobs`. The setting arrives with
background jobs (`F33`).

- **Providers are named endpoints.** `providers.<name>` holds:
  - `base_url` and a key source: where requests go and where the key comes from. `api_key_env` names an environment variable. `api_key_secret` names a logical secret in the `secrets` plugin's OS keychain store, normally `provider/<name>`; setting both `api_key_env` and `api_key_secret` on one provider is an error because the source is ambiguous. `SERVO_API_KEY_ENV` overrides either source for the resolved provider.
  - `api`: the `Provider` implementation that encodes for that endpoint. It defaults to `chat-completions`, the only one in core, which is the OpenAI-compatible Chat Completions wire format.
  - `extra_body`: merged into every request body (for example, reasoning params).
  - `headers`: extra request headers, sent on every request to that endpoint. For gateways that route or cache on one, such as OpenCode's `x-opencode-session`, or for a client-specific `user-agent`. Header names are case-insensitive and stored lowercased. The encoder's own headers (`authorization`, `content-type`, `accept`), and the framing headers it must control (`host`, `content-length`, `connection`, `transfer-encoding`), cannot be replaced: setting one is an error at load rather than a duplicate on the wire.
  - `pricing`: reserved for cost display and evals; this build rejects it with the other later-milestone keys (`F12`), so the benchmark prices tokens from its own fixed table.

  Two names can share an `api`. For example, `openai` and `github` both speak `chat-completions`. Servo ships no built-in provider definitions; plugins may contribute them later. Until then, every provider is defined in config or environment.
- **Model resolution.** `model` is `<provider>/<model-id>` or a bare `<model-id>`:
  - With a prefix, the text before the first `/` must name a defined provider. Everything after it is the model id sent on the wire, so `openrouter/meta-llama/llama-4` sends `meta-llama/llama-4` to `openrouter`. An unknown prefix is an error listing the defined provider names.
  - A bare id is matched against a family table in core: `gpt-*`, `o<digit>*`, `codex-*` → `openai`; `claude-*`, `sonnet-*`, `opus-*`, `haiku-*` → `anthropic`; `gemini-*` → `google`. The inferred name must be a defined provider. No match, or no such provider, is an error whose hint suggests the `<provider>/<model-id>` form.
  - The resolved provider name and model id are recorded in `meta.json` and in each `model.request` event.
- **Environment overrides.**
  - `SERVO_MODEL` overrides `model`.
  - `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` override the resolved provider's `base_url` and `api_key_env`.
  - If the resolved provider is not defined in any file, these variables define it. Setting `SERVO_MODEL`, `SERVO_BASE_URL`, and `SERVO_API_KEY_ENV` is therefore enough to run with no config file.
- **Merge:** objects merge key by key; scalars and arrays replace.
- `sandbox.mode` defaults to `none`. An absent `telemetry.otlp` disables tracing
  and exports nothing.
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
- **Required, no defaults:** `model` and the resolved provider's `base_url`, plus a usable key. With `api_key_env`, the named variable must be set and non-empty. Without `api_key_env`, the provider reads `api_key_secret` when set or the default logical secret `provider/<name>` from the `secrets` plugin; the key is resolved at startup, so a missing secret or disabled/missing plugin fails before the first request with an error that names the secret and the plugin. Logical names are 1-200 characters from letters, digits, `.`, `_`, `/`, and `-`; the keychain account adds the `servo-agent/` prefix (`servo-agent/provider/openai`), and `servo secret` hides that prefix. Keychain values are stored per user and never written to config, a session log, or diagnostics.
- **User-only keys:** a project `.servo.json` may not set:
  - `providers.*.base_url`, `providers.*.api_key_env`, `providers.*.api_key_secret`, `providers.*.api`, or `providers.*.headers`
  - anything under `sandbox`
  - `plugin.*.disabled`
  - `bash.env_strip`
  - anything under `telemetry`

  A cloned repository could otherwise send the API key or transcripts elsewhere, or weaken sandboxing. Setting one is an error naming the file and key, and these keys come only from user config, environment, or flags. A project may set `model`, including a provider prefix, because it can only choose among endpoints the user defined.
- **`tui` is the terminal surface's own preferences.** `tui.commands` is
  `description`, `command` (the default) or `output`, and says how much of a tool
  block the surface draws: what the agent said it was doing, the command it ran, or
  the output too. A failure shows its output at every level. The level is read by
  the `servo run` stream and the `tui` plugin alike, so one setting keeps the two
  surfaces in agreement, and `servo run --commands LEVEL` overrides it for one
  run without touching the setting; an unreadable value is an error naming the
  three levels rather than quietly falling back. `tui.components.*` — the six
  `title_left|title_center|title_right|status_left|status_center|status_right` keys
  that assign what each row segment shows — is **not yet available**: the rows are
  drawn at their defaults and the schema rejects the block until the rows are
  built to read it.
- **Disabled secrets plugin:** with `plugin.secrets.disabled: true`, or a build without the `secrets` plugin, there is no keychain storage or retrieval, no default or `api_key_secret` provider key resolution (startup fails with an error naming the plugin when a provider needs it), no `servo secret` operations (the command reports the disabled plugin), and no redaction hooks. Telemetry's credential sanitizer remains independent and still applies to traces.
- Unknown keys are errors. Inside `plugin.<id>`, core reserves `disabled` and `hook_timeout_s` and the plugin validates the rest. A `plugin.<id>` for a plugin that isn't compiled in is an error, so a typo can't silently leave a plugin enabled. Planned keys such as `pricing` are rejected with a hint until the code that reads them ships.
- **Errors are actionable:** each names the source (file path, environment variable, or flag), the key path, and the fix, in the standard shape:

```text
error: /repo/.servo.json sets providers.openai.base_url, which only user config may set
hint: move it to ~/.servo/config.json or set SERVO_BASE_URL
```
