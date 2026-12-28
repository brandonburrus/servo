---
type: Architecture Decision Record
title: "ADR-0128: Subagent answers arrive by message; agent run is removed"
description: Remove agent run from the agent command, so agent start is the only way the model starts an agent and every answer arrives as its own message.
tags: [spec, adr, agents]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0128: Subagent answers arrive by message; `agent run` is removed

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus

## Context

`agent run` starts an agent, waits for it, and prints its answer as command
output, pausing the shell timeout meanwhile and never delivering the answer as
a message. The owner kept it when `agent start` was preferred in the command
summary and help, because it can pipe an answer into another command. Feedback
since then is that the model keeps reaching for `agent run` over `agent start`.
The owner decided on full removal.

## Decision

Remove `agent run` from the `agent` command, its usage, help, summary, and
documentation. `agent start` is the only way the model starts an agent, and
every agent's answer reaches its parent through the existing result delivery:
a developer message of facts, then the answer in the `user` role at the next
model request or as a new turn. `agent run`'s exit codes (`1` for a failed or
stopped agent and `4` for a limit), its pause of the shell timeout, and its
interruption rule go with it. `agent.ended.reported` is then true only when the
parent stopped the agent itself. Permission and effect lists that named
`agent run` drop it; `agent start` and `agent send` still ask in `manual`.
`servo run --agent` remains a whole headless session and is not `agent run`.

## Alternatives Considered

### Keep `agent run` and keep preferring `agent start`

- **Pros:** The pipe case stays available, and existing scripts and tests keep
  working.
- **Cons:** The model still sees and reaches for it.
- **Why rejected:** This was already tried and the owner wants it gone.

### Hide `agent run` from the summary and help but keep the command

- **Pros:** Less visible to the model, and no breaking removal.
- **Cons:** Two ways to start an agent remain, and a model that runs `agent
  --help` still sees both.
- **Why rejected:** The owner asked for full removal.

### Add `agent start --wait`

- **Pros:** Keeps synchronous use under the preferred verb.
- **Cons:** The same turn-holding behavior in a new spelling.
- **Why rejected:** The owner wants answers delivered as messages, not
  synchronous command output.

## Consequences

- The model can no longer wait for an answer inside the same turn and pipe it
  into another command. It ends its turn and reads the answer when it arrives,
  which is how `agent start` already works.
- Tests and docs that used `agent run` move to `agent start` and result
  delivery. This is a breaking change to a shipped command.
