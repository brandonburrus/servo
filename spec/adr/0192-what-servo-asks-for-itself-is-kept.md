---
type: Architecture Decision Record
title: "ADR-0192: What Servo asks a model for itself is kept beside the log"
description: The text and the answer of titles, summaries, goal checks, and side questions are files in the session's folder, which /inspect shows.
tags: [spec, adr, sessions, design]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-02T00:00:00Z" }
---

# ADR-0192: What Servo asks a model for itself is kept beside the log

**Status**: Accepted
**Date**: 2027-01-02
**Deciders**: @brandonburrus
**Amends**: [ADR-0032](0032-btw-plugin-and-ephemeral-forks.md) · [ADR-0115](0115-every-request-leaves-a-usage-record.md)

## Context

`/inspect` lists the requests that Servo makes beside the conversation with their counts only. Someone who did not write Servo cannot tell what such a request did or what
of theirs it sent. The text was left out on purpose, and `/btw` was made to leave nothing behind. The owner now wants to see what was sent, for side questions too.

## Decision

1. **The session's folder keeps what each such request said and what came back**, redacted, in a file named by the `req_id` of its record.
2. **The log stays as it is.** It has the counts, and nothing that is built from it reads the files.
3. **A `/btw` question is kept as well.** It is still not in the conversation, and no later request carries it.
4. **A request that carries the conversation keeps only what was added to it.** The log has the rest.

## Alternatives Considered

- **The text in the log.** Each reader of the log would carry it, and a summary's input repeats much of the conversation.
- **Build it again from the log**, as a request of the conversation is. A title's prompt could be, but a summary's input and a side question could not.
- **Keep all but `/btw`.** It would hold to the first promise, and leave one kind of request that nobody can look into. The owner chose otherwise.

## Consequences

- A side question leaves a trace: whoever can read the session's folder can read it, until the session is deleted.
- A compaction adds a file about as large as what it summarized. It counts toward the session's size.
- Sessions from before this have no text to show.

## Related

[What they said](../tech/usage-records.md#what-they-said) · [`/inspect`](../tech/surfaces.md) · `S1177`
