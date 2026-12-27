---
type: Architecture Decision Record
title: "ADR-0103: Plugins are installed as packages in the formats of other agents"
description: Servo installs Agent Plugins and Claude Code packages, approved by content, updated only on request or after a delay, and parks its own external plugin protocol.
tags: [spec, adr, plugins, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0103: Plugins are installed as packages in the formats of other agents

**Status**: Proposed
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0002](0002-compile-time-plugins-then-jsonrpc.md)

## Context

[ADR-0002](0002-compile-time-plugins-then-jsonrpc.md) planned plugins from other people as programs that speak a protocol of Servo's.
Nobody has written one, and the one use at hand was a slash command. Meanwhile people publish plugins as folders of skills, MCP
servers, and hooks, for Claude Code and in the Agent Plugins standard, and Servo runs each of these parts already.

## Decision

- **Servo installs packages in both formats and defines none.** A package's commands load, but Servo gets no commands of its own
  outside packages.
- **The protocol of ADR-0002 is parked** until something needs it that packages and MCP servers do not cover. Compiled-in plugins
  stay as they are.
- **The owner installs, never a project.** Approval shows what runs and is bound to the content.
- **Updates come by hand, or by themselves when the owner turns that on**, and only once Servo has known a version for some days.
  A commit can be pinned by its whole SHA.
- **A package's hooks may refuse and never approve**, and its programs get only the variables that the owner granted.

[Plugin packages](../tech/plugin-packages.md) has the contract.

## Alternatives Considered

### A format of Servo's own
- **Pros**: no translation, and it could hold everything Servo has.
- **Why rejected**: nobody publishes in it.

### Only the standard
- **Pros**: one written specification, open to all.
- **Why rejected**: most plugins today are in Claude Code's format, and Claude Code does not read the standard.

### Stay some versions behind, not some days
- **Pros**: simple to say.
- **Why rejected**: many plugins have no versions, and whoever took over a repository can publish several in a minute.

### Update by default
- **Pros**: fixes arrive.
- **Why rejected**: it runs code that nobody approved. The owner decides that.

### Follow `allow` from a hook
- **Pros**: what both formats say.
- **Why rejected**: installing a package would hand over the owner's permissions.

## Consequences

- **Easier**: what people already publish can be used, and a Servo user needs no Rust to share something.
- **Harder**: two formats that others change have to be followed, and a part that Servo lacks has to be named, not dropped.
- **Harder**: a package may work less well here than where it was written. Hooks for file-editing tools never fire.
- **Harder**: a server that has to start in the project, as Claude Code starts it, does not work.
- **Limit**: the delay does not help against a bad version that is fixed and not removed.

## Related

[MCP client](../tech/mcp.md) · [ADR-0025](0025-mcp-client.md) · [ADR-0040](0040-user-hooks-and-mcp-elicitation.md) · [ADR-0102](0102-hooks-that-steer-the-model.md)
