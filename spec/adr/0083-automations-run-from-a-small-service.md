---
type: Architecture Decision Record
title: "ADR-0083: Automations run from a small service that holds no session"
description: Times and checks are watched by one small program that launchd or systemd starts only while an automation is on, each run is an ordinary detached session, and what was approved is bound to its content.
tags: [spec, adr, automation, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0083: Automations run from a small service that holds no session

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amended by**: [ADR-0104](0104-an-automation-can-use-auto.md)
**Builds on**: [ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)

## Context

The owner wants work to start by itself: at a time, when something happens on the machine or on GitHub, or when a script finds
something. Servo has no process that outlives its sessions, on purpose. ADR-0062 left room for a small one for this.

## Decision

1. **One small service waits for times and runs checks.** launchd or systemd starts it, only while at least one automation is on.
2. **It starts sessions and holds none.** A run has its own host, with the owner's rules and sandbox, and outlives the service.
3. **Everything that is not a time is a check**: asked again and again, answering with items that have an ID. Servo ships four, and
   a script can be another.
4. **An automation is a file in the owner's Servo home.** A project cannot bring one. The model can propose one, and only the owner turns it
   on. What was approved is a digest, so any change turns it off.
5. **What started a run is never the owner speaking**, and a run is never approved by itself.
6. **Dispatch is one question with a fixed set of answers**, not a session with commands.

## Alternatives Considered

- **Only the system's scheduler**, with an entry for each automation. No service of Servo's. It cannot run a check every few minutes without starting
  Servo each time, remembers nothing between, and keeps no line or daily limit.
- **A cloud service.** It would run while the machine is off. The code, the keys, and the sandbox are on the machine.
- **Waking a session from inside itself**, on a timer. The conversation grows with each run, and one that was led astray goes on being so.
- **Webhooks from the start.** Something would have to be reachable from the internet. The owner left it for later.

## Consequences

- **There is now a process that runs without a surface.** It is small, says so when it is installed, and can be seen in `servo doctor`.
- **Asking again and again is late by up to its interval**, and uses the network when nothing has happened.
- **A script that the model wrote runs unwatched.** The sandbox, the page that shows it whole, and the digest are what stand in the way. On Linux the first
  is missing until `F39`.

## Revisit When

- Something the owner needs cannot wait for the next check. That is the case for a webhook.
- Automations should run on a machine that is always on, which `servo rpc` over SSH (`F137`) brings closer.

## Related

[ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) · [ADR-0062](0062-a-session-has-its-own-host.md)
