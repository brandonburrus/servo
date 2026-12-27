---
type: Architecture Decision Record
title: "ADR-0119: A call that would leave a process behind is not run"
description: Where the job command exists, a model's call that uses nohup, or & without a later wait or kill, is refused and pointed at job start.
tags: [spec, adr, jobs]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0119: A call that would leave a process behind is not run

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0036](0036-session-owned-background-jobs.md)

## Context

A process that a model starts with `nohup` or `&` goes on after its call, and after the session. Servo does not list it, keep its log, wake
the model when it ends, or stop it. `job start` does all four, and the tool's own text used to recommend `nohup`.

## Decision

1. **A call that runs `nohup` is not run**, and neither is one that ends with something in the background. `&` is fine when a `wait` or a
   `kill` comes later in the line.
2. **The model is told what to write instead**: `job start`, or `wait`.
3. **It holds only for the model's calls, and only where `job` exists.** Without that command there is nothing better to point at.
4. **The line is read, not searched.** Permissions already read a line as bash does, so an `&` in quotes, a URL, or a redirection is nothing.
   A line that cannot be read whole may still `wait`, so it is refused only for `nohup`.

## Alternatives Considered

- **Only say so in the prompt.** Models know `nohup` better than any command of Servo's, and one that slips through is never cleaned up.
- **Turn the call into a job.** A line often does more after the `&`, such as asking the server it started, and a job has no such second half.
- **Kill what a call leaves behind.** The model would believe that its server runs.

## Consequences

- A model can still leave a process behind through a script, or a program that detaches itself. This is guidance, not containment.
- A refused call costs one round.

## Related

- [Bash tool](../tech/agent-loop.md#bash-tool)
- [Jobs plugin](../tech/plugin-system.md)
