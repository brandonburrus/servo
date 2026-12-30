---
type: Architecture Decision Record
title: "ADR-0163: What git brings into the checkout is not a change"
description: A snapshot remembers the commit the checkout was at, and what commits from elsewhere brought since is left out of the turn and session views and of restore points.
tags: [spec, adr, plugins, sessions, git]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0163: What git brings into the checkout is not a change

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0034](0034-checkpoints-plugin.md)

## Context

The `checkpoints` plugin compared files alone. After a `git pull` in a session, its view in `/diff` listed every file of the
pull, 1,681 in the owner's case, as changed by them or another program. `/undo` had a restore point for the pull as well.
Restoring it, or any older one, put back the files from before the pull while `HEAD` stayed at the new commit.

## Decision

1. **Each snapshot remembers the commit the checkout was at.** When that is another one later, the earlier snapshot first gets
   what came with commits made elsewhere. What is still different was edited.
2. **Commits that arrive by a pull, a merge, a rebase, or a branch switch do not count.** The session's own edits do, committed
   or not, and so do the commits of its agents once they are merged.
3. **A commit was made here** when it was written since the snapshot, and either this checkout's log of `HEAD` has it as made or
   no remote has it.
4. **A pull makes no restore point, and going back over one keeps what it brought.**

## Alternatives Considered

- **Compare with `HEAD`.** What the session committed would be gone from its own view.
- **Compare with the last commit that a remote has.** Work from before the session that was never pushed would count as the
  session's, and what the session pushed would not.
- **Leave out each file that a pull touched.** An edit to such a file would be hidden.
- **Leave `/undo` as it was, and only mark the pull.** The owner would still have to know that every older point takes the pull
  back too.

## Consequences

- When a pull and the session changed the same lines, the view shows them against what the session started from.
- Work that was merged on GitHub and pulled arrived by a pull, so it no longer counts.
- Where git keeps no log or its refs are not files, or a commit is missing, a pull counts as before.
- A restore point from before this has no commit, and still takes a pull back.

## Related

- [The `checkpoints` plugin](../tech/plugin-system.md#checkpoints-plugin), [`/diff`](../tech/visibility.md#diff), `F52`, `F125`
