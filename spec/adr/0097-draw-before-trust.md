---
type: Architecture Decision Record
title: "ADR-0097: The terminal draws before the project is trusted, and a start decides trust once"
description: The first frame reads only the person's own settings, one walk of the tree decides trust for the whole start, and the trust question opens with nothing marked.
tags: [spec, adr, config, tui, security, performance]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0097: The terminal draws before the project is trusted, and a start decides trust once

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amended by**: [ADR-0134](0134-a-start-checks-the-files-it-knows-first.md) · [ADR-0139](0139-menus-look-where-the-last-search-found-the-files.md)
**Amends**: [ADR-0017](0017-project-trust-store.md) · [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) · [ADR-0072](0072-linked-worktrees-inherit-trust.md)

## Context

Trust is bound to the content of a project
([ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)), so deciding it
reads every directory below the root. `servo` did that before it drew anything, and
again at each step of the start that asked about trust. In a checkout of 5,000
directories the first frame took 1.1 seconds. A linked worktree also reads its main
checkout ([ADR-0072](0072-linked-worktrees-inherit-trust.md)) and took 1.8.

The trust question opened with `Trust` marked and took `Space` for a yes, so the first
space of a sentence could trust a project. Drawing first makes that likelier, because
the question can come up while the person types.

## Decision

**The first frame needs nothing from the project.** It is drawn from the user's config,
the environment, `-c`, and the name of the directory. No config, skill, or agent
definition of the project is opened, and nothing is walked. The host settles the project
beside the surface, and what only the session knows stays blank until it is open.

**`SessionControl::startup()` replaces `startup_question()`.** A frontend calls it once,
when it is up and before it opens a session. It returns what to ask, or what the start
came to. Until it has answered, a session opens without an untrusted project's config,
so a frontend that never calls it loads none.

**A start is one trust decision.** It reads the trust store once and walks the project
once, the first session included. A linked worktree that may inherit its trust has its
main checkout walked once as well. A decision is never kept for the next one: a later
start, a reload, or a command makes its own.

**An answer is a decision of its own.** Accepting walks again, refuses when the content
is not what was asked about, and then loads the project under a decision made after the
grant. Declining walks once more only when `servo` goes on without the project's config.

**The surface applies a project's config only once the project is found trusted.** Its
files are read before the walk, to learn which gated keys they set and so that one
written in between is not taken for what was trusted.

**The question opens with nothing marked.** Only an arrow key marks a choice, and no key
typed before the question was on screen marks or accepts one. The choice to decline says
what follows, `Decline and quit` or `Decline and open without its config`, in place of the
bare `Decline` of [ADR-0017](0017-project-trust-store.md).

**What the question quotes is cut to names.** The names of config keys and files are the
repository's own words, so each ends at the first character a name does not have. This
narrows "naming the file" in ADR-0072.

## Alternatives Considered

### Skip `target/` and what git ignores
- **Pros**: most of the directories walked are build output and packages.
- **Why rejected**: an ignored `SKILL.md` still loads, as
  [ADR-0065](0065-trust-walk-skips-linked-worktrees.md) already found.

### Draw the model the session will probably have
- **Pros**: the status row is complete from the first frame.
- **Why rejected**: a project or a stored session can change the model, and a wrong name
  is worse than none. The effort, the branch, and a resumed session's directory are left
  blank for the same reason.

### Keep `startup_question()`, and only walk faster
- **Pros**: no breaking change in the SDK.
- **Why rejected**: it answers at once, so the walk has to be over before the frontend
  runs, and the first frame would still wait longer the larger the project is.

## Consequences

- **Easier**: the first frame takes the same time in any project. The targets are in
  [quality](../tech/quality.md#performance-targets).
- **Harder**: a linked worktree that inherits its trust still walks two trees. It is ready
  for a prompt later than the target, and the owner accepted that.
- **Harder**: an error in the project's config or in a plugin can be found with the
  surface up. The terminal is given back first, and the error and its exit code are the
  ones it has without a surface.
- **Breaking**: a host or a frontend that uses `startup_question` has to move to
  `startup`.

## Related

[Terminal opening](../tech/surfaces.md#terminal-opening) ·
[Configuration](../tech/config.md) ·
[ADR-0065](0065-trust-walk-skips-linked-worktrees.md)
