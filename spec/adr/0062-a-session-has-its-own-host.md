---
type: Architecture Decision Record
title: "ADR-0062: An interactive session runs in a host of its own, and no service ever owns sessions"
description: "Moves interactive sessions out of the terminal's process into one host process each, which surfaces connect to and leave; a later service for schedules and triggers may start sessions but never holds them."
tags: [spec, adr, sessions, protocol]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0062: An interactive session runs in a host of its own, and no service ever owns sessions

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0005](0005-process-per-session.md) · [ADR-0036](0036-session-owned-background-jobs.md) · [ADR-0050](0050-accepted-review-risks.md) · [ADR-0054](0054-command-permissions.md) · [ADR-0092](0092-a-session-is-found-from-its-checkout.md)

## Context

[ADR-0005](0005-process-per-session.md) put each session in the process that shows it and rejected a
daemon, because nothing needed a session to outlive its clients. It named that need as the reason to
look again, and it has arrived:

- The owner wants to leave a session working and come back from any surface.
- Agents, jobs, and long turns die today when a window closes or an SSH connection drops.
- Automations, the desktop app, and remote sessions all need to reach a session from outside.

What ADR-0005 said against a daemon still holds: one crash would take every session, an update would
interrupt all of them, and one process would have access to everything.

## Decision

1. **Each interactive session runs in a host process of its own**, with no terminal. Surfaces connect
   over a private local socket and can leave without ending it.
2. **They start there.** Running work cannot be moved between processes.
3. **Hosts are found from files and locks**, not from a service.
4. **Slash commands that act on a session leave the terminal's crate**, for a plugin that has no
   terminal code. A host must be able to serve a surface that never links the terminal.
5. **Sessions reach each other directly**, if they ever need to.
6. **A small service may come with automations**, for schedules and for triggers that need something
   listening. It can start sessions and tell the owner about them. It never holds a conversation, a
   running command, or a provider key. If it stops, running sessions go on and can be attached to,
   and only new triggers wait. Without automations it is not installed.
7. **A question waits for the owner while no surface is attached**, because the owner can come back.
   [ADR-0054](0054-command-permissions.md) refuses it when there is nobody to ask, and that stays the rule
   for a plain `servo run`. The user can also have a session's questions refused at once, or after a time.
8. **Coming back has no command of its own.** `servo session resume` joins a session that is running and
   opens one that is saved. [ADR-0092](0092-a-session-is-found-from-its-checkout.md) gave it a second
   name, `servo session attach`, which is not built. That resuming is one operation still holds.

[Detached sessions](../tech/detached-sessions.md) is the full contract. "One process per session"
stays true. What changes is that the process is no longer the surface.

## Alternatives Considered

### One daemon for every session
- **Pros**: one place for lists, schedules, and shared MCP servers.
- **Why rejected**: as in ADR-0005. Each thing it would do for sessions has a simpler answer, and what
  is left, listening for triggers, does not need to own them.

### Move a session out only when it is detached
- **Pros**: nothing changes for a session that is never detached.
- **Why rejected**: a running command, job, or request cannot be handed over, so detaching would have to
  wait for them or stop them. A lost terminal gives no time for either.

### Use tmux
- **Pros**: exists, and works today.
- **Why rejected**: it keeps a terminal alive, not a session. The desktop app, scripts, and automations
  could not use it.

### `servo session attach`, as a command or as an alias of `resume`
- **Pros**: tmux users know the word.
- **Why rejected**: it does what `resume` does. With two names the owner has to know which state a session
  is in, or wonder what the difference is.

### One client in control and others watching
- **Why rejected**: the owner chose that every client can type. They are the same person.

## Consequences

- **Easier**: closing a window is safe, and every later surface connects the same way.
- **Harder**: every surface call has to work over a socket, slash commands move, and the session has to
  keep the reply in progress, which the terminal keeps today. That is most of the work.
- **A new terminal can meet an old host** after an update. When their protocol differs, the session has
  to be stopped and opened again.
- **Jobs live as long as the host**, not the terminal.
- **Each host starts its own MCP servers**, and they end with it. If many running sessions need too much
  memory, sharing them is the next question, and it would mix access between projects.
- One published crate joins the set, for the slash commands.
- **Three risks that ADR-0050 accepted are taken up again**: slash commands that ship only with the
  terminal (`ARCH-28`), commands that run inside its loop (`ARCH-29`), and input without a record of
  who wrote it (`ARCH-30`).

## Revisit When

- Memory for MCP servers across many hosts becomes a problem in practice.
- Something needs to change many running sessions at once.

## Related

[Tech spec: Agent loop](../tech/agent-loop.md#process-model) · [Tech spec: Protocols](../tech/protocols.md) · [Roadmap: F136](../ROADMAP.md)
