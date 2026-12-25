---
type: Architecture Decision Record
title: "ADR-0094: A closed session can be given another folder"
description: servo session move points a stored, closed session and its agents at another folder with a session.moved event, so that a renamed project does not strand its sessions.
tags: [spec, adr, cli, sessions]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0094: A closed session can be given another folder

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0028](0028-worktree-plugin.md) · [ADR-0073](0073-confirmed-forced-worktree-removal.md)

## Context

[ADR-0028](0028-worktree-plugin.md) fixes a session's folder when the session is built, and
[ADR-0073](0073-confirmed-forced-worktree-removal.md) relies on it. The folder is in `session.created`, the first
record of the log. When the owner renames or moves a project, its sessions name a folder that is not there. They cannot
be continued until it is put back.

## Decision

An open session still keeps its folder. A stored session that nothing holds open can be given another one with
`servo session move <id> <dir>`.

- **It is a new event**, `session.moved { from, to }`. The session's folder is the `to` of the last one, else that of
  `session.created`, which is never rewritten.
- **Agents move with it.** Each one whose folder is the old one, or inside it, gets the event in its own log, for the same
  place under the new folder. What a parent recorded about where an agent works is read through the parent's moves.
- **Only the owner can do it.** It decides which files, config, trust, and sandbox the session gets.
- **What the owner allowed in the old folder does not come along**: the permission answers of the session are dropped, as
  for a fork. Its mode stays.
- **The event schema version stays the same.** It is in the first record, which is not rewritten, so raising it would
  protect only sessions made afterwards. It would also lock an older Servo out of every new session, moved or not.

[Moving a session](../tech/starting-sessions.md#moving-a-session) has the contract.

## Alternatives Considered

- **Rewriting `session.created`:** the log is only ever added to, and the history would name a folder it did not run in.
- **Following the folder by itself**, by its Git identity or inode: a copy has the same identity, and a session would
  start to work in files that the owner did not name.
- **A flag on resume, such as `-r ID --cwd DIR`:** a slip would point a session at another project for good
  ([ADR-0092](0092-a-session-is-found-from-its-checkout.md)).
- **Forking into the new folder:** leaves a dead session behind for each one, and loses its agents.

## Consequences

- Everything that reads a session's folder has to read the last move, for the session and for its agents.
- An older Servo ignores the event. It runs a moved session in the old folder, if there is one, with the permission answers
  given there, and lists it there. The session shows under the old folder until a newer one opens it.
- Whatever a plugin keeps about the files of a session has to name the folder it is about. `/undo` needs it, since its
  history would otherwise put the old folder's files into the new one.

## Related

[ADR-0092](0092-a-session-is-found-from-its-checkout.md) · [Tech spec: Starting and resuming sessions](../tech/starting-sessions.md#moving-a-session) · [Roadmap: F169](../ROADMAP.md)
