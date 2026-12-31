---
type: Architecture Decision Record
title: "ADR-0174: A question can wait while the model works"
description: "ask-user --later asks without holding the command open. The answer comes as a message, is recorded in the log, and still approves nothing."
tags: [spec, adr, sessions, frontends]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# ADR-0174: A question can wait while the model works

**Status**: Proposed
**Date**: 2026-12-31
**Deciders**: @brandonburrus
**Amends**: [ADR-0035](0035-owner-questions.md)

## Context

An answer to `ask-user` is the output of the command that asked ([ADR-0035](0035-owner-questions.md)). So the command, and with it the model, waits for as long as the owner takes, also when most of the work doesn't depend on the answer. Models
avoid that by not asking, or by guessing. The owner chose on 2026-12-31 that the model can ask and go on.

## Decision

1. **`ask-user --later` returns at once**, and the question waits in the session.
2. **Its answer is a message**, given before the next model request, or in a turn that it starts in an idle session.
3. **The answer is in the log**, redacted, because the model's context is rebuilt from it. For a question that holds its command open, nothing changes.
4. **It has no more authority than before.** It approves nothing, and nothing that goes by what the owner typed counts it. It is an event of its own for that reason.
5. **The question belongs to the session and not to the call.** The end of the call, the turn, or the process doesn't close it.
6. **Only an answer of the owner answers it.** No time and no recommended choice does.

## Alternatives Considered

- **Running `ask-user` as a job, with a wake.** A job has no owner, and a job's output is a file. The model would have to look for the answer, and a wake holds only facts that Servo knows.
- **Asking in the reply and ending the turn.** This works today, and stops the work, which is the problem.
- **Taking the recommended choice after a time.** The model would act on a decision that nobody made, and the log would call it the owner's.
- **Treating the answer as an ordinary message.** The question's words are the model's. "Yes" to them could then pass for the owner's own request where the [reviewer](../tech/auto-permissions.md) goes by those.

## Consequences

- The model can do work that the answer makes useless. The help says when to use it.
- The log holds answers for the first time apart from command output, so the redactor has to run before they are written, and a secret that it doesn't know stays there. The log gets a new schema version.
- Surfaces need a place for a question that isn't in front.
- A question can be answered long after it made sense, so the model can take one back.

## Related

- [Questions of the model](../tech/questions.md), [Detached sessions](../tech/detached-sessions.md), `F233`
