---
type: Architecture Decision Record
title: "ADR-0142: A session keeps its system prompt and tells the model what changed"
description: A reload or resume that finds a new skill, agent, command, or context file puts the difference in one message, so the prompt cache and Claude's earlier thinking stay.
tags: [spec, adr, core, plugins, sdk]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0142: A session keeps its system prompt and tells the model what changed

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Builds on**: [ADR-0076](0076-the-prompt-states-nothing-that-changes-by-itself.md)
**Amended by**: [ADR-0159](0159-a-command-can-come-to-a-running-session.md)
**Amends**: [ADR-0101](0101-a-change-made-in-a-session-applies-at-once.md)
**Amended by**: [ADR-0154](0154-a-session-keeps-its-prompt-in-another-folder.md)

## Context

The system prompt lists skills, agent definitions, and commands, and holds the context files. A resume and a reload rendered it again, so one
new skill gave every session that was opened later another first message. A provider caches a request by its beginning, so each of those
sessions paid once for its whole conversation at the full price. On Claude the loss lasted: a thought goes back only after the conversation it
was made in, so all earlier thinking was left out from then on.

## Decision

1. **A session keeps the prompt it has.** A reload or a resume renders a new one and compares the two part by part.
2. **What differs goes into one message**, a quiet `developer.message` right before the next one the model reads. It names what is new, what
   changed, and what is gone. Context files and rules that always apply are included, whole. It says that it wins over the system prompt.
3. **The person is not told.** Nothing they asked for behaves differently. `/inspect` shows the message.
4. **The prompt is written anew when there is nothing left to keep**: once the first reply the last request carried is compacted or edited out,
   when the cache markers, the encoder, or the `bash` definition change, and when the session has another folder. The messages about changes are then dropped.
5. **What the model knows is read from the log.** The prompt's parts are stored with it by hash, and so are those each message told. A message that an edit took out
   no longer counts, so what it said is told again.
6. **An open session looks for changes when it did before**, at a reload and at a resume, and not by itself.

## Alternatives Considered

- **Render again and pay.** Simple, and the system prompt is where instructions weigh most. The cost comes back with every edit, in every session.
- **The lists in the first message instead of the prompt.** Only their place changes: an edit there breaks the same prefix.
- **Claude's `role: "system"` messages.** They weigh more than user text, which is what a developer message is on `messages`. Other providers have no
  such thing, and it needs a new encoder version. It stays open for the case that models give the message too little weight.
- **Write the prompt anew at a model switch.** The other model has no cache of it. But Claude models can read each other's thinking, which this would lose.
- **Sessions that watch the folders.** ADR-0101 turned that down, since a half-finished edit would reach a running session.

## Consequences

- A changed `AGENTS.md` is in the conversation twice until a compaction, once out of date. The message says which one counts.
- A change that reverses a rule reaches the model with less weight than a system prompt has, most of all on Claude.
- A new Servo with other words in its base prompt does not change a session that is under way until its prompt is written anew.
- A session from before this keeps no parts, so the first resume that finds a difference still writes its prompt anew.
- A plugin whose block names things one by one should say which ([`PromptBlock::with_entries`](../tech/plugin-system.md)). A block that does not is told again whole.

## Related

- [Agent loop](../tech/agent-loop.md#a-prompt-that-changes), [protocols](../tech/protocols.md), `F210`
