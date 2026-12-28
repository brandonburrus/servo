---
type: Architecture Decision Record
title: "ADR-0130: A session is found from anywhere in its repository"
description: servo session ls and a terminal resume without an ID cover every worktree of the repository, this checkout first, while a headless run keeps to its checkout.
tags: [spec, adr, cli, sessions]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0130: A session is found from anywhere in its repository

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0092](0092-a-session-is-found-from-its-checkout.md)

## Context

A linked worktree is a checkout of its own, so `servo session ls` and `servo -r` leave out what was started in
one. Servo makes worktrees itself. The owner detached a session that worked in one, and from the main checkout
neither command found it.

## Decision

- **`servo session ls` covers every worktree of the repository.** The table shows the folder when a session is in
  another worktree than this one.
- **A terminal resume without an ID takes the first there is of:** a session that runs in this checkout, one that
  runs in another worktree, the latest saved one of this checkout, the latest saved one of another worktree. It
  asks when several run.
- **`servo run -r` keeps to its checkout**, as ADR-0092 decided. Outside Git it is still the exact folder.

[Starting and resuming sessions](../tech/starting-sessions.md#which-session-is-taken-without-an-id) has the contract.

## Alternatives Considered

- **The checkout alone, with a hint that names the others.** The command knows the session and would make the
  owner type it.
- **The latest of the whole repository, wherever it is.** Work in one worktree would change what `servo -r` opens
  in another.
- **The same for `servo run -r`.** Nobody sees which folder it took before it edits files there.

## Consequences

- `servo session ls` lists more than before in a repository with worktrees.
- The terminal can open a session in a folder other than the one the command was typed in. The status line shows
  which.

## Related

[ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0092](0092-a-session-is-found-from-its-checkout.md)
