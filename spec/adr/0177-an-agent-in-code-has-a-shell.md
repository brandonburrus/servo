---
type: Architecture Decision Record
title: "ADR-0177: An agent in code always has a shell"
description: "With nothing set, bash in an agent built in code is a real shell that the sandbox holds to an empty folder, and the developer's tools are commands in it. No agent is without a shell."
tags: [spec, adr, sdk, sandbox, permissions, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# ADR-0177: An agent in code always has a shell

**Status**: Accepted
**Date**: 2026-12-31
**Deciders**: @brandonburrus
**Amends**: [ADR-0170](0170-agents-in-code-run-servo-over-rpc.md)

## Context

ADR-0170 let `bash` in an agent run nothing but the agent's commands until the developer opened a shell. Built like that, a tool could not be piped into another, which is what one `bash` tool is for ([ADR-0001](0001-single-bash-tool-progressive-disclosure.md)).
Even with a shell, a tool in a pipe was refused unless every line was allowed, since only a line that was one call of a tool ran by itself.

The owner said on 2026-12-31 that the tools have to act as regular commands in a shell, that this was the point of the harness, and that there should always be a shell.

## Decision

1. **With nothing set, `bash` is a real shell** in an empty folder of the session, without a network, held by the sandbox. This is so for `Agent` and `AgentLoop`.
2. **Every line runs in that shell without a question.** In a workspace and in a shell without a sandbox, a program that does more than read asks.
3. **The developer's tools need no yes in any part of a line**, unless they were made to ask. Then each call asks, wherever it comes from.
4. **There is no mode without a shell.** The executor that ran only an agent's commands, the `read` command, and their texts for the model are gone.
5. **Where the sandbox cannot run, the session does not open.** The error names what is missing. A program in a container of its own can say `.unsandboxed()`, and the container holds the shell.

## Alternatives Considered

- **No shell by default**, as before. It runs in every container and gives a stranger the least. It takes away what models do best with commands.
- **A shell by default, and a mode without one.** It would be the narrowest choice for strangers. It is a second way for `bash` to work, with its own tool description, refusals, and commands to keep, for a tool that is no longer what it says.
- **No shell where the sandbox cannot run, a shell elsewhere.** The agent would work on the developer's computer and lose its pipes in the container, with nothing said.
- **Pipes between the agent's own commands, without a shell.** A second, smaller shell to write and keep safe, and still no `jq`.

## Consequences

- **Every agent needs a sandbox or a container of its own.** In a container without user namespaces only `.unsandboxed()` works, which opens all that the program can reach.
- **A stranger can run the system's programs** in an empty folder without a network, and use the processor. The guide says so.
- **A tool cannot have the name of a word that the shell answers itself**, such as `test`.

## Related

- [Agents in code](../tech/agent-sdk.md#what-bash-can-reach)
- [Permissions](../tech/permissions.md)
