---
type: Architecture Decision Record
title: "ADR-0132: Editors reach Servo through a translator that holds no session"
description: servo acp turns the Agent Client Protocol into the messages of servo rpc, so an editor's session is an ordinary one, only the owner trusts a project, and the MCP servers that an editor sends become commands for that session.
tags: [spec, adr, surfaces, protocol, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0132: Editors reach Servo through a translator that holds no session

**Status**: Proposed
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0025](0025-mcp-client.md)

## Context

Zed, the JetBrains IDEs, and other editors show agents through the Agent Client Protocol (ACP). The editor starts a program, sends messages on its standard input, and draws
the conversation itself. It also asks the program to do things that Servo has rules for: open a folder it has not trusted, start MCP servers, and
stop when the editor goes away.

Sessions run in [hosts](../tech/detached-sessions.md) of their own, and [`servo rpc`](../tech/rpc.md) already opens them for an app, asks about trust, and gives the
conversation as blocks.

## Decision

1. **`servo acp` translates between ACP and the messages of `servo rpc`**, in one process. It holds no session and has no rules of its own for trust or for a lost client.
2. **Only the owner trusts a project.** The editor's own trust is no answer. An editor that can show a form asks. In one that cannot, the session is refused with the command to
   run in a terminal.
3. **The editor's MCP servers become `mcp-<server>` commands**, through the same plugin as configured ones. They count as the owner's unless a project's file names them, last no longer than the session's host, and are in no
   file.
4. **Quitting the editor leaves the session running**, as losing a terminal does.
5. **ACP version 1 only.** Version 2 waits until Zed offers it to everyone.
6. **Servo's own message types, checked in tests against the official schema crate.** The released program gains no dependency.
7. **No entry in the public ACP registry before Servo 1.0**, since breaking changes are still common.

## Alternatives Considered

- **A frontend plugin over the SDK's sessions**, as the first design had it. The session would end with the editor, could not be open in a terminal too, and would need the rules for trust and blocks a second time.
- **The official ACP library.** It brings its own connection and task handling and many crates, for a few dozen messages.
- **Opening an untrusted project without its configuration** when the editor has no form. The owner chose the refusal: a session that quietly lacks the project's rules is harder to notice than an error.
- **Passing the servers' tools to the model as tools.** It breaks [ADR-0001](0001-single-bash-tool-progressive-disclosure.md), and every request would carry them all.
- **Asking about each server that the editor sends.** It would ask about every one that the owner set up themselves. Only those that a project names need it.
- **Running commands in the editor's terminal.** It looks native, and is outside the sandbox and the permission rules.
- **Supporting both ACP versions.** Version 2 still changes, and is behind a flag in Zed.

## Consequences

- **An editor can start programs through Servo** outside the sandbox: whatever it sends as an MCP server. It could already start any program as the owner. One that a
  project's file names for the editor is held to [the promise](../SECURITY.md#what-servo-promises) for a project's servers: a sandboxed command may not write that file, and the server
  needs approval of its exact definition. This covers the files that Servo knows, and an editor that reads another one is a gap.
- **`servo rpc` gains [a few things](../tech/editors.md#what-servo-rpc-gains)**, which any app can use.
- **The editor draws the questions.** Servo decides their words and what counts as a yes, and nothing about how they look.
- **ACP has no word for work that no message started**, so an editor may show Servo as idle while it works.

## Revisit When

- ACP version 2 is out of preview in Zed.
- Servo 1.0 is released.

## Related

[Editors](../tech/editors.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0025](0025-mcp-client.md) · [ADR-0001](0001-single-bash-tool-progressive-disclosure.md)
