---
type: Architecture Decision Record
title: "ADR-0092: A session is found from anywhere in its checkout"
description: Resuming without an ID and listing sessions cover the checkout the command is typed in, not one exact folder and not the repository's other worktrees, and --cwd names another folder to start in.
tags: [spec, adr, cli, sessions]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0092: A session is found from anywhere in its checkout

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0027](0027-settle-descendants-on-resume.md)
**Amended by**: [ADR-0062](0062-a-session-has-its-own-host.md), [ADR-0130](0130-a-session-is-found-from-its-repository.md)

## Context

`servo run -r`, `servo session resume`, and `servo session ls` compare the exact folder, so they find
nothing from a subfolder of the project. `/resume` covers the whole repository with its worktrees. Plain
`servo` cannot resume at all, and no command can start in another folder.

## Decision

- **Without an ID, a session is looked for in the checkout**: sessions whose nearest folder that holds
  `.git` is the same one. A linked worktree is a checkout of its own. Outside Git it is the exact folder.
  ADR-0027 said "in the directory"; that agents' sessions are never the latest still holds.
- **`servo -r`, `servo session resume`, and `servo session attach` are one operation.**
- **`--cwd DIR` is a global option** that makes Servo act as if it had started in that folder. It is
  refused when it would continue a named session, because a session keeps its own. It is
  refused from a `bash` call, so it cannot hide a command from a permission entry.

[Starting and resuming sessions](../tech/starting-sessions.md) has the contract.

## Alternatives Considered

- **The exact folder**, as today. The owner has to remember which subfolder a session was started in.
- **The whole repository**, as `/resume`. It is a list to choose from. A command that picks by itself
  could continue in another worktree, and a headless one would edit files the owner is not looking at.
- **`--cwd` on `servo` and `servo run` only.** `servo doctor`, `trust`, `skill`, `sandbox`, and `mcp`
  answer for a folder too, and each would need `cd` in a script.
- **Moving a session to the folder `--cwd` names.** Its history describes the old files, and a slip
  would point it at another project.

## Consequences

- `servo session ls` lists more than before from the top of a repository, subfolders included.
- Two tasks in subfolders of one checkout share a latest session. An ID or a title tells them apart.

## Related

[ADR-0027](0027-settle-descendants-on-resume.md) · [ADR-0028](0028-worktree-plugin.md) · [ADR-0062](0062-a-session-has-its-own-host.md)
