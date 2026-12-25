---
type: Architecture Decision Record
title: "ADR-0073: A confirmed worktree removal may discard uncommitted work, including the session's own worktree"
description: /worktree rm asks from a list that starts on keeping the worktree, forces git when the person confirms losing uncommitted work, and removes the session's own worktree after moving to the main checkout.
tags: [spec, adr, plugins, sessions]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0073: A confirmed worktree removal may discard uncommitted work, including the session's own worktree

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amends**: [ADR-0028](0028-worktree-plugin.md)
**Amended by**: [ADR-0094](0094-a-closed-session-can-be-moved.md)

## Context

`/worktree rm` refused a dirty worktree and never passed `--force`
(`S343`, [ADR-0028](0028-worktree-plugin.md)). A person who had decided a
worktree was not worth keeping had to clean it by hand or leave Servo and run
git. It also refused the worktree the session was in, so finishing a piece of
work meant opening a session elsewhere first.

## Decision

`/worktree rm` removes any worktree Servo created that no other session is using,
once the person picks the row that removes it from a list that starts on keeping
it. Before the list, it prints what removing would take: uncommitted files by
name, the commits of a detached HEAD that nothing else reaches, the number of
ignored entries, and the unmerged commits of a branch that will be kept.

- Uncommitted work is deleted with `git worktree remove --force`. Force is passed
  only when there is such work, or when git's status output was cut off and
  cannot prove there is none.
- A branch is still deleted only with `git branch -d`, so unmerged commits on a
  branch are never lost. A detached HEAD's commits are lost, and the list says
  so.
- A locked worktree, the main checkout, a worktree Servo did not create, and one
  another live session holds are refused as before.
- Removing the session's own worktree opens a session in the main checkout,
  closes the one being left, and then removes the worktree. A session's workspace
  is fixed, so it cannot move in place. It is refused while a turn runs, and
  nothing is removed when the new session cannot be opened.

`WorktreeAdmin::remove_worktree` takes a `force` flag, and closing a session
handle that is already closed does nothing, so the surface can close the session
it replaced without reporting a failure.

## Alternatives Considered

### Keep refusing and tell the person which git command to run
- **Why rejected**: the person asked Servo to remove it, and the command they
  would run is the one Servo can run after showing what it deletes.

### Ask the person to type a word
- **Why rejected**: a list that starts on the safe row cannot be confirmed by a
  stray `Enter`, and needs no word to get right.

### Remove the worktree and let the session keep running
- **Why rejected**: every tool call would run in a directory that is gone.

## Consequences

- **Easier**: finishing with a worktree is one command, from inside it or not.
- **Harder**: a confirmed removal can destroy work that was never committed.
- `servo` closed from inside a removed worktree is unaffected: the process moves
  to the main checkout when it removes the directory it was started in.

## Related

[Tech spec: Surfaces](../tech/surfaces.md) · [ADR-0028](0028-worktree-plugin.md)
