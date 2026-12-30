---
type: Architecture Decision Record
title: "ADR-0154: A session keeps its system prompt in another folder"
description: A session that is moved or forked into a worktree goes on with the prompt it has and is told its new folder in a message, so the prompt cache stays.
tags: [spec, adr, core]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0154: A session keeps its system prompt in another folder

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0142](0142-a-session-keeps-its-prompt-and-is-told-what-changed.md)

## Context

ADR-0142 keeps a session's prompt when what it lists changes, but writes it anew for another folder, because the prompt names the
folder near its start. A fork gets a worktree by default, so its first request paid for the whole conversation at the full price,
and Claude's earlier thinking was left out from then on. A moved session paid the same. The owner wants every
avoidable cache miss gone.

## Decision

1. **Another folder is a change like the others.** The session keeps its prompt. The message about changes says first which folder it now works in, which one it left,
   and that a path known below the old one is the same path below the new one.
2. **The folder is a part of the prompt** when the two are compared. Its first value is the `cwd` that the layout in the log already has, so sessions from before this gain it too.
3. **The prompt names the new folder** the next time it is written anew, as after a compaction.
4. **A warning about a lost cache names what lost it**, and its hint asks nothing of the person.

## Alternatives Considered

- **Only the note about the move**, which a session gets in any case. Its text is made when the log is read, so changing it would break the
  cache of every session that has one, and it does not say that it wins over the system prompt.
- **No folder in the prompt.** The model would have to run `pwd` first in every session, and sessions that are under way would still name one.

## Consequences

- Until a compaction the prompt names a folder the session has left. The message says which one counts, commands start in the new one, and
  the sandbox is that of the new one.
- A context file that is the same in both folders is not told again, since it is compared by its name in the project and its text.
- A new session in another worktree has a prompt of its own. [ADR-0155](0155-the-prompt-names-the-folder-last.md) has it share most of it.

## Related

- [Agent loop](../tech/agent-loop.md#a-prompt-that-changes), [fork worktrees](../tech/fork-worktrees.md#what-the-fork-is-told), `F210`
