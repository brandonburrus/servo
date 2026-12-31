---
type: Architecture Decision Record
title: "ADR-0173: The owner can have the open session read"
description: /reflect here reads the session that the owner is in at once, also while reflection is off. Everything else of reflection still runs only by itself.
tags: [spec, adr, plugins, memory]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# ADR-0173: The owner can have the open session read

**Status**: Accepted
**Date**: 2026-12-31
**Deciders**: @brandonburrus
**Amends**: [ADR-0159](0159-reflection-runs-by-itself-and-is-set-up-on-a-page.md)

## Context

Reflection reads a session hours after its last message, and nobody can start it. The owner uses it now and wants one exception: to have it look at the session that they are in, at once, and at no other.

## Decision

1. **`/reflect here` reads the open session at once**, without the rest that a round waits for.
2. **It works while `reflection.auto` is off**, and leaves it off. Who types it has asked for this one pass.
3. **Everything else holds as in a round**: the choice of the model, the daily limit, the kinds of changes, the evidence, and what waits for the owner.
4. **It runs beside the conversation**, which says in one notice what came of it. The model of the session is not told.
5. **Nothing else can be started by hand**, neither a round nor a pass over another session.

## Alternatives Considered

- **Only with reflection on.** One rule fewer. It keeps the owner from trying it on one session before all of them are sent.
- **Ask before the text is sent.** It goes to a provider that had it already, or to a model that the owner chose, and they just asked for it.
- **Let the model of the session reflect itself.** It has everything in view. It would bring its own words as evidence, fill the conversation, and miss the checks that code makes of each quote.

## Consequences

- A session can be read in the middle of its work, when a correction may still be taken back. What comes later is read later, and can correct a memory.
- The daily limit can be used up by the owner's own requests, and rounds wait for the next day then.

## Related

[Reflection](../tech/reflection.md#the-open-session)
