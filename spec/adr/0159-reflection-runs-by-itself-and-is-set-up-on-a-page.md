---
type: Architecture Decision Record
title: "ADR-0159: Reflection runs only by itself, and is set up on a page"
description: Nobody starts reflection by hand. It reads a session once its turn comes, with a model of the provider that had the session already, and the owner sets it up with /reflect setup.
tags: [spec, adr, plugins, memory, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0159: Reflection runs only by itself, and is set up on a page

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0124](0124-reflection-edits-memory-and-proposes-the-rest.md)
**Amended by**: [ADR-0173](0173-the-owner-can-have-the-open-session-read.md)

## Context

The first design let the owner pick a session on `/reflect` and asked before the text went to a provider. The owner tried a mock of it and saw no use in either: "Reflection should just happen in the
background automatically once a session is eligible. User shouldnt have to kick it off." They asked for a page to set the model and how often it runs, and want to use it for a while before others get it by default.

## Decision

1. **Nothing starts reflection by hand.** `/reflect` shows what came of the sessions that were read.
2. **It is off by default**, and one setting turns it on.
3. **Without a choice of the owner's, a session goes only to a provider that had it already**, or to the owner's own `model.summarizer`. So nothing has to be asked before it is sent. A chosen model gets every session, and the setup says so.
4. **`/reflect setup` sets it up**: on or off, the model, how often it looks, how long a session rests, and what it may cost a day. It takes the place of `/reflect auto`.
5. **The daily limit covers everything**, and a pass starts only when the most that all of it can cost fits. A model without a known price is not used.
6. **What came of a session is kept in its folder**, with the owner's words that it rests on, so deleting the session deletes them.

## Alternatives Considered

- **Keep a way to start it as well.** Useful to try it out. It is one more thing to explain, and the owner chose against it.
- **Always use one model that the owner names.** One provider for all sessions, and easy to say. It cannot run before they choose, and the text of a session goes to a company that may never have had it.
- **Read a session when it closes.** The lesson is there at once. Many are opened again soon, and would be read twice.
- **On by default.** The owner may decide so later. It costs money and sends text again, and nobody has measured yet how often a lesson is false.

## Consequences

- A lesson is there hours after the session, not at its end.
- Nothing is read while no Servo is open.
- A session on an expensive model whose provider has no smaller one that Servo knows is read by the expensive one, within the daily limit.
- Servo reads sessions that nobody asked it to read, once the owner has turned that on. It is how the owner has Servo act, as [ADR-0146](0146-the-model-or-the-user-acts.md) asks.

## Related

[Reflection](../tech/reflection.md) · [Memory](../tech/memory.md)
