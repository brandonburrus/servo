---
type: Architecture Decision Record
title: "ADR-0017: Project trust is a versioned user store keyed by canonical project root"
description: Trust decisions live in ~/.servo/trust.json, are granted by the user through the CLI or TUI, and let a trusted project set plugin entries while security-owned keys stay user-only.
tags: [spec, adr, config]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-17T00:00:00Z" }
---

# ADR-0017: Project trust is a versioned user store keyed by canonical project root

**Status**: Accepted, amended by [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md)
**Amended by**: [ADR-0040](0040-user-hooks-and-mcp-elicitation.md) · [ADR-0072](0072-linked-worktrees-inherit-trust.md) · [ADR-0093](0093-a-run-can-be-trusted-without-saving-it.md) · [ADR-0097](0097-draw-before-trust.md)

## Context

[ADR-0011](0011-config-shape-and-trust.md) made `.servo.json` project-safe and
deferred plugin registration to the project trust contract (`F37`), explicitly
ruling out a trust boolean in config. A project needs a way to opt into plugin
entries, and the decision must be made by the person at the machine rather than
the repository being opened.

## Decision

### Identity and store

A project's trust identity is its canonical local root: the working directory
with symlinks resolved, then the nearest ancestor containing a `.git` file or
directory, or the canonical directory itself outside a repository. Clones and
worktrees are separate projects; symlink aliases share one decision. A path
that is invalid UTF-8 fails closed.

Trust state is the only content of `$SERVO_HOME/trust.json` (falling back to
`~/.servo/trust.json`), never config. The file is JSON with `version: 1` and a
sorted `trusted_roots` array of absolute canonical roots. Writes are atomic via
a temporary file and rename, take an exclusive lock, and create the file
owner-only (`0600` on Unix). A missing store trusts nothing. A corrupt file,
unknown version, relative root, or unreadable store is an error only when trust
is consulted: for a headless project whose config sets a trust-gated key, or
when the TUI asks its startup trust question.

### Gating

A project layer sets trust-gated keys when it contains a non-core top-level
plugin/built-in entry. Without a grant, `servo run` and other headless surfaces
refuse to start with an error naming the root and keys and a hint to run
`servo trust grant` in that root. Bare `servo` asks once in the TUI itself:
before opening a session, a question box replaces the prompt field and offers
`Trust` and `Decline`. It asks for any untrusted project workspace (a repository
or a directory with project config), even when the config sets no gated keys.
Accepting records the root, reloads the project's plugins and model catalogue
under trust, and opens the session. Declining follows `trust.deny_behavior`:
`quit` (default) exits without starting a session, and `no_config` starts with
every layer of the untrusted project's config skipped and a visible notice
naming all of its keys. A child session started from a surface that skipped
project config inherits that policy rather than asking again.

Trusting a project permits its plugin settings blocks, but security-owned keys
remain rejected in project config whether or not the project is trusted:
provider `base_url`, `api_key_env`, `api_key_secret`, `api`, `headers`, and
`capabilities`, model profile `capabilities` and `default_reasoning_effort`,
host-owned `sandbox.disabled` and `sandbox.hook_timeout_s`, `telemetry` and
`logging` keys, `bash.env_strip`, `tui.disabled`, `tui.hook_timeout_s`,
`tui.submit_while_running`, `experimental`, every `trust` key, and plugin
`disabled`/`hook_timeout_s`. A project `sandbox` block (`mode` and `network`)
is shape-checked and may only narrow the user's effective policy; see the
config tech spec. External subprocess plugin
`command`/`args` stay rejected until the subprocess host ships.

`trust.deny_behavior` is a user-only config key accepting `quit` or `no_config`;
project layers reject it even when trusted. It changes only the TUI decline
behavior; headless surfaces always refuse with the grant hint.

### Command and agent access

`servo trust [status [--json] | grant | revoke]` inspects and changes trust for
the current project root, defaulting to status. Its output is human text except
`--json`, which prints `{"root": "<canonical root>", "trusted": <bool>}`.
Because granting trust is a user decision, `servo trust` is hidden from agent
help and refused under `SERVO_BASH`. `SERVO_BASH` remains an implicit guardrail,
and the real boundary is file ownership of the trust store.

## Alternatives Considered

- **A `trust` boolean in `.servo.json`:** rejected because the repository would
  be granting itself trust.
- **Trusting by working directory only:** breaks when a subdirectory or symlink
  is used, so trust follows the canonical repository root.
- **Trusting by remote URL or commit:** a project can be opened offline or
  without a remote, and a decision is about the local path the user inspected.
- **Embedding trust in `config.json`:** trust is mutable state with concurrent
  writers and versioning needs, separate from hand-edited configuration.
