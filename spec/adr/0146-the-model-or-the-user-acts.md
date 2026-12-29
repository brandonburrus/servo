---
type: Architecture Decision Record
title: "ADR-0146: The model or the user acts, and Servo tells the model what it needs to know"
description: Servo carries out what the model or the user started, and acts by itself only as a guardrail and for bookkeeping nobody has to think about.
tags: [spec, adr, agents, prompt]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-29T00:00:00Z" }
---

# ADR-0146: The model or the user acts, and Servo tells the model what it needs to know

**Status**: Accepted
**Date**: 2026-12-29
**Deciders**: @brandonburrus

## Context

The owner read every text that Servo sends a model, as one page. Most state a fact. Behind a few, Servo had done the model's work: when an agent ended with files it had
not committed, Servo committed them for it. That commit had a message nobody wrote, and in it were scratch files next to the work. The agent did not learn of it, and the session that
started it had to find out what the commit was.

## Decision

1. **The model or the user acts.** Servo carries out what one of them started and tells the model what it needs to know at the right moment.
2. **Servo acts by itself only as a guardrail** (the sandbox, permissions, hiding secrets) **and for bookkeeping nobody has to think about** (the snapshots behind `/undo`).
3. **An agent commits its own work.** One that is about to end is told once what it has not committed. What is left after that, or when it was stopped, stays in its worktree, and
   the session that started it is told where and what ([worktrees](../tech/subagents.md#worktrees)).
4. **A copy of uncommitted changes that an agent or a fork starts from stays a commit.** Whoever starts it asked for a branch with those files, and the model on that branch is told what
   its first commit is.
5. **Servo's words reach the model as Servo's**: as developer messages, or between `<harness>` tags where an API has no such role. Text that a person, a model, or a file wrote never does.

## Alternatives Considered

- **Keep the commit and say so.** Nothing is lost, and nothing has to be asked. The commit is still made by nobody, and the agent that knows what belongs in it is right there.
- **Ask until everything is committed.** An agent that leaves a file on purpose would never end.
- **Remove what is left with the worktree.** The work of an agent that hit a limit would be gone.
- **Start agents at `HEAD` only.** Then an agent would not have the files that the owner is asking about.

## Consequences

- An agent that forgets to commit costs one more turn.
- Worktrees of stopped agents stay until somebody commits or discards what is in them, and take up disk space.
- A feature in which Servo would act by itself needs a look at this decision first. For auto-merge that is [ADR-0147](0147-the-model-looks-after-its-pull-request.md), and
  [workflows](../tech/workflows.md) are held to it as well.

## Related

[Subagents](../tech/subagents.md) · [Provider APIs](../tech/provider-apis.md) · [Plugin system](../tech/plugin-system.md)
