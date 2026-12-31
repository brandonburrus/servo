---
type: Architecture Decision Record
title: "ADR-0168: Linux has a sandbox where one can run"
description: The sandbox is on by default on Linux where bubblewrap runs, Servo says so and goes on without one elsewhere, and refusals are read from the output of the command.
tags: [spec, adr, sandbox, security, linux]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0168: Linux has a sandbox where one can run

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus

## Context

The Linux sandbox ([ADR-0164](0164-bubblewrap-holds-commands-on-linux.md)) holds what the one on macOS does, but protects nobody who has to find it first.
Two things kept it from being the default. Bubblewrap is a package that not every system has, and that Ubuntu 24.04
and Docker do not let run. And on macOS a refused command is offered another run with more access, for which the system's log says what was refused.
Linux tells nobody that a mount refused a write.

## Decision

1. **`sandbox.mode` is `linux` when bubblewrap runs and nobody set the mode.**
2. **Where it cannot run, Servo starts without a sandbox** and says so in one line at each start, with the reason. `servo doctor` has the fix.
   Whoever set `linux` themselves gets an error instead, and whoever set `none` gets no line.
3. **Refusals are read from the output of the command**, and checked against what it was given: a path counts only when the sandbox does
   refuse it. A command that lies gains nothing, because it could have tried the same thing and been refused.
4. **What a grant opens is as narrow as on macOS**, and the same questions, rules, and hooks answer for it.

## Alternatives Considered

- **Refuse to start where bubblewrap cannot run.** Safest, but a first start on Ubuntu 24.04 or in a container would end in an error about a package.
- **Ask at the first start.** A question that most people would answer yes to in order to go on. A line at each start is harder to forget.
- **Watch the system calls** with `ptrace` or a seccomp listener. It would see each refusal, and slow each command down or take a second process with
  power over it.
- **Offer a rerun after every failure.** Most failures have nothing to do with the sandbox, so people would stop reading the question.

## Consequences

- An upgrade changes what commands on Linux can do. This is a breaking change.
- A command that hides its messages, or prints them in another language, is refused without an offer. The owner can run it in a terminal of their own.
- A session on a system without bubblewrap looks as it did before, but for the line.

## Related

- [Linux containment](../tech/executors.md#linux-containment), [Escalation on denial](../tech/executors.md#escalation-on-denial), `F39`,
  [ADR-0018](0018-sandbox-escalation-in-the-tool-path.md)
