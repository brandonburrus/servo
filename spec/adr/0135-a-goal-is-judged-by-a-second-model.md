---
type: Architecture Decision Record
title: "ADR-0135: A goal is met when a second model says so, asked only when the first one claims it"
description: Servo keeps a session working until a goal is met. The working model claims that it is, and the owner's check and a second model decide.
tags: [spec, adr, plugins, agent-loop]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0135: A goal is met when a second model says so, asked only when the first one claims it

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus

## Context

Models end a turn too early, or say that something is done without having looked. An owner who wants a result and not a turn then types "go on" again and again. Servo can do that for them, if
something says when to stop. That decides both whether the result can be trusted and what the loop costs.

## Decision

1. **The working model claims, with `goal done` and its evidence. It never decides.**
2. **The owner's check decides first**, when there is one. A check that fails costs no model request.
3. **Then a second model decides**, from what Servo recorded of the commands and files, and not from the conversation. What it can't see shown is not met.
4. **It is asked only at a claim.** A turn that just ends starts the next one, without a judgment.
5. **Nothing starts while something else will start a turn.** A goal waits for jobs, agents, and wakes at no cost.
6. **A goal always has a limit of cost and of turns**, and Servo asks the owner there.
7. **It is a plugin** (`servo-agent-plugin-goals`), on the seams that auto-merge brought.

## Alternatives Considered

- **Ask the second model after every turn.** The working model would need no command. Each turn would cost a judgment, most of them of work that nobody calls done, and a turn that only waits would be judged too.
- **Let the working model decide.** Cheapest. It is the model that stops too early.
- **Only a command as the judge.** It can't be talked into anything. Many goals have no such command, and few owners would write one, so it is optional.
- **Give the second model the conversation.** It would know more. It is long and costs accordingly, and the working model's reasons in it are what persuades another model.
- **Give it tools to look for itself.** The strongest judge, and a second agent on every claim. A later step if the recorded evidence turns out not to be enough.
- **No limit unless the owner sets one.** A goal that can't be met would then spend until somebody looks.
- **A hook that blocks the turn's end** (`pre_turn_end`). It exists. It keeps one turn open for hours, with one entry for all of it, and it can't wait for a job without spending.

## Consequences

- Evidence is what the session itself ran. Work that agents proved has to be proved once more, which the model is told.
- The model that works also writes the tests. The second model catches an early or careless claim, and not a deceiving one.
- A goal in words that nothing can show, such as "the code is nice", tends to end in a question to the owner after three claims.
- The second model is the `summarizer` role, which can be the same model as the working one. It then judges with other instructions and without the conversation. When it can't be asked, the goal pauses.

## Related

[Goals](../tech/goals.md) · [Wakes](../tech/wakes.md) · [ADR-0122](0122-servo-pushes-and-merges-for-the-owner.md)
