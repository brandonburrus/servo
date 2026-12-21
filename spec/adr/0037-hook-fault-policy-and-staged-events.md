---
type: Architecture Decision Record
title: "ADR-0037: Hooks stage changes on a scratch copy, and gating points fail closed"
description: Hooks commit event changes only on a valid answer; gating points default to fail-closed enforcement while observers and bookkeeping default to fail-open per-hook disabling; each plugin reports its first fault once per session.
tags: [spec, adr, hooks, plugins, sessions]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T09:09:13Z" }
---

# ADR-0037: Hooks stage changes on a scratch copy, and gating points fail closed

**Status**: Accepted
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amends**: [ADR-0003](0003-fixed-loop-drivable-sessions.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md) · [ADR-0034](0034-checkpoints-plugin.md)

## Context

[ADR-0003](0003-fixed-loop-drivable-sessions.md) introduced hooks as the only
way plugins influence the fixed loop. Its follow-ups called for hook fault
isolation. The implementation that followed gave a hook a mutable `&mut event`
and, when a hook returned an error, panicked, or ran past its timeout, turned
off every hook owned by that plugin for the rest of the session while the loop
continued as if it returned `Continue`.

That has two failures:

- **Enforcement disappears silently.** A hook that gates an action, such as
  budgeting's `TurnStart`/`ModelRequest` caps or a future `ToolBefore` permission
  deny, stops enforcing after one timeout or panic. The session runs unbounded
  or unguarded.
- **Partial mutations leak.** A hook that mutates the event and then faults
  leaves those changes in place, even though its answer was never honoured. A
  timed-out or cancelled hook can leave a half-written request or tool call.

Turning off a whole plugin is also broader than needed: one failing bookkeeping
or observer hook disables the plugin's independent hooks and commands.

## Decision

### Staged changes

Every hook receives a scratch copy of the event. Mutable payloads are cloned;
read-only fields stay borrowed. A hook's changes are committed to the real
event only when it returns a valid answer: `Continue`, `Stop` where the point
allows stopping, or `Deny` at `ToolBefore`. An error, panic, timeout, invalid
answer, or cancellation discards the scratch copy.

### Fault policies

`Hook::fault_policy()` declares what a fault means. `FaultPolicy` has two
values, and `HookPoint` determines the default:

- **Gating points fail closed.** `TurnStart`, `UserMessage`, `ModelRequest`,
  and `ToolBefore` default to `FailClosed`. A faulting hook stays active and the
  point returns `Stop` (at `TurnStart`, `UserMessage`, `ModelRequest`) or `Deny`
  (at `ToolBefore`) with reason `the hook faulted: <message>`. A fail-closed hook
  at a point that has no stop or deny verdict stays active, drops its scratch
  changes, and lets the action continue, so a redactor at another point cannot
  silently stop enforcing.
- **Observer and bookkeeping points fail open.** `SessionStart`, `SessionEnd`,
  `ModelResponse`, and `ToolAfter` default to `FailOpen`. A faulting hook is
  turned off for the rest of the session, by plugin, point, and registration
  ordinal, while its plugin's other hooks and every other plugin stay active.

Plugins whose gating-point hook only observes or records state override the
default to `FailOpen`: compaction's automatic compaction, context-files'
resync and tracking hooks, and checkpoints' reset, prompt, and before hooks.
`RedactionHook` overrides every point to `FailClosed` because a redactor that
cannot run must not let unredacted output reach the model.

Cancellation is not a fault. A hook cancelled with its turn emits no
`plugin.error`, commits nothing, and returns `Continue`; the caller's own
cancellation check decides what the turn does.

### Reporting and state

Each plugin records its first fault per session as one `plugin.error` event,
with the hook point and fault message (error, panic, timeout, or invalid
answer). Later faults from that plugin do not emit
another event. Hook disabling and the set of plugins that already reported are
session state keyed to the hook registration, so `/reload` preserves them: a
plugin removed and re-added in the same session does not silently revive a
fail-open hook or emit a second first-fault warning.

`HookFaults::is_off(plugin)` reports a plugin off when the plugin is wholly off
or any of its fail-open hooks is off. `SessionHandle::hooks_active(plugin)` is
strict: it is true only when every hook the plugin registered is active, and
false when the plugin is off or any hook is off. Commands that depend on all of
a plugin's hooks, such as `/undo` with checkpoints, ask `hooks_active` and refuse
when it is false.

Headless frontends now report faults. The CLI and TUI print a warning naming the
plugin, the hook point, and the fault message:
`plugin <name> failed at <point>: <message>`. Under `-q` or `--json` the warning
stays on stderr (JSON keeps stdout clean).

## Consequences

- A gating hook cannot be removed by its own fault, so budgets, redaction, and
  future command gates fail closed.
- A faulting observer does not disable unrelated hooks of its plugin, and a
  plugin's commands can distinguish full hook availability from partial state.
- `Hook` gains `fault_policy()` with a default; plugins with gating-point
  observers override it. Plugins no longer need to worry about partial event
  mutation because staged changes are committed only on a valid answer.
- Faults are visible in headless runs as well as the TUI, with one warning per
  plugin per session.
- Hook faults, disabled hooks, and the set of plugins that already reported a
  fault stay with the session across `/reload` with the rebuilt hook chain.

## Related

- [ADR-0003](0003-fixed-loop-drivable-sessions.md): fixed loop and hooks.
- [ADR-0029](0029-publish-the-budgeting-plugin.md): budgeting caps.
- [ADR-0034](0034-checkpoints-plugin.md): checkpoints hooks and `/undo`.
