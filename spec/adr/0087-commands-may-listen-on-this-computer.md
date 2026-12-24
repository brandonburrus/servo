---
type: Architecture Decision Record
title: "ADR-0087: Commands in the sandbox may listen on this computer"
description: A sandboxed command may open a port that this computer can reach. Servo ends one that others could reach, and connecting to a local port needs an entry in config.
tags: [spec, adr, sandbox, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0087: Commands in the sandbox may listen on this computer

**Status**: Proposed
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0015](0015-macos-containment-policy-and-egress.md)
**Builds on**: [ADR-0084](0084-the-web-interface-signs-in-with-a-key.md)

## Context

By default a sandboxed command has no network, not even on this computer. So a dev server cannot open its port, and there is
nothing for a [browser](0086-a-browser-the-model-drives-asks-for-each-site.md) to show. Until now the owner had to open the
whole network, or run the server outside the sandbox.

Seatbelt was tried on macOS 26.6. A rule for `localhost` lets a program listen, and it holds for a program that listens on
every address or on the one of the network as well: such a server answered at the computer's network address. The rule is
looked at when a program starts to listen, and not when somebody connects, so no other rule helps. A rule against one port
does hold, for every way of writing the address.

## Decision

1. **Every sandboxed command may listen**, in the modes `off` and `allowlist`, without a question. `sandbox.network.listen`
   turns it off.
2. **Servo ends a server that others could reach.** It looks once a second at what a session's commands listen on.
3. **Connecting to this computer stays refused**, except for the ports in `sandbox.network.local_ports`, which only the
   user's own config can set.
4. **Servo's own port is refused both ways**, always.

## Options Considered

- **Asking once for each port.** The owner knows what listens. It asks about something that every web project does.
- **Leaving it as it was.** No new way in or out. The browser would be of little use by default.
- **Letting such a server run**, with a warning or with the macOS firewall alone. Simpler. The firewall is off on many
  computers, and a sandbox without a network should not have one.
- **Connecting to every local port.** Tests that call their own server would work. So would reaching a database, Docker, or
  another project, and many of those have no password.

## Consequences

- Dev servers work in the sandbox, when they listen on this computer only. Some listen everywhere unless told otherwise,
  so the message says how.
- **`off` is no longer without a way out.** A program that listens can hand what it knows to whatever on this computer
  asks it, a page in the owner's own browser included. A package that is out to steal needs a partner there. Before, it
  needed the owner to say yes.
- For up to a second, and as long as nobody looks, a server can be reached from the network.
- A test that starts a server and calls it still needs its port in config, or a run outside the sandbox.
- Servo's own port needs a rule in every mode, and not only in `open`.

## Revisit When

- macOS can hold a program to this computer.
- Another executor can, such as one with a network of its own on Linux.
- Owners turn `listen` off.
