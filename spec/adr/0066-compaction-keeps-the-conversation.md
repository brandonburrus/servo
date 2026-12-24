---
type: Architecture Decision Record
title: "ADR-0066: Compaction keeps the conversation and asks the summarizer directly"
description: Compaction summarizes the work between messages by default, asks the summarizer without a child session, and folds in the conversation only when that is needed or asked for.
tags: [spec, adr, plugin, context]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0066: Compaction keeps the conversation and asks the summarizer directly

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amends**: [ADR-0019](0019-model-managed-context-by-edits-and-priority-selection.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md)

## Context

Compaction replaced everything before the last turn with one summary. That lost
what the person had asked for in their own words and what the model had answered,
although most of a long context is neither: it is tool calls and their output.

The summary was written by a child session. A child is a directory, a log, a
prompt, and a budget of its own for one request without tools, and starting it
put `started session <id>` on the screen. Its limits were separate from the
session's, so what it spent was not counted there
([ADR-0029](0029-publish-the-budgeting-plugin.md), accepted limit 2).

## Decision

**Two strategies, `per_message` by default** (`compaction.strategy`).

- `per_message` splits what comes before the last turn at every user and
  developer message and writes one summary for the work in each stretch. The
  messages stay, and so does the reply a stretch ended with.
- `full_window` writes one summary of everything before the last turn, as before.

**The strategy is chosen before anything is asked.** `per_message` gives way to
`full_window` when removing all the work would leave more than 7/8 of the
automatic threshold, and the conversation is at least a tenth of the context. This
needs a known window and a token count no edit has followed. A strategy named on
the command line (`/compact messages`, `/compact full`) never gives way.

**One request for each stretch, four at a time.** Nothing is committed until every
answer has arrived or been given up on. The summaries that arrived are used and
the rest of the work stays as it was.

**A summary stays a user message.** [ADR-0019](0019-model-managed-context-by-edits-and-priority-selection.md)
shows it under `[summary of earlier context]`, and its text says it describes the
assistant's own work.

**A plugin can ask the summarizer directly.** `SessionOps::ask_summarizer` sends
one request to the summarizer role, with no tools, through the session's retries
and redaction. The session logs the reply's usage as `model.side_request`, which
`servo usage` and budgets read. It is a request and never a turn.

**A plugin can say something is running.** `session.progress` is broadcast and
never logged, so a crash cannot leave a resumed session with a compaction running.

**Automatic compaction starts at 90%, not 80%**, and the model is warned at 85%,
not 90%. The model gets a chance to choose what goes before Servo does.

## Alternatives Considered

### Provider batch APIs
- **Pros**: half the price at some providers.
- **Cons**: an answer can take up to 24 hours, and each provider has its own API.
- **Why rejected**: a person or a turn is waiting for the compaction.

### One request that returns every summary
- **Pros**: one request.
- **Cons**: the reply has to be split reliably, one failure loses all of them, and
  a long session may not fit the summarizer's window.
- **Why rejected**: separate requests fail separately.

### Summaries as assistant messages
- **Pros**: the work was the assistant's.
- **Cons**: some endpoints in thinking mode reject an assistant message without
  its reasoning, and a summary has none.
- **Why rejected**: it would fail on models people use.

### Try `per_message`, then `full_window` if it freed too little
- **Pros**: the size is measured rather than estimated.
- **Cons**: pays for summaries that are then folded into another.
- **Why rejected**: the estimate is enough to choose.

### Keep the child session and hide it
- **Pros**: no new SDK call.
- **Cons**: several children for each compaction, each with a directory and a log.
- **Why rejected**: nothing about one request needs a session.

## Consequences

- **Easier**: the model keeps the conversation word for word, and a compaction
  leaves no session behind.
- **Changed**: `model_request` hooks no longer see the summarizer's request, as
  they do not see a title's. The host's redaction still applies.
- **Changed**: the summarizer has no budget of its own. What a compaction used counts
  against the session's limits, and those above it, once each answer is in. No limit
  is asked before a compaction, so one can pass it.
- **Harder**: `per_message` frees less, so a session of long messages folds sooner
  or compacts more often. Every compaction misses the provider's prompt cache.
- **Unchanged**: the last turn is never compacted, so one very long turn can still
  fill the window.
- The 2 KiB minimum for a stretch, four requests, 7/8, and a tenth are starting
  guesses, kept as named constants.

## Related

[Tech spec: Plugin system](../tech/plugin-system.md) · [Protocols](../tech/protocols.md) · [ADR-0056](0056-subagents-are-background-jobs.md)
