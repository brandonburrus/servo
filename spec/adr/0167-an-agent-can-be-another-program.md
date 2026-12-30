---
type: Architecture Decision Record
title: "ADR-0167: An agent can be another program"
description: The owner's own Claude Code or Codex can work as an agent of a session, with its own loop, tools, and sandbox, after a question that says what Servo doesn't guard.
tags: [spec, adr, agents, permissions]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0167: An agent can be another program

**Status**: Proposed
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0056](0056-subagents-are-background-jobs.md), once accepted

## Context

A Claude or ChatGPT plan pays for work only in the tools of that company, and a second tool finds other mistakes. An agent of Servo's is a child session: it runs Servo's loop, its commands go through the one `bash` tool, and the executor's
sandbox and the owner's permission rules hold for them. Claude Code and Codex have their own loop, tools, and sandbox, so none of that holds for them.

## Decision

1. **An agent can be a program** instead of a child session, for Claude Code and Codex only. It is a job like any agent, and its answer comes back the same way.
2. **The fixed loop stays** for everything that is a Servo session. A plugin still adds no loop: the program runs outside Servo.
3. **The owner says yes in each project first**, to words that name what Servo doesn't guard there. The model can't. After that, each start is asked about or reviewed as a command is.
4. **Servo runs the program as the owner installed it**, passes no option that loosens it, and never handles its sign-in.
5. **Where Servo promises to enforce something, it refuses these agents** in place of pretending: `--read-only` and limits.

## Alternatives Considered

- **Leave it to `bash`.** `claude -p` in a command works today for an owner who allows it. It runs in Servo's sandbox, where its sign-in and its own sandbox are not expected to work, its questions reach nobody, and it is not listed or continued as an agent.
- **The ACP adapters.** One protocol for both, but another program to install, and the one for Claude is built on an SDK that Anthropic wants used with API keys.
- **Their models behind Servo's loop.** The sandbox and the rules would hold. Anthropic doesn't allow it with a plan. OpenAI does, and [ChatGPT plans](../tech/chatgpt-plans.md) cover that.

## Consequences

- One kind of agent is outside the sandbox and the permission rules. The question, the list, and the docs say so.
- Budgets don't cover what these agents use.
- Changes in either program's protocol can break this between releases of Servo.

## Related

- [Claude Code and Codex as agents](../tech/program-agents.md), [Subagents](../tech/subagents.md), `F223`, `F219`
