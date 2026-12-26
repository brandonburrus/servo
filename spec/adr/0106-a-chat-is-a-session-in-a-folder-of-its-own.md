---
type: Architecture Decision Record
title: "ADR-0106: A chat is a session in a folder of its own"
description: A session without a workspace runs in an empty folder that Servo makes for it, trusts, reads no project config from, and deletes with the session.
tags: [spec, adr, sessions, desktop]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0106: A chat is a session in a folder of its own

**Status**: Proposed
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Builds on**: [ADR-0017](0017-project-trust-store.md) · [ADR-0062](0062-a-session-has-its-own-host.md)
**Amends**: [ADR-0079](0079-a-session-writes-in-its-own-worktree.md)

## Context

The owner wants chats in the [Mac app](../tech/mac-app.md): sessions that belong to no workspace. Every session has a
folder today. Commands run in it, the sandbox lets them write to it, and config, skills, and `AGENTS.md` are read from it
after the owner trusts it.

## Decision

1. **A chat is an ordinary session** with one mark, `chat`, in its first event. It has the same log, model, agents, and
   commands.
2. **It works in `~/.servo/chats/<session id>/`**, which Servo makes empty, with mode `0700`. The sandbox denies writes to the
   Servo home, and already excepts a workspace under `worktrees/`. It now excepts the workspace of a chat as well, when that
   is exactly its folder under `chats/` and resolves to itself. That covers the chat's agents, which work in the same folder.
   Other sessions may read it, as they may read any workspace, and not write to it.
3. **No question about trust is asked, and nothing is loaded from the folder**: no config, hooks, skills, or `AGENTS.md`, there
   or in a folder above it. Otherwise a command could write config that the next resume trusts. The owner's own config and
   skills apply.
4. **The folder lives as long as the session.** Deleting the session deletes it, by hand or by a storage limit. Trimming leaves
   it alone, and it counts towards the session's [storage](../tech/storage.md). A fork gets a folder of its own with a copy of
   the files.
5. **A chat has no branch, worktree, changes, or restore points.**

## Alternatives Considered

- **The home folder.** Nothing to make, and the model could find the owner's files. A sandbox that may write to the whole home
  folder protects little, and trusting it would trust config that applies to everything below.
- **No commands in a chat.** The safest. The model could not calculate, try a script, or fetch a page, which is much of what a
  chat is for, and it would be a second kind of session.
- **The session's temporary folder.** It exists already, but is emptied each time the session ends, so a file that the chat
  made would be gone the next day.

## Consequences

- **A chat cannot see the owner's projects as its workspace.** Commands can still read what the sandbox lets every session read.
- **A chat cannot become a session of a workspace** yet. The owner starts one there.
- **The terminal can open a chat**, and shows `Chat` in place of a folder.

## Revisit When

- Chats should move into a workspace with their history.

## Related

[ADR-0017](0017-project-trust-store.md) · [ADR-0062](0062-a-session-has-its-own-host.md) · [servo rpc](../tech/rpc.md)
