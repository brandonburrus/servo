---
type: Architecture Decision Record
title: "ADR-0111: Waiting is a command of its own, and a job's end is told once"
description: One core command, wake, waits for background commands and agents in place of job wake and agent wake; a job's end reaches the model once, and not at all when the model stopped it.
tags: [spec, adr, jobs, agents]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0111: Waiting is a command of its own, and a job's end is told once

**Status**: Accepted
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0036](0036-session-owned-background-jobs.md), [ADR-0056](0056-subagents-are-background-jobs.md)

## Context

`job wake` and `agent wake` arm the same mechanism over one set of IDs, and `agent wake` is `job wake --only agents`.
Anything new about waiting would have to be built and explained twice.

A session that released Servo showed how waiting goes wrong. The model killed a job that it had armed a wake on, started
another, and armed the old ID. The kill then woke it, so it doubted the wake that was armed and armed it again. Each
`job wake` adds a watch of its own, so the next job's end was told twice, and the same doubt led to a third stray turn.
Those three turns took eight model requests and changed nothing. The help also never said that ending the turn is safe.

## Decision

[Wakes](../tech/wakes.md) is the full contract.

1. **`wake` is a command that core registers**, as it does `ask-user`. It replaces `job wake` and `agent wake`, which
   become usage errors that name it. It waits for commands and agents, by ID, `all`, or `any`.
2. **The end of a job is told once**, however many wakes cover it. A wake with nothing new to say is dropped.
3. **A command that the model stops wakes nobody.** One that the owner or another job stops still wakes the model, which would
   not know otherwise.
4. **A job can be left out of `all` and `any` when it starts**, with `job start --exclude`. Its own ID still selects it.
5. **A wake can also fire on a time or on a line of output**, and stops nothing when it does.

## Alternatives Considered

### Keep `job wake` and `agent wake`, and add the options to both
- **Pros**: nothing breaks.
- **Why rejected**: two spellings of one act, and every option built twice.

### Add `wake` beside them
- **Pros**: nothing breaks, and the short form exists.
- **Why rejected**: a third way to do one thing.

### Ignore only a wake that is armed twice in the same words
- **Pros**: a smaller change.
- **Why rejected**: `wake 2` and `wake all` overlap without being the same, and would still tell of job 2 twice.

### Name the jobs to leave out on each wake
- **Pros**: the choice is made where it matters.
- **Why rejected**: the model would have to remember its development server every time. It knows what the job is when it
  starts it.

### Leave out every job that listens on a port
- **Pros**: the planned `job start --port` would need no second flag.
- **Why rejected**: a browser test listens on a port too, and its end is what the model waits for.

### Hold the agents' answers until a wake on commands as well has fired
- **Pros**: one turn reads everything.
- **Why rejected**: a command that never ends would hold them forever, and a bare `wake` covers both kinds.

## Consequences

- **Easier**: one place to learn, and one line in the prompt that says how to wait and that ending the turn is safe.
- **Harder**: `job wake` and `agent wake` stop working. A resumed session has them in its conversation, so the refusal
  has to name `wake`.
- **Harder**: core has to know which kill is the model's, and a command's name, which only the jobs plugin knows today.
- **Limit**: a job that ends during a turn still wakes the model after it, also when the model has read its log by then.

## Related

[Wakes](../tech/wakes.md) · [Plugin system](../tech/plugin-system.md#job-command) · [Subagents](../tech/subagents.md) ·
[ADR-0087](0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md)
