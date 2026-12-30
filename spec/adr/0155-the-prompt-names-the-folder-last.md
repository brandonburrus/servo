---
type: Architecture Decision Record
title: "ADR-0155: The system prompt names the folder last"
description: The environment comes after every other block of the system prompt, with a cache marker before it, so sessions and agents in other worktrees share the cached rest.
tags: [spec, adr, core, providers]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0155: The system prompt names the folder last

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus

## Context

A provider's prompt cache goes by the start of a request. The system prompt named the folder in its first block, before the project's
`AGENTS.md`, its rules, its skills, and the commands. So a new session or agent in a second worktree of a project shared
almost nothing with the first, though all of that was the same. The owner wants every avoidable cache miss gone.

## Decision

1. **The environment is a block of its own, `core.environment`,** after every contribution and what an agent is told about itself. Only the
   closing line is after it. A base from an agent's definition replaces it, as it did before.
2. **In `markers` mode the part before it is marked on its own.** Such a provider caches only up to a marker, so an earlier folder
   in the same block would still cost the whole prompt. `ModelRequest.shared_prompt` is the number of bytes, `messages` and `chat_completions` write the
   system prompt as two marked texts there, and `model.request` records it for a replay.
3. **No new encoder version.** A request without the number encodes to the bytes it always did, and so does every request in a log from before.
   A new version would have cost every session under way its cache once.
4. **An agent that copies its parent's prompt marks the same place,** read from the parent's log.

## Alternatives Considered

- **The folder in the first message.** A compaction would drop it, and the prompt is where the model looks for it.
- **The closing line before the environment as well.** It is a few words, and as the last line it is what the model reads just before the
  conversation.
- **A marker only at the shared part.** Between it and the first message the rest would be paid for in full on each request that finds nothing later.

## Consequences

- Two system markers, the one at the end of the previous request, and the last one make four, which is the most Anthropic takes. There is no room for another.
- A provider caches nothing below its smallest length, 512 to 4,096 tokens by model, so on Claude a project with short instructions gains nothing.
- From GPT-5.6 on, the cache key keeps conversations apart, so there only an agent, which has its parent's key, gains.
- A session from before this keeps the prompt it has until that is written anew.
- The budget of the base no longer covers the environment.

## Related

- [Agent loop](../tech/agent-loop.md#system-prompt), [providers](../tech/providers.md), [ADR-0154](0154-a-session-keeps-its-prompt-in-another-folder.md), `F210`
