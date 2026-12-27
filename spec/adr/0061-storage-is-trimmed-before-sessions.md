---
type: Architecture Decision Record
title: "ADR-0061: Old extras are trimmed to stay under a storage limit, and conversations are kept"
description: "A 16 GiB default limit on stored sessions, trimming of checkpoints, snapshots, outputs, and job logs by age and size, owner control over what may go, and deletion of sessions only by choice."
tags: [spec, adr, sessions, config]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0061: Old extras are trimmed to stay under a storage limit, and conversations are kept

**Status**: Accepted
**Date**: 2026-12-22, changed 2026-12-25
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0034](0034-checkpoints-plugin.md)

## Context

Nothing Servo stores is ever removed. `S443` planned a limit that deletes the oldest sessions.
Checkpoints, turn snapshots, reviews, and agents each add to what a session keeps.

On 2026-12-22 the owner's 53 sessions took 95 MB. Conversation logs were 7.5 MB of it and checkpoints
82 MB. Deleting whole sessions would remove what matters to free what does not.

## Decision

1. **Stored sessions have a limit**, 16 GiB by default.
2. **Over it, extras are trimmed** from the least recently used sessions. Sessions are deleted only
   when the owner sets that.
3. **Extras of a session unused for 30 days are trimmed** even under the limit.
4. **An open session limits its own extras**, 1 GiB by default, since nothing else may touch it. The
   saved output and job logs of its agents count, because a [workflow](0098-a-workflow-is-a-folder-that-servo-runs.md)
   can start 1,000 of them. Files of finished workflow runs can be trimmed, last of all.
5. **The owner chooses what may be trimmed and in which order**, and can keep a session.
6. **Settings live in `session.storage`**, for the user only. So do the counts for checkpoints and
   snapshots.
7. **Memory bounds are fixed.**
8. **Core does the trimming.** A plugin lists the files of its own that can go in its manifest, and core
   removes them from closed sessions, also when the plugin is turned off.

[Storage and memory limits](../tech/storage.md) is the full contract.

## Alternatives Considered

### Delete the oldest sessions
- **Pros**: one simple rule.
- **Why rejected**: it loses conversations while other sessions still hold bulky history nobody uses.

### Only warn
- **Why rejected**: the owner wants it handled. It is a setting for those who do not.

### Trim when a session closes
- **Why rejected**: the process is about to exit, and an immediate resume would find the session
  locked.

### A limit for each kind
- **Pros**: precise.
- **Why rejected**: five numbers to choose and one that matters, the total.

### A storage plugin, or a trait each plugin implements
- **Pros**: a plugin knows its own files best.
- **Why rejected**: a session's locks, forks, and resume are core's, and a plugin that is turned off would
  leave its files for good.

## Consequences

- **Easier**: disk use stays bounded without attention.
- **Harder**: every reader of an extra has to handle it being gone, and a fork has to accept it.
- `/undo` in a session unused for a month no longer reaches back. `trim_after_days` changes that.

## Revisit When

- Something other than extras becomes most of what is stored.

## Related

[Tech spec: Sessions](../tech/sessions.md) · [Tech spec: Fork worktrees](../tech/fork-worktrees.md) · [Roadmap: F135](../ROADMAP.md)
