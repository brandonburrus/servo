---
type: Architecture Decision Record
title: "ADR-0108: A chat is a session in a folder of its own"
description: A session without a workspace runs in an empty folder that Servo makes for it, reads no project config from, and deletes with the session. The owner can make it a project.
tags: [spec, adr, sessions, desktop]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0108: A chat is a session in a folder of its own

**Status**: Proposed
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Builds on**: [ADR-0017](0017-project-trust-store.md) · [ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0094](0094-a-closed-session-can-be-moved.md)
**Amends**: [ADR-0079](0079-a-session-writes-in-its-own-worktree.md)

## Context

The owner wants chats in the [Mac app](../tech/mac-app.md): sessions that belong to no workspace. Every session has a
folder today. Commands run in it, the sandbox lets them write to it, and config, skills, and `AGENTS.md` are read from it
after the owner trusts it.

## Decision

1. **A chat is an ordinary session** with one mark, `chat`, in its first event. It has the same log, model, agents, and
   commands.
2. **It works in `~/.servo/app/chats/<session id>/`**, which Servo makes empty, with mode `0700`. The sandbox denies writes to the
   Servo home, and already excepts a workspace under `worktrees/`. It now excepts the workspace of a chat as well, when that
   is exactly its folder under `app/chats/` and resolves to itself. That covers the chat's agents, which work in the same folder.
   Other sessions may read it, as they may read any workspace, and not write to it.
3. **No question about trust is asked, and nothing is loaded from the folder**: no config, hooks, skills, or `AGENTS.md`, there
   or in a folder above it. Otherwise a command could write config that the next resume trusts. The owner's own config and
   skills apply.
4. **The folder lives as long as the session.** Deleting the session deletes it, by hand or by a storage limit. Trimming leaves
   it alone, and it counts towards the session's [storage](../tech/storage.md). A fork gets a folder of its own with a copy of
   the files.
5. **A chat has no Git repository, branch, worktree, changes, or restore points.**
6. **The owner can make it a project.** They name it, and Servo makes a new folder where they choose, copies the chat's files
   there, sets up Git unless they turn that off, and moves the session into it as [ADR-0094](0094-a-closed-session-can-be-moved.md)
   does. The conversation goes on under the same ID, as an ordinary session. Then the chat's folder is deleted. Trust is given
   without a question only when no copied file is one that trust covers, since a command may have written it.

## Alternatives Considered

- **The home folder.** Nothing to make, and the model could find the owner's files. A sandbox that may write to the whole home
  folder protects little, and trusting it would trust config that applies to everything below.
- **No commands in a chat.** The safest. The model could not calculate, try a script, or fetch a page, which is much of what a
  chat is for, and it would be a second kind of session.
- **The session's temporary folder.** It exists already, but is emptied each time the session ends, so a file that the chat
  made would be gone the next day.

## Consequences

- **A chat cannot see the owner's projects as its workspace.** Commands can still read what the sandbox lets every session read.
- **A chat can become a new project, and not a session of one that exists.** The owner starts one there.
- **`chat` in the first event says how a session began.** One that was moved since is no chat.
- **The terminal can open a chat**, and shows `Chat` in place of a folder.

## Revisit When

- Chats should move into a project that exists already.

## Related

[ADR-0017](0017-project-trust-store.md) · [ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0094](0094-a-closed-session-can-be-moved.md) · [servo rpc](../tech/rpc.md)
