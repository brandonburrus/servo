---
type: Architecture Decision Record
title: "ADR-0143: auto is the default permission mode, and a small model reviews when nobody chose one"
description: A model checks commands unless the owner says otherwise. Setup asks which one, and Servo asks the owner itself when none can.
tags: [spec, adr, permissions, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0143: `auto` is the default permission mode, and a small model reviews when nobody chose one

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0054](0054-command-permissions.md) · [ADR-0064](0064-auto-refuses-first.md)

## Context

The default mode was `all`: every command runs, with only the sandbox around it. `auto` waited for a measurement of how many harmful
commands a reviewer lets through (`F133`). Until then each new owner started with no check, and Linux has no sandbox either.
The owner decided to change the default now, before the measurement, and to let people choose the reviewer in setup.

## Decision

1. **`auto` is the mode where nobody set one**, on every surface and system: the terminal, `servo run`, `servo acp`, and `servo rpc`.
2. **Setup asks who reviews**, after the model. Its choices include asking the owner about each command, and running everything.
3. **Where nobody named a reviewer, the small model of the same provider reviews**, with the owner's default model as its backup. Commands never go to a
   company that does not get the conversation already. A provider with no known small model has the default model review.
4. **A default never stops a start.** If no model can review, a session asks the owner about commands (`manual`) and says why. `servo run` has nobody to
   ask, so it ends with `2` before it costs anything. An owner who set `auto` still gets the error.
5. **Without the reviewer's plugin the default is `all`**, and nothing is said: the owner turned it off.
6. **A project can't be looser than the default**, so its `permissions.mode: all` is an error for an owner who set no mode.
7. **An automation doesn't take it over.** One that names no mode still gets `manual` from `auto`, as before.

## Alternatives Considered

- **Wait for the measurement.** The numbers would be known first. Until then most sessions run with no check at all, which no measurement of a reviewer could come out worse than.
- **`auto` only for new owners.** Nobody would see a change after an update. There would be two defaults, and which one applies would depend on when Servo was installed.
- **`auto` only where a sandbox is on.** Plain edits skip the review there, so it costs least. Linux is where a check is needed most.
- **The working model reviews when nobody chose.** It needs no table of small models. It is the slowest and most expensive one the owner has, asked for each command.
- **Fail the start when no model can review.** It is what `auto` in config does. A default that stops Servo after an update breaks what worked the day before.
- **Fall back to `all`.** Nobody would be interrupted, and a missing key would silently remove the check.

## Consequences

- Commands cost a review, in money and in time. Reading, and plain edits in a sandbox with checkpoints, stay free of both.
- An owner who never set a mode is told once, after the update, which model checks and where to change it.
- Automations that name no mode begin to ask, and can wait for as long as their `on_ask` allows. Their page shows the mode.
- The table of small models needs care when providers retire models. A model that is gone counts as a failed review, and the backup takes over.
- How good the reviewers are is still not known. `F133` stays, to choose the cutoffs and the recommended model.

## Related

[Auto permissions](../tech/auto-permissions.md) · [Provider setup](../tech/provider-setup.md#who-checks-commands) · [Permissions](../tech/permissions.md)
