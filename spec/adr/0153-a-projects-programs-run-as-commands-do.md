---
type: Architecture Decision Record
title: "ADR-0153: A project's MCP servers and hooks run as the model's commands do"
description: The programs that a trusted project names get the sandbox and the environment of the model's commands. The owner's config can let one out.
tags: [spec, adr, sandbox, security, mcp, hooks]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0153: A project's MCP servers and hooks run as the model's commands do

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0025](0025-mcp-client.md)

## Context

The programs that a project's config names ran with the owner's full rights once the owner had trusted the project and approved the server.
An approval covers what the config says, and a program is more than its line in a config. The first step of
[the security position](../SECURITY.md#when-servo-may-interrupt) is to contain a thing before asking about it.

## Decision

1. **A trusted project's stdio MCP servers and command hooks get the limits of the model's commands**, through the same executor,
   also where no session is open.
2. **They get the environment of commands.** A hook gets the few variables that every hook gets. A server gets what its definition adds.
3. **The owner can let one out**, by naming the project's folder and the server or program in their user config. A project cannot.
4. **Without an executor they do not run.** Nothing falls back to the owner's rights.
5. **Trust and approval stay as they are.** Linux has no sandbox yet, and a server is still given what its definition says.
6. **The owner's own servers and hooks, and those of an installed Agent Plugin, do not change.** Remote servers and HTTP hooks start no program.

## Alternatives Considered

- **Approve the contents of the program too.** A script loads other files, and `npx` or `python` loads many, so a check of one file
  says little and asks often.
- **Close the files of approved programs to commands.** They are often part of the code that the owner wants changed.
- **Ask each time something changed.** It would be asked about often, and nearly always answered yes.
- **Confine every server, the owner's too.** Many need logins or a socket that the sandbox closes, and the owner chose them.

## Consequences

- A project's server that needs a closed file, a socket such as Docker's, or a write outside the project stops working on macOS until the owner lets it out.
  The error names the setting.
- A server that relied on a variable of the owner's shell has to name it in `env`.
- What the owner lets out has their full rights again, and whatever changes it later has a part in them.

## Related

- [MCP client](../tech/mcp.md#containment) · [Hooks](../tech/plugin-system.md) · [Security](../SECURITY.md)
