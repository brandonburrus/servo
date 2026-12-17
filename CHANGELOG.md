# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-17

### Added

- Keychain-backed built-in `secrets` plugin storing named values, including
  provider API keys, in the OS keychain. Values never enter config, session logs,
  or diagnostics; only a names-and-timestamps index is kept at
  `~/.servo/secrets-index.json`.
- `servo secret ls|set|get|rm` command for managing stored entries. Values are
  read from stdin and only `get` prints them; `ls` shows names and last-updated
  times, and `--json` emits one object per line. Under `SERVO_BASH=1` the command
  is hidden from help and refused.
- Model-boundary redaction for common credential formats and stored values of at
  least eight characters. The `secrets` plugin contributes a redactor and
  redaction hooks, and the host also enforces redaction on bash output, user
  messages, model requests, streamed replies, prompts, tool metadata and errors,
  and child spawn specs. Matches are replaced with `[redacted]` with a
  `[redacted N secret(s)]` notice on affected text.
- Provider key source `api_key_secret` for a logical keychain secret, plus the
  default keychain secret `provider/<name>` when neither key source is set.
- `secrets.disabled: true` user config to remove keychain storage and lookup,
  `servo secret`, and redaction together.
- Published `servo-agent-plugin-secrets` crate.
- Plugin SDK additions: `SecretStore` and `Redactor` contributions, a shared
  `SecretValue`, and a secret-specific error variant.
- Secrets documentation: a concept page, secrets plugin reference, and
  `servo secret` command reference. README adds install instructions, first-time
  config setup, and design philosophy.

### Changed

- Providers name one key source. Setting both `api_key_env` and `api_key_secret`
  is an error, and no config key accepts a raw credential.
- `SERVO_API_KEY_ENV` overrides either key source for a run and still names an
  environment variable.
- Key sources resolve at startup: a missing variable or secret, or a disabled
  `secrets` plugin, fails before the first request.

### Fixed

- Docs site page transitions no longer flash white; navigation preserves theme
  and search and respects reduced motion.

## [0.1.0] - 2026-12-15

### Added

- One model-facing `bash` tool. Commands are discovered through a generated
  command index and invoked as files on the session's `PATH`.
- Canonical Servo-owned transcript, encoded deterministically by providers for
  an OpenAI-compatible Chat Completions endpoint.
- Fixed agent loop with streamed replies, tool calls, cancellation, and
  per-session budgets for system-prompt size.
- Structured event log: committed events are appended to `events.jsonl`, one
  record at a time, and folded into a session snapshot.
- Interactive terminal interface with a transcript, streaming replies, tool
  output, input history, completion, and `/new`, `/resume`, `/model`, `/help`,
  and `/quit` slash commands.
- `servo run` for headless use: task from arguments or stdin, final answer on
  stdout, progress on stderr, `--json` event stream, `--bash-verbosity`
  verbosity, and stable exit codes.
- `servo session` for listing, resuming, and inspecting sessions, including
  system prompt inspection and stored request/response verification.
- Strict JSONC configuration with user, project, environment, and CLI layers;
  provider definitions with `base_url`, `api_key_env`, extra headers, and extra
  request body merged into every call; and explicit user-only keys rejected in
  project configuration with a hint naming the file to change.
- Opt-in OpenTelemetry export, local rotating logs, and `SERVO_THEME` light
  palette support.
- Built-in `core`, `headless`, and `tui` plugins.
- Plugin API with commands, hooks, prompt contributions, frontends, and slash
  commands. Providers and executors are compiled-in seams, not registry
  contributions.
- `servo plugin ls` listing linked plugins in load order with their
  contributions.
- `servo-agent-sdk` (MIT) for embedding the loop and building plugins.

[Unreleased]: https://github.com/brandonburrus/servo/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/brandonburrus/servo/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/brandonburrus/servo/releases/tag/v0.1.0
