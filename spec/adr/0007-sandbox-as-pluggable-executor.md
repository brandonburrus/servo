---
type: Architecture Decision Record
title: "ADR-0007: Sandboxing is a pluggable executor; OS-native by default, Docker optional"
description: Sandboxing as a pluggable executor, OS-native by default.
tags: [spec, adr]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }
---

# ADR-0007: Sandboxing is a pluggable executor; OS-native by default, Docker optional

**Status**: Accepted
**Date**: 2026-12-08
**Deciders**: @brandonburrus
**Amended by**: [ADR-0164](0164-bubblewrap-holds-commands-on-linux.md)

## Context

The model's only tool runs arbitrary bash, so containment is the main security control. The terminal MVP ships unsandboxed (like FreeHand) to reach dogfooding sooner, so no milestone before containment depends on a sandbox being present. Containment arrived with macOS containment (`F35`), implemented by the base `sandbox` plugin with the `macos` executor; see [ADR-0015](0015-macos-containment-policy-and-egress.md). Linux containment (`F39`) and a container executor (`F40`) follow. Persistent shells, background jobs, and hosted commands all spawn processes, and every one of those spawns must be contained the same way.

## Decision

Process spawning goes through an `Executor` trait, a spawn primitive with process-group signalling. The core ships `none` (no sandbox). Config selects one with `sandbox.mode`. Sandboxes are executor plugins: the base `sandbox` plugin starts with the `macos` executor (macOS `sandbox-exec`, workspace-write profile, network off by default, escalation on denial planned in `F36`) in `F35`, named `seatbelt` while planned in this ADR; Linux and Docker (loop on the host, bash in a container) in `F39` and `F40`.

## Alternatives Considered

### Docker-first sandbox
- **Pros**: Strong isolation, and the same on every OS. Reproducible environments.
- **Cons**: Requires Docker Desktop on macOS. File I/O on bind-mounts is slow. Toolchains have to be installed in the image. Startup latency per session.
- **Why rejected** (as the default): Too much friction for the daily-driver use case. It is kept as an optional executor for `F40`.

### No sandbox, approvals only
- **Pros**: The simplest option. Nothing breaks from policy.
- **Cons**: Approval fatigue, and prompt injection can still run anything the owner approves by habit.
- **Why rejected**: Approvals are a complement to containment (escalation), not a replacement.

### Sandbox inside the bash tool (hard-coded)
- **Pros**: Fewer abstractions.
- **Cons**: Jobs, persistent shells, and hosted commands would each need their own sandbox wiring. Backends cannot be swapped.
- **Why rejected**: It violates the "every feature is a plugin" principle and invites gaps.

### Pluggable executor (chosen)
- **Pros**: One choke point for every spawn. Backends can be swapped per platform or per session. Docker can coexist with OS-native sandboxes.
- **Cons**: `sandbox-exec` is deprecated by Apple (still functional and used by Codex and others) and may break in a future macOS. Executor implementations must faithfully emulate process-group signalling. Policy gaps can make the sandbox look safer than it is.

## Consequences

- **Easier**: Adding Linux (Landlock/seccomp or bubblewrap) or Docker means writing a new plugin, with no core change.
- **Harder**: Sandbox denials must be recognized from command output to drive escalation. Hosted commands run in the session process, outside the sandbox, so each command is responsible for its own policy.
- **Follow-ups**: Seatbelt profile generation landed in `F35` as the `macos` executor ([ADR-0015](0015-macos-containment-policy-and-egress.md)); denial detection and escalation UX in headless mode, `--approve`, are `F36`; the Linux backend choice is `F39`.

## Revisit When

- Apple removes or breaks `sandbox-exec` in a macOS release the owner uses.
- A sandbox escape or policy gap is found that the executor boundary cannot close.
- Hosted commands become a meaningful bypass path, for example a plugin command that writes outside the workspace by design.

## Related

[Tech spec: Executors and sandboxing, Security](../tech/executors.md#executors-and-sandboxing) · [ADR-0001](0001-single-bash-tool-progressive-disclosure.md)
