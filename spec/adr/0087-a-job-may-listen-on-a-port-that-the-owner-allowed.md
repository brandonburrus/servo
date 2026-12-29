---
type: Architecture Decision Record
title: "ADR-0087: A job may listen on a port that the owner allowed"
description: A sandboxed job names its port and the owner is asked once. Only that job can listen there, a server that others could reach is ended, and connecting to a local port needs an entry in config.
tags: [spec, adr, sandbox, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0087: A job may listen on a port that the owner allowed

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0015](0015-macos-containment-policy-and-egress.md)
**Amended by**: [ADR-0149](0149-commands-read-servos-files-and-use-the-network.md)
**Builds on**: [ADR-0084](0084-the-web-interface-signs-in-with-a-key.md)

## Context

By default a sandboxed command has no network, not even on this computer. So a dev server cannot open its port, and there is
nothing for a [browser](0086-a-browser-the-model-drives-asks-for-each-site.md) to show. Until now the owner had to open the
whole network, or run the server outside the sandbox.

What the macOS sandbox can do was tried on macOS 26.6:

- A rule for `localhost` lets a program listen, also on every address, and such a server was reached at the computer's
  network address. The rule is looked at when a program starts to listen and not when somebody connects.
- A rule for one port holds: the program can listen there and on no other port.
- A sandboxed program that listens on `127.0.0.1` gets the connections of a server of the owner's that listens on every
  address at the same port.
- A program that leaves its process group and clears its environment can no longer be told apart from others.

The owner first chose to let every command listen without a question, and changed that when the last two were known.

## Decision

1. **A job names the ports it needs**, and only that job can listen there. No other command can listen.
2. **The owner is asked**, in every permission mode, for once, the session, or the project. Config can settle it.
3. **Only the model's own line counts.** What runs inside the sandbox cannot ask for a port, not even one that is allowed.
4. **A port that is in use is refused**, and Servo's own always.
5. **A server that others could reach is ended**, about a second after it began to listen.
6. **Connecting to this computer stays refused**, except for the ports that the user's own config lists.

## Alternatives Considered

- **Every command may listen, without a question.** Nothing to name. A package could take the place of a server of the
  owner's, stay reachable from the network where Servo could not find it, and hand what it knows to a page in the owner's
  own browser.
- **Naming the port without a question.** The same limits. The model alone would decide to open one.
- **Leaving it as it was.** No new way in or out, and little use for the browser.
- **Leaving exposed servers to the macOS firewall.** It is off on many computers, and a sandbox without a network should not
  have one.
- **Connecting to every local port.** Tests that call their own server would work. So would reaching a database, Docker, or
  another project, and many of those have no password.

## Consequences

- Dev servers work in the sandbox after one question for each project.
- Servo knows which server is the session's, because it gave it the port.
- **The server that was allowed is a way out.** It can hand what it knows to whatever on this computer asks it, a page in the
  owner's own browser included. The question is where the owner decides that.
- For about a second, a server that listens everywhere can be reached from the network.
- A test that starts a server and calls it still needs a run outside the sandbox, or its port in config and a job.
- A dev server that is started as an ordinary command fails, with a hint that says how to start it.

## Revisit When

- macOS can hold a program to this computer.
- Another executor can, such as one with a network of its own on Linux.
- Owners ask for commands of the same session to reach its servers.

## Related

[ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0084](0084-the-web-interface-signs-in-with-a-key.md) · [ADR-0086](0086-a-browser-the-model-drives-asks-for-each-site.md)
