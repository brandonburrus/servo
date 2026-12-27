---
type: Architecture Decision Record
title: "ADR-0113: A configured hook can run without a session"
description: Configured handlers get a context of their own that may name no session, so a command that no session runs can ask the worktree_remove hooks.
tags: [spec, adr, plugins, hooks, cli]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0113: A configured hook can run without a session

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0040](0040-user-hooks-and-mcp-elicitation.md)

## Context

A `worktree_remove` handler can block the removal of a worktree. Two things remove one while no session is open there: `servo worktree rm`,
and deleting a session. Neither could ask, because a handler was given a `SessionCtx`, which only a session can make. So the first refused
while such a hook was configured, and the second always kept the worktree. The owner asked for hooks outside a session (`F174`).

A configured handler uses three things of its context: the session's ID, the folder, and the redactor.

## Decision

1. **A configured handler gets a `HandlerCtx`**: a folder, a redactor, and the ID of a session when there is one. Plugin hooks keep `SessionCtx`.
2. **Outside a session the payload has no `session_id`.** Everything else in it, its redaction, the timeouts, the order, and what counts as
   a block are the same.
3. **There is no log, so nothing is recorded.** A handler that fails still blocks nothing, and the command line says which one failed and why.
4. **Only configured handlers run.** A plugin's own hooks are about turns and the state of a session.
5. **A removal that a hook blocks is settled.** Deleting a session is not undone or tried again for it: the worktree stays, and is named with the
   reason.
6. **Deleting for [space](../tech/storage.md) asks no hook.** It is a bounded pass that often runs with nobody there. A worktree stays while a
   `worktree_remove` hook is configured, as it did.

## Alternatives Considered

- **A made-up session ID.** No change to the SDK. A script that looks its session up would find nothing, and could not tell why.
- **An optional ID in `SessionCtx`.** Every plugin hook would have to handle a session that is never missing for it, and most of the type
  would answer nothing outside one.
- **Start a session for the hook.** It needs a provider and a model, and it would leave a session in the lists for each removal.

## Consequences

- A handler that reads `session_id` has to expect that it is missing at `worktree_remove`.
- The signature of `ConfiguredHook::call` changes, which breaks a plugin that implements it.
- A hook can hold up the end of a deletion for as long as its timeout. Another deletion waits for it, and a start of Servo does not.
- Another command that needs a veto can ask through the same function in core, `run_handlers`.

## Revisit When

- `worktree_create` should be asked for a worktree that is made before its session exists, as `servo run --worktree` does.

## Related

[Plugin system](../tech/plugin-system.md#configured-user-handlers-f51-adr-0040) · [Session library](../tech/session-library.md) · [CLI surface](../tech/surfaces.md#cli-surface)
