---
type: Architecture Decision Record
title: "ADR-0109: An edit that the owner makes in an app keeps the project's trust"
description: When the owner changes a project's settings, agents, or MCP servers in an app, Servo stores the new digest if its own write is all that changed.
tags: [spec, adr, config, security, desktop]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0109: An edit that the owner makes in an app keeps the project's trust

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md)
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)
**Amended by**: [ADR-0124](0124-reflection-edits-memory-and-proposes-the-rest.md)

## Context

Trust covers a project's exact content, so any change to `.servo.json` or an agent definition ends it. The [Mac
app](../tech/mac-app.md#settings) lets the owner change both. Each change would then be followed by a question about whether to trust
what they had just written, and a question asked that often is answered without reading.

## Decision

1. **A write that the owner makes in an app keeps the project trusted.** This is `config.set` and `config.unset` with `scope: "project"`, and
   `agents.write` and `agents.delete` for a project, all of [`servo rpc`](../tech/rpc.md#about-servo).
2. **Only when that write is all that changed.** Just before it writes, Servo compares the project's digest with the trusted one. If they
   are the same, it stores the digest of the result. If not, it leaves trust as it is, and the next start asks.
3. **Only in a project that is trusted already.** Otherwise the call is refused with `untrusted` and writes nothing.
4. **An MCP server that the owner adds or changes this way is approved** for that exact definition, since they have just typed it.
5. **Only an app can do this.** The calls are not on a session's connection. What a command writes still ends trust, and one
   that starts `servo rpc` itself cannot store a digest, because the sandbox denies writes to the Servo home.

## Alternatives Considered

- **Ask again after each change.** Nothing new to get wrong, but it trains the owner to say yes.
- **Trust whatever is there after a write in the app.** Simpler, but a change that a command made a minute earlier would be trusted with it.
- **Keep what an app sets outside the repository.** It would not be shared with others who work on the project, which is the point of
  `.servo.json`.

## Consequences

- The owner sets a project's defaults, agents, and MCP servers without a question for each.
- `servo rpc` can extend trust, so what reaches it is what the owner did in the app and nothing that a page or a model says.
- Everybody else who works on the project is asked as before, since trust belongs to one person's Servo.

## Related

[ADR-0017](0017-project-trust-store.md) · [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) · [servo rpc](../tech/rpc.md)
