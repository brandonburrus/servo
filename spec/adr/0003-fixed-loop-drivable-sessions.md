---
type: Architecture Decision Record
title: "ADR-0003: Fixed agent loop with hooks and a drivable session API"
description: A fixed agent loop with hooks and a drivable session API.
tags: [spec, adr]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# ADR-0003: Fixed agent loop with hooks and a drivable session API

**Status**: Accepted
**Date**: 2026-12-08
**Deciders**: @brandonburrus
**Amended by**: [ADR-0102](0102-hooks-that-steer-the-model.md)

## Context

Servo must gain subagents, `/btw`, context management, dynamic workflows, and plugin-delivered spend limits and compaction, with zero changes to the loop after the terminal MVP (a PRD success metric). Plugins therefore need enough power over execution to build these features, while the loop must stay small enough to reason about, test, and keep crash-safe.

## Decision

We keep one fixed loop in `servo-core`. Plugins influence it only through ordered hooks (modify, stop, or deny), a context policy, providers, and executors. Plugins can also **create and drive sessions** through `SessionHandle` (`send`, `subscribe`, `interrupt`, `spawn_child`, `fork`), the same API every frontend uses.

## Alternatives Considered

### Swappable loop (a `Loop` trait plugins can replace)
- **Pros**: Unlimited flexibility, for example planner/executor loops or tree search.
- **Cons**: Crash recovery, event invariants (tool-call/result pairing), and the inspector all depend on loop behavior, and each replacement loop would have to reimplement them. Plugins written against one loop break under another.
- **Why rejected**: The flexibility is not needed for any planned feature. Multi-agent patterns come from driving several standard sessions.

### Hooks only, no session API
- **Pros**: The smallest API surface.
- **Cons**: Subagents, `/btw`, and workflows need to start and steer other conversations. Hooks cannot do that, so those features would land in the core.
- **Why rejected**: It fails the zero-loop-change metric for the features already planned.

### Fixed loop + hooks + drivable sessions (chosen)
- **Pros**: The loop stays one well-tested state machine. Multi-agent features compose from sessions. Frontends and plugins share one API, so the TUI being a plugin is real, not nominal.
- **Cons**: The session API is a large, stable surface to maintain. Re-entrancy (a command driving its own session) must be explicitly forbidden. Hook ordering by priority can surprise when two plugins mutate the same request.

## Consequences

- **Easier**: The desktop `serve` protocol is a 1:1 mapping of the session API. Plugins and frontends are tested the same way.
- **Harder**: Any feature needing a new kind of step inside a turn has to be expressed as a hook point (an additive API change) or as a command.
- **Follow-ups**: Hook fault isolation (timeouts, disable on panic); a re-entrancy guard; child session storage layout.

## Revisit When

- Two or more planned features cannot be built without loop changes (the PRD's reopen trigger for a swappable loop).
- A hook point is added more than once per milestone to work around the loop's shape.

## Related

[Tech spec: Agent loop, Session API](../tech/agent-loop.md#agent-loop) · [Plugin system: Session API](../tech/plugin-system.md#session-api)
