---
type: Architecture Decision Record
title: "ADR-0059: A fork gets its own worktree, and its work comes back as uncommitted changes"
description: "Forks made by a person are isolated by default, start from the files of the forked turn or the current ones, and are brought back with an all-or-nothing take command."
tags: [spec, adr, sessions, git]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0059: A fork gets its own worktree, and its work comes back as uncommitted changes

**Status**: Proposed
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0028](0028-worktree-plugin.md)

## Context

A fork is a copy of a conversation that keeps working in its source's folder (`F7`). Two sessions
then edit the same files, which is what a fork is meant to avoid. A fork from an earlier turn has a
second problem: its conversation remembers files that have since changed.

Worktrees exist ([ADR-0028](0028-worktree-plugin.md)). Checkpoints hold the files around each command
([ADR-0034](0034-checkpoints-plugin.md)), but not everything a commit has to hold.

## Decision

1. **A fork a person makes gets its own worktree.** `--here` keeps today's behavior. Where a worktree
   is impossible, the fork works in place and says why.
2. **From an earlier turn, the owner chooses** between the files of that turn and the current ones,
   when they differ.
3. **The `worktree` plugin records the files and the checked-out commit at the end of each turn**, in
   a store of the session's own. The fork's branch starts at that commit.
4. **`take` brings a fork's changes back uncommitted, all or none.** Git's own merge stays possible.
5. **A worktree is kept until the owner removes it**, except one that was never used.

[Fork worktrees](../tech/fork-worktrees.md) is the full contract.

## Alternatives Considered

### Share the folder unless asked
- **Pros**: nothing changes for today's users, and dependencies stay installed.
- **Why rejected**: the owner chose isolation. The default should be the one that loses no work.

### Take a turn's files from checkpoints
- **Pros**: they exist already.
- **Why rejected**: they leave out submodules and tracked files that match an ignore rule, and skip
  the repository's filters. In a trial, merging a branch made from one deleted a file and a
  submodule. They also do not record the commit, or which turn a change belongs to.

### Always start from the current files
- **Pros**: nothing to record.
- **Why rejected**: the model would act on code it remembers and that is no longer there.

### Merge the branch for the owner
- **Why rejected**: it commits on the owner's branch, and leaves conflicts in their files.

## Consequences

- **Easier**: several attempts from one point, each with its own files.
- **Harder**: a fork needs its dependencies again, since ignored files are not copied.
- **The first request after a fork costs more**, because the folder is in the system prompt.
- **Every turn that changes files costs a Git run**, and sessions take more disk space.
- A session gains a second lock, held during a turn.

## Revisit When

- Installing dependencies again makes forks too slow to use.

## Related

[Tech spec: Sessions](../tech/sessions.md) · [Tech spec: Subagents](../tech/subagents.md) · [Roadmap: F8](../ROADMAP.md)
