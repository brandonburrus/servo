---
type: Architecture Decision Record
title: "ADR-0158: A note in memory is followed, and permits nothing"
description: The model is told to follow a note that bears on the task, unless the user or the project now says otherwise, and to save what the user says in passing. A note still permits nothing.
tags: [spec, adr, plugins, memory]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0158: A note in memory is followed, and permits nothing

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0123](0123-memory-is-the-owners-and-the-model-keeps-it.md)

## Context

[ADR-0123](0123-memory-is-the-owners-and-the-model-keeps-it.md) gave a note no more authority than an agent's answer. The model read that the notes carry
none of the user's authority, and that it should check one before relying on it.

In the [evals](../tech/quality.md) of 2026-12-30 with `deepseek-v4.1-flash`, the session that was told a fact in passing saved it in 4 of 15 tries. In one of the later sessions the
model read the right note and threw it out, because it had no authority.

## Decision

1. **The model is told to save what the user says that will still hold next time**, also when it is said in passing: a fact, a preference, or a decision.
2. **A rule of the project is saved too**, and the user is told that a context file is the place for one that everybody has to follow. The help used to say that such a rule is not to
   be saved, and most sessions that opened it to save one gave up there.
3. **In a longer session Servo reminds the model to save**, with the message that comes after 8 requests without a save, and at most twice. It is on unless `memory.remind` is `false`.
4. **A note that bears on the task is followed**, unless the user or the project now says otherwise.
5. **A note permits nothing.** It keeps the `report` role, is said not to be a message from the user, and changes no permission. The reviewer of `auto` does not take it for the user's words.

## Alternatives Considered

- **Leave the words as they were.** Safer against a false note, and memory then rarely does what it is for.
- **Follow only the notes that the user wrote or approved.** Nearly all notes are the model's, so little would change.

## Consequences

- A false note that a page or a file got saved is followed more readily. What stands in the way is that the help forbids saving one, that the transcript shows
  each save, and that `/memory` undoes it. `approve: model` has the owner look at each first.
- In a run of the same tasks, short sessions carried a fact over in 34 of 60 tries without the second point and in 52 with it. Long ones did in 9 of 15 without the reminder and in 15 with it.
- The reminder leads to a needless note now and then, 4 in 25 sessions.
- The words of the command list and of the notes change, so a session that was open misses its prompt cache once.

## Related

- [Memory](../tech/memory.md), [SECURITY.md](../SECURITY.md)
