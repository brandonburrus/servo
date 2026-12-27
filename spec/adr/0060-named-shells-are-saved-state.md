---
type: Architecture Decision Record
title: "ADR-0060: A named shell is saved state, not a process that stays alive"
description: "Commands that name a shell run in fresh processes that hand their folder and exported variables to Servo, replacing the planned long-lived bash process and its reset after a timeout."
tags: [spec, adr, execution, sandbox]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0060: A named shell is saved state, not a process that stays alive

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Replaces**: decision `A3` in [Architecture](../ARCHITECTURE.md)

## Context

The plan for `F34` was a `bash` process per name that stays alive, reads commands from a pipe, and
prints a marker after each. `A3` said that a timeout resets it, because a shell without a terminal
cannot stop only the running command.

Later designs assume one process for each command:

- The `macos` sandbox profile is fixed when a process starts, so a path the owner approves for one
  command cannot be added to a shell that is already running.
- [Permissions](../tech/permissions.md) give each call its own token, in its environment.

The owner wants the folder and environment kept, and set typing into programs aside.

## Decision

1. **Each command in a named shell is a fresh process.** On exit it reports its folder and exported
   variables, and Servo starts the next one with them.
2. **The state is in memory only**, since exported variables can be secrets.
3. **Only commands that name a shell are affected.**

[Named shells](../tech/named-shells.md) is the full contract.

## Alternatives Considered

### Keep a process alive
- **Pros**: also keeps functions, aliases, and unexported variables.
- **Cons**: a timeout loses everything, a command can break the marker, and sandbox approvals and
  tokens would have to outlive a command.
- **Why rejected**: what it adds is rarely needed, and what it breaks is security.

### One shell for every command
- **Why rejected**: the owner chose names. A forgotten `cd` would change what later commands do.

### Report through an extra file descriptor
- **Why rejected**: the executor contract would need a new field and unsafe code. A named pipe in the
  session's folder needs neither, and worked inside the sandbox in a trial.

### Save functions and aliases too
- **Why rejected**: they change what a command name means, which the permission check cannot see.

## Consequences

- **Easier**: a timeout loses only the changes of the command that timed out.
- **Harder**: tools that are shell functions, such as `nvm`, must be loaded again in each command.
  What they export is kept.
- Typing into programs will need a different mechanism.

## Revisit When

- Interactive programs (`F134`) are taken up.

## Related

[Tech spec: Agent loop](../tech/agent-loop.md) · [Tech spec: Executors](../tech/executors.md) · [Roadmap: F34](../ROADMAP.md)
