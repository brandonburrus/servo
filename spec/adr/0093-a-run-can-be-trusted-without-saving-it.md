---
type: Architecture Decision Record
title: "ADR-0093: A headless run can be trusted without saving it"
description: servo run --trust trusts a project's current content for one run and its agents, writes nothing to the trust store, and approves no MCP server.
tags: [spec, adr, cli, config, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0093: A headless run can be trusted without saving it

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0017](0017-project-trust-store.md)

## Context

[ADR-0017](0017-project-trust-store.md) makes every headless surface refuse a project that is not trusted and whose
config needs it. The only way on is `servo trust grant`, which is saved. A CI job has no use for a saved grant, and an
owner who runs one task in a repository may not want to keep one.

## Decision

`servo run --trust` answers the trust question for that run, as the owner would in the terminal.

- It covers the project's content as read when the run starts. The run's agents inherit the answer, and so does a
  worktree that the run makes, while its trusted files are the same.
- Nothing is written to `trust.json`, also not for that worktree.
- The project's MCP servers still need `servo mcp approve`, and user-only keys stay user-only.
- It is refused under `SERVO_BASH`, as `servo trust` is.

## Alternatives Considered

- **`servo trust grant` in the script, then `revoke`:** leaves the grant behind when the script stops between the two.
- **An environment variable:** would be inherited by every command below it, and is easy to leave set.
- **A config key that trusts every project:** a decision about one project would become one about all.

## Consequences

- **Easier:** a workflow needs no step before `servo run`, and a single look leaves nothing behind.
- **Harder:** a run can be trusted while `servo trust status` says that the project is not. The run says so in a line on stderr.

## Related

[ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) · [ADR-0072](0072-linked-worktrees-inherit-trust.md) · [Tech spec: Starting and resuming sessions](../tech/starting-sessions.md#--trust) · [Roadmap: F172](../ROADMAP.md)
