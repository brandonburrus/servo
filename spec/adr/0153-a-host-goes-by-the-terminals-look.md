---
type: Architecture Decision Record
title: "ADR-0153: A host goes by the look for new files that the terminal just made"
description: For one second, a session's process does not repeat the terminal's look for new skills and agents. It always looks for new config and reads every trusted file itself.
tags: [spec, adr, config, security, performance]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-29T00:00:00Z" }
---

# ADR-0153: A host goes by the look for new files that the terminal just made

**Status**: Accepted
**Date**: 2026-12-29
**Deciders**: @brandonburrus
**Amends**: [ADR-0134](0134-a-start-checks-the-files-it-knows-first.md),
[ADR-0151](0151-sessions-of-apps-check-the-files-they-know-first.md)

## Context

A start looks for trust files that are not in what an earlier search found, in the places where it opens files
([ADR-0134](0134-a-start-checks-the-files-it-knows-first.md)). The terminal makes that look, tells the session's host
where the files are, and the host makes the same look again a few milliseconds later. On an M1 Pro the second one took
4.4 of the 73 ms that a session in a repository with many worktrees needed to be ready. The owner wants 40 ms.

## Decision

1. **What a process hands on says when it looked, and for which folder.** Handing it on again does not make it newer.
2. **For one second the next process goes by that look**, for that folder, the project's root, and the main checkout of a
   worktree. After that, for any other folder, or when the clock says that the look is still to come, it looks itself.
3. **It always looks for new config**, in each folder from the project's root down to where the session works, because
   config can name hooks and MCP servers.
4. **It still reads the trust files and the trust store itself.** A file that changed is not trusted, however new the look.

This holds for `servo rpc` and its hosts too, and for menus, which look where the last search found the files
([ADR-0139](0139-menus-look-where-the-last-search-found-the-files.md)).

## Alternatives Considered

- **Hand over the decision that the project is trusted.** It saves about a millisecond more, and the host would load
  files that it never compared with what was trusted.
- **Keep the second look, and make it faster.** It is made faster as well. It still reads every folder of skills and
  agents, which grows with the project.

## Consequences

- **Easier**: a session opens a few milliseconds sooner, most of all in a project with many skills or worktrees.
- **Risk**: a skill or an agent definition that is added in the second between the two looks loads in that one session
  without a question. Before, that took a file added in the milliseconds between a look and opening what it found. The
  next start asks about it.

## Related

- [Configuration](../tech/config.md)
- [Sessions outside the terminal](../tech/detached-sessions.md#finding-and-starting-a-host)
