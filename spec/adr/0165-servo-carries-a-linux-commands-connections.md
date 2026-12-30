---
type: Architecture Decision Record
title: "ADR-0165: Servo carries a Linux command's connections"
description: A command in the Linux sandbox that may reach some ports only has a network of its own, and Servo's program runs beside it as a helper that carries connections over a socket file.
tags: [spec, adr, sandbox, security, linux]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0165: Servo carries a Linux command's connections

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus

## Context

With an `allowlist` a command may reach only Servo's [broker](../tech/executors.md#macos-containment), and a job only listens
on the ports that it names. The macOS profile says so by address. Linux has nothing alike: the network of a command is that of the
computer, or one of its own with nothing in it ([ADR-0164](0164-bubblewrap-holds-commands-on-linux.md)).

## Decision

1. **A command that does not have the open network has a network of its own.** What it may reach comes over a socket file that
   only its view shows.
2. **Servo decides at its end of that file.** A connection names a port, and Servo takes it there only when it is the broker's or
   on `sandbox.network.connect`. So a command that uses the file itself gets no further than the helper does.
3. **The helper is Servo's own program**, started inside of the sandbox with an argument that nobody else uses. It listens on
   those ports in the command's network. A program with the plugin calls `servo_agent_plugin_sandbox::enter()` before all
   else, and gets an error at the first port when it does not.
4. **Servo listens for a job**, on the loopback address only, whatever address the job listens on.

## Alternatives Considered

- **Landlock's rules for ports.** They need Linux 6.7, know ports and no addresses, so that port 443 of any host would be open,
  and leave UDP out.
- **`pasta` or `slirp4netns`.** Another package to install, and a whole network to filter instead of a few ports.
- **`socat` as the helper.** Another package too, and one that cannot let Servo decide.
- **Handing the listening sockets of the command to Servo.** No helper would run, but it takes a library that Servo does not have.

## Consequences

- A command with an `allowlist` starts about 10 ms later. One with the open network, the default, has no helper.
- The command sees the helper among its processes, and can end it, which closes its own network.
- What a command leaves running loses the network when the command ends, as it loses its place at the broker on macOS.

## Related

- [Linux containment](../tech/executors.md#linux-containment), `F39`,
  [ADR-0087](0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md)
