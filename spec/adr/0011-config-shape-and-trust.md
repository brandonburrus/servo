---
type: Architecture Decision Record
title: "ADR-0011: JSONC config with model roles, top-level plugin entries, and project trust boundaries"
description: Layered JSONC config, role-based model selection, dedicated keybind and theme files, top-level plugin entries, user-only security keys, and command-centric planned permissions.
tags: [spec, adr, config]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }
---

# ADR-0011: JSONC config with model roles, top-level plugin entries, and project trust boundaries

**Status**: Accepted, amended by [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)
**Date**: 2026-12-13
**Deciders**: @brandonburrus
**Amended by**: [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0054](0054-command-permissions.md) · [ADR-0063](0063-provider-apis-and-thinking.md) · [ADR-0061](0061-storage-is-trimmed-before-sessions.md) · [ADR-0117](0117-experimental-mirrors-the-config.md) · [ADR-0126](0126-shared-user-config.md)

## Context

Before the first public release, the configuration shape needs to be stable enough
that future slices add keys rather than move them. The existing shape mixed config
with the model backend: `model` was a single string, prompt budgeting was an
overloaded `prompt` root, TUI command rendering was `tui.commands`, plugin
settings nested under a `plugin` wrapper, and keybinds/theme selection were
flattened into config despite being distinct user surfaces. JSON was strict
enough to make a hand-edited config file uncomfortable, while future domains
(permissions, session storage, per-model profiles, pricing, capabilities) had no
reserved roots and risked colliding with plugin ids.

A cloned repository must also not be able to redirect endpoints, register code,
or weaken sandboxing through its `.servo.json`. And because `bash` is the only
model-facing tool, a permission model that mimics per-tool approval lists would
be a false abstraction.

## Decision

### Layered JSONC stays

Config layers from user (`~/.servo/config.json`, overridden by `SERVO_CONFIG`
and `SERVO_HOME`), project `.servo.json` files from the git root to the cwd,
environment (`SERVO_MODEL`, `SERVO_BASE_URL`, `SERVO_API_KEY_ENV`), then CLI
flags. Files are parsed as JSONC: comments and trailing commas are allowed; other
JSON5 extensions are syntax errors naming the file and line/column. Objects merge
key by key, scalars and arrays replace, and provenance follows winning leaves so
errors and writes name the file that supplied a value. Wire payloads, session
records, and plugin payloads stay strict JSON.

### Model roles

`model` is an object of `{ default, summarizer, decision }`. `default` is required
after environment and flag precedence; `summarizer` and `decision` are optional and
fall back to the resolved default. Every explicitly configured role resolves and
validates its provider and credentials. `SERVO_MODEL` and `-m/--model` override
only the default role.

### Prompt budget and TUI naming

`prompt.soft_budget_tokens` becomes `budgets.system_prompt_warn_limit` with a
default of `4000`. It is a diagnostic warning threshold; it does not trim the
prompt. `tui.commands` becomes `tui.bash_verbosity` (`description`, `command`,
`output`, default `command`). `tui.transcript_verbosity` is `full` or
`condensed` (default). Planned `tui.components.titleline`/`statusline` stay
rejected with hints until their slices ship.

### Dedicated user files

Keybinds live in `$SERVO_HOME/keybinds.json` (or `~/.servo/keybinds.json`). Themes
live in `$SERVO_HOME/themes/<theme_name>.json` (or `~/.servo/themes/<theme_name>.json`),
and top-level `theme` is the file stem. Config never carries an arbitrary path to
either file, and neither has a project-level override.

### Top-level plugin entries and safe project config

Plugins and built-ins are top-level entries keyed by id, with no `plugin`/`plugins`
wrapper and no `external` marker. Core reserves and strips `disabled` and
`hook_timeout_s` before a plugin sees its settings; external entries will use
host-owned `command` and `args` directly, and are rejected with a hint naming
`F53`/`S142` until the subprocess host exists. Plugin ids colliding with current,
planned, or legacy core roots are rejected, preserving the documented `tui` shared
root exception.

Project config may not set any plugin/built-in block, `experimental`, endpoint
credentials/URLs/headers, sandbox, telemetry, logging, `bash.env_strip`, or
`tui.submit_while_running`. A project's `providers.*.extra_body` is trust-gated:
a trusted project may set it, and an untrusted project's value is refused or
skipped. Plugin registration waits for the project trust
contract (`F37`), which is not a config boolean. TUI rendering preferences
(`tui.bash_verbosity`, `tui.transcript_verbosity`, future components), model roles,
budgets, and bash limits remain project-settable. Secret values never live in
config; config stores credential references only.

### Future domains reserved now, rejected until shipped

Future core roots `permissions` and `session` are reserved now to prevent
plugin-id collisions. Every future key stays rejected with a hint naming its
owning roadmap slice until the code that reads it ships:

- **Permissions** are user-only, command-centric `permissions.rules`, ordered
  first-match `{ command, decision }` with no `tool` field because `bash` is the
  only model-facing tool. Rules never widen sandbox containment.
- **Session** has `worktree_root` and `storage_limit`. Storage limits accept SI
  (`KB`/`MB`/`GB`/`TB`, powers of 1000) and IEC (`KiB`/`MiB`/`GiB`/`TiB`, powers
  of 1024) size strings, case-insensitive in the prefix (`"10mb"`, `"100KiB"`),
  rejecting bare byte numbers.
- **Providers and models** gain exact model profiles with
  `default_reasoning_effort` under the model (no top-level `reasoning` root),
  capabilities, and explicit pricing/caching. Explicit declarations are
  authoritative; unconfigured endpoint capabilities are sniffed once per endpoint
  and recorded rather than re-guessed per reply. Explicit pricing wins;
  `F118`/`S447` infers a price from the cached models.dev catalog when none is
  stated, offline-tolerantly. Explicit pricing shipped with `F12`/`S31`
  ([ADR-0029](0029-publish-the-budgeting-plugin.md)), `caching.mode` with
  `F102`, and the cache rates `caching.read_per_mtok` and `caching.write_per_mtok`
  with `F118`/`S468`, user-only like `pricing`.
- **Sandbox network** is `{ mode, allow, deny }`, deny wins (implemented in `F35`; see [ADR-0015](0015-macos-containment-policy-and-egress.md)). A project `sandbox` block may narrow the effective policy but never widen it.

### Writes and trust

Config writers preserve JSONC and target only user config, never project files.
Provider credentials are written through the secrets plugin, not config. Trust is
its own contract, not a config key.

## Alternatives Considered

### Keep strict JSON and a flat plugin wrapper
- **Pros**: No new parser, no shape migration.
- **Cons**: Comments and trailing commas are expected in hand-edited config; a
  flat wrapper makes plugin ids look like core settings and blocks future
  top-level naming.
- **Why rejected**: The migration is cheapest before the first public release.

### Allow project files to configure plugins or sandbox
- **Pros**: Repository-level setup is convenient.
- **Cons**: A cloned repository could register code or weaken containment without
  an explicit trust boundary.
- **Why rejected**: Security boundaries belong behind the trust contract, not in
  a config key.

### Keep top-level `reasoning.effort` and a single `model` string
- **Pros**: Fewer keys.
- **Cons**: Reasoning defaults differ by model; a single model cannot express
  summarizer/decision roles.
- **Why rejected**: Per-model profiles and named roles match the actual calls the
  harness makes.
