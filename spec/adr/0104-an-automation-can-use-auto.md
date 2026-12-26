---
type: Architecture Decision Record
title: "ADR-0104: An automation can let a model decide permissions"
description: An automation runs in the auto permission mode only when its own file says so, and the reviewer hears only what the owner said for that run.
tags: [spec, adr, automation, permissions, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0104: An automation can let a model decide permissions

**Status**: Proposed
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0083](0083-automations-run-from-a-small-service.md)

## Context

[ADR-0083](0083-automations-run-from-a-small-service.md) says that a run is never approved by itself. Since then the mode `auto`
([ADR-0064](0064-auto-refuses-first.md)) has a model review each command that no rule decides. Nobody watches an automation, so it gains the most from
that and has the most to lose: what starts it may be written by a stranger.

## Decision

- **An automation may use `auto`, when its own file says so.** The page that turns it on shows this and names the model that reviews.
- **The owner's `auto` does not carry over.** Without the key such a run is `manual`.
- **The reviewer hears the owner only for this run**: the approved task and what they say while it runs. It is told that something from outside started
  the run, and never what that says.
- **A question is still never answered yes by itself.** What the reviewer flags twice waits for the owner or is refused, as the automation says.

## Alternatives Considered

- **Never `auto`.** A run would wait for the owner at each command without a rule. In practice that leads to the mode `all`, which reviews nothing.
- **Show the reviewer the item, marked as from outside.** It could judge whether a command fits. It would also read what a stranger wrote for it, and a
  small model is easily led.
- **Take over the owner's mode, `auto` included.** Choosing it for sessions one watches would silently choose it for those one does not.
- **`auto` only for runs that a time starts**, where no stranger writes the item. A run at a fixed time reads issues and web pages as well, so the line would protect
  less than it seems to.

## Consequences

- **Easier**: an automation can finish work that needs a few commands beyond the owner's rules.
- **Harder**: a session that goes on has to know which of the owner's words belong to this run.
- **Risk**: a reviewer can be wrong with nobody there. The sandbox, the owner's rules, and the limits still hold.

## Related

[Automations](../tech/automations.md#permissions-of-a-run) · [Auto permissions](../tech/auto-permissions.md) · [ADR-0064](0064-auto-refuses-first.md)
