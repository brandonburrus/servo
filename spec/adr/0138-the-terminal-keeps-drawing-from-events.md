---
type: Architecture Decision Record
title: "ADR-0138: The terminal keeps drawing from events, and a test holds it to what apps show"
description: Blocks stay the form that apps get of a conversation. The terminal goes on turning events into its own view, and both are held to the same words for saved sessions.
tags: [spec, adr, cli, desktop]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0138: The terminal keeps drawing from events, and a test holds it to what apps show

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md)

## Context

ADR-0082 has the session's host turn events into [blocks](../tech/rpc.md#the-conversation-as-blocks), and every surface draw those, the
terminal included once it is a client. Blocks are built, and apps use them. Seen from the terminal, they leave out what it draws: the colors
of a command's output, and the output that it reads from a saved file. It needs the events beside them in any case, for the queue, the
questions, and the agents.

Speed was no reason either. In a session of 3,000 turns, turning events into the terminal's view did not show in the profile of opening it.
Over 90% of the time went to the session's host, before there was anything to draw.

## Decision

1. **The terminal keeps its own rules** for turning events into what it draws.
2. **Apps get blocks**, as before.
3. **What a person reads of a session is written down** for the log of every release and for one with each kind of line
   (`core/tests/fixtures/said`). A test of blocks and one of the terminal compare with it. Where a line stands may differ for what Servo
   says of itself, and an app also notes a changed model, effort, mode, budget, or name.

## Alternatives Considered

- **Move the terminal to blocks.** One set of rules. But it would be a large rewrite of the main view that nobody sees, with both forms of the
  conversation in one screen.
- **Give blocks everything the terminal draws.** Every app would then receive raw terminal output that it has to make safe itself.

## Consequences

- A new kind of event has to be handled in two places. The tests show it only once a session with it is among those written down.
- The words themselves are shared where they can be, in `sdk/src/telling.rs`.

## Related

[servo rpc](../tech/rpc.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md)
