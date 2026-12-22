---
type: Architecture Decision Record
title: "ADR-0039: Credentials load lazily, and plugins contribute live statuses instead of surfaces special-casing the keychain"
description: "Starting a session never reads a keychain secret or requires a credential, the keychain wait state is process-wide, and a generic StatusContribution contract lets any plugin report what it is waiting on; the TUI renders the first non-empty plugin status ahead of owner questions."
tags: [spec, adr, plugin, secrets, tui, frontends]
status: stable
generated: { by: "copilot-cli/1.0.126", at: "2026-12-21T00:00:00Z" }
---

# ADR-0039: Credentials load lazily, and plugins contribute live statuses instead of surfaces special-casing the keychain

**Status**: Accepted
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Relates to**: [ADR-0013](0013-publish-the-secrets-plugin.md), [ADR-0035](0035-owner-questions.md)

## Context

Servo read provider keys and MCP credentials while assembling plugins at
startup. On macOS that opens the OS keychain and requires the person to unlock
it before the session opens, even when no operation needs a secret. The owner
set a hard rule: startup must never ask for a keychain unlock unless it is
absolutely necessary.

Even after access became lazy, the person still needs to know when something is
blocked on the keychain. The TUI originally hardcoded a keychain indicator and
received a Boolean from `SecretStore::waiting_for_user()`. Two problems
followed: a surface that reloads plugins built a fresh store and polled a
different wait counter than the operations used, leaving the status stuck on
`Working`; and the TUI linked or consumed a secrets-specific signal while no
other plugin could say it was waiting on anything.

## Decision

### Lazy credentials and a process-wide wait signal

Provider credentials and MCP credentials are resolved only when a model request
or MCP connection needs them. Plugin assembly and startup config validation read
no keychain secret and require no configured credential environment variable: a
present environment credential value only seeds redaction and withheld names,
and an unset or empty variable fails on first use. A model switch validates the
config, dialect factory, and reasoning effort without resolving credentials. The
first request awaits `Provider::prepare` cancellably on a blocking task before
the turn records its user message or redaction snapshots and before the title
generator encodes; successful resolution is cached, failures stay retryable and
become a redacted `model.error` in the first round with no request sent.
Redaction boundaries share a linked family across reloads and child sessions,
so a credential resolved or withheld after a reload or child handle was created
is still scrubbed by diagnostics, telemetry, logging, and descendants.
`SecretStore::waiting_for_user()` remains a cheap in-process signal that never
touches a backend, and the macOS keychain store's wait state is process-wide so
every store instance, including one built by a reload, reports the same blocked
operations.

### Generic live status contributions

Plugins register a `StatusContribution` through `Registry::status`:

```rust
pub trait StatusContribution: Send + Sync {
    fn id(&self) -> &'static str;
    fn status(&self) -> Option<String>;
}
```

Polling is cheap, in-process, side-effect free, and never touches the keychain,
network, prompt, or files. A status returns one short sentence or `None`; the
first non-empty status in plugin-priority ascending then registration order
wins. A status id has command-name shape and is unique within its plugin, while
two plugins may reuse an id. Hosts sort registered statuses before handing
`Vec<Arc<dyn StatusContribution>>` to frontends: `Frontend::install_statuses`
before `run`, `FrontendServices::replace_statuses` and `ReloadReport::statuses`
on reload, `StartupAnswer::statuses` after the startup question, and
`SessionSurfaces::statuses` on session switch. `servo plugin ls` lists statuses as `id@priority` and `--json`
as `{id, priority}`.

A frontend shows the first non-empty plugin status ahead of an owner question
and the built-in turn status. The TUI draws an accent spinner and dim one-line
label above the prompt, sanitizes it to its first trimmed line without control
characters, hides every duration timer while it shows, and keeps its spinner
ticking on an idle surface. The `secrets` plugin contributes a `keychain`
status that reports `Waiting for OS Keychain...` while its store is blocked.
The TUI depends only on the SDK and has no secrets-specific indicator.

## Alternatives Considered

### Option A: Keep the TUI's hardcoded keychain indicator

- **Description:** Share the wait flag process-wide and leave the special case in
  the TUI.
- **Pros:** Smallest change; the keychain indicator already matched the desired
  look.
- **Cons:** Every future waiting plugin would need another hardcoded signal and
  a TUI or core change; frontends that do not know `secrets` cannot show it; the
  TUI must know the wording, precedence, and timer rules for every case.
- **Why rejected:** The owner asked that plugins be able to register their own
  statuses as part of this fix.

### Option B: Expose a generic "waiting" Boolean from each plugin

- **Description:** Keep one surface-owned waiting line and let plugins report a
  Boolean instead of a status label.
- **Pros:** Avoids plugin-authored copy and sanitization concerns.
- **Cons:** The surface must own and hardcode every label, so a plugin cannot
  name its own operation; multiple waiting plugins cannot distinguish
  themselves; it couples the frontend to every feature that blocks.
- **Why rejected:** It still hides plugin-specific meaning behind frontend
  branches and does not give plugins a status contract.

### Option C (Chosen): Lazy credentials plus generic `StatusContribution`

- **Description:** Resolve secrets on demand, create one shared keychain wait
  signal, and let any plugin register a polled status; migrate the keychain
  indicator onto it.
- **Pros:** Startup never prompts; statuses are plugin-owned, ordered, and
  listed with other contributions; reload and session switch carry the live
  statuses; the TUI has no secrets dependency; future plugins get the same
  indicator by registering one tiny type.
- **Cons:** Adds one SDK trait and plumbing through startup, reload, and
  session switch; frontend rendering must sanitize plugin copy; status polling
  runs on every draw, so a slow status could stall the UI.

## Evaluation Criteria

| Criterion | Weight | Option A | Option B | Option C (Chosen) |
|---|---|---|---|---|
| Startup does not unlock the keychain | H | Satisfies | Satisfies | Satisfies |
| Any plugin can report its own wait | H | Fails | Partial | Satisfies |
| Frontend independence from secrets | M | Fails | Partial | Satisfies |
| Reload and session-switch correctness | H | Satisfies | Satisfies | Satisfies |
| Simplicity and API surface | M | Best | Good | Acceptable |

## Consequences

### Positive

- Sessions start without a keychain prompt unless the first operation needs a
  secret.
- The keychain indicator cannot disagree with the store a reload built.
- Plugins own their status wording and can introduce a live waiting line
  without changing the TUI, and `servo plugin ls` exposes what they contribute.
- Precedence is explicit: plugin status, then an owner question, then the turn's
  own activity.

### Negative

- The SDK and host gain a status registry and plumbing across startup, reload,
  and session switch.
- Frontends must sanitize labels and avoid assuming a fixed wording.
- A blocking or expensive `status()` implementation would slow every frame on a
  surface that polls it.

### Neutral

- `SecretStore::waiting_for_user()` stays as a wait signal, while the keychain
  store additionally uses the generic status contract.
- Cross-plugin duplicate status ids are allowed because ordering, not a global
  namespace, selects the winner.

## Risks

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| A plugin's `status()` blocks or does slow I/O | L | H | Contract forbids I/O and prompting; implementations read in-process atomics only; review new statuses against the contract. |
| A plugin prints control characters or multiple lines | M | L | Frontends sanitize to the first trimmed line and strip control characters. |
| A reload or session switch leaves a stale status list | M | M | Startup answer, reload report, services replacement, and manager lookup all carry the ordered statuses; tests cover refresh and switch. |
| An eager secret read creeps back into startup | L | H | Startup tests and lazy-construction tests; the rule is recorded here and in the plugin spec. |

## Revisit When

- A credential source can be checked for validity without reading its value, so
  startup can reject an unusable credential without touching the store.

- A plugin needs a status with interactive controls or more than one line.
- Status polling on a frontend's draw path causes visible latency with several
  plugins installed.
- Another backend needs a different wait mechanism that the process-wide atomic
  cannot represent, such as cross-process coordination.
- A frontend needs status priority or wording to vary per surface rather than
  being owned by the plugin and its priority.

## Related

- [Plugin system](../tech/plugin-system.md)
- [Surfaces](../tech/surfaces.md)
- [ADR-0013](0013-publish-the-secrets-plugin.md)
- [ADR-0035](0035-owner-questions.md)
