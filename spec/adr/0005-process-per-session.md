---
type: Architecture Decision Record
title: "ADR-0005: One process per session, no daemon"
description: One process per session, with no daemon.
tags: [spec, adr]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# ADR-0005: One process per session, no daemon

**Status**: Accepted
**Date**: 2026-12-08
**Deciders**: @brandonburrus
**Amended by**: [ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md)

## Context

Servo has several surfaces: a CLI/TUI now, a desktop app and possibly ACP and a web UI in later milestones. They all need to run sessions, and the CLI and desktop should share sessions. One option is a long-running daemon owning all sessions. The other is to make each session its own process with state on disk.

## Decision

Each running session (with its children) lives in one `servo` process: the TUI, `servo run`, or a serve frontend spawned by the desktop app. Sessions are shared through the on-disk store, and an exclusive file lock ensures a single writer.

## Alternatives Considered

### Always-on daemon
- **Pros**: Sessions outlive every client. Several clients can watch one session live. One place for caches and connections.
- **Cons**: Lifecycle management (start, upgrade, crash recovery, version skew between client and daemon). A single crash domain for all sessions. A local service with access to everything is a bigger attack surface.
- **Why rejected**: No current or planned requirement needs sessions to outlive clients, and the daemon's cost lands first.

### Process per session (chosen)
- **Pros**: Crash isolation per session. No version skew, because the client spawns its own core. Upgrades take effect on the next session. Trivial for evals (`servo run` in a container).
- **Cons**: Two clients cannot write the same session concurrently, and live viewing from a second client needs a follow-mode reader (read-only tail of `events.jsonl`). Per-process startup cost. Background jobs die with the session.

## Consequences

- **Easier**: The desktop app spawns a serve frontend per session over the planned session RPC and reuses the CLI's store.
- **Harder**: Cross-session features (a global job list, notifications when a session finishes) must read the store, not ask a server. A listing takes no lock, so it can meet a session it cannot read: it reports that session and lists the rest, which scopes store damage to the session that has it rather than to the whole command.
- **Follow-ups**: Lock semantics and read-only open; a follow-mode reader if the desktop needs live views of CLI sessions.

## Revisit When

- The desktop app needs sessions that keep running after every window closes (the PRD's reopen trigger).
- Multi-client live collaboration on one session becomes a requirement.

## Related

[Tech spec: Process model, Data](../tech/agent-loop.md#process-model) · [ADR-0003](0003-fixed-loop-drivable-sessions.md)
