---
type: Architecture Decision Record
title: "ADR-0172: Sessions can ask and message each other"
description: The model of one session can ask a copy of another, message it, and wait for it. A message is never the owner's word, and the stricter session's limits hold after it.
tags: [spec, adr, sessions, permissions]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# ADR-0172: Sessions can ask and message each other

**Status**: Accepted
**Date**: 2026-12-31
**Deciders**: @brandonburrus

## Context

The owner works in several sessions of one project at once, and carries decisions and news between them by hand. Agents don't cover this, because they belong to the session that started them. A model can't use
`servo session send`, which speaks as the owner. Each session has its own process, permission mode, and approvals ([ADR-0062](0062-a-session-has-its-own-host.md)), so a message could also carry a request from a strict session to a loose one.

## Decision

1. **The model gets a `session` command** with `ls`, `ask`, and `send`, and `wake` takes a session's ID.
2. **Asking and telling are two things.** A copy of the other session answers a question, without interrupting it and without a command.
3. **The model may send without being asked to.** The owner can narrow this to sessions they named, or turn everything between sessions off.
4. **A message is text from elsewhere**, never the owner's word, and the stricter of the two sessions' limits hold until the owner writes in the session that got it. The last reply that a wake brings is such a message.
5. **An exchange ends after 20 messages** without the owner, a number they can change.
6. **The project is the boundary**, and `--all` crosses it.

## Alternatives Considered

- **Only messages, with a question as one of them.** It costs the other session a turn, and changes its conversation for something that it knew already.
- **Reading the other transcript.** It needs no request, but fills the context of the one that reads, or misses what was decided earlier.
- **Trusting the receiving session's own limits.** A session in `auto` could have one in `all` do what it was refused.
- **Sending only when the owner asks.** The useful moment is often one that they haven't noticed. It is the setting `named`.
- **No limit, only budgets.** A budget is optional, and ends an exchange only after the money is spent.
- **A shared file of notes.** Memory holds lasting facts, and a file wakes nobody.

## Consequences

- A session in `all` can turn stricter for a while, and has to say so. An executor has to be tightened while a session runs, which nothing does today.
- Only a session that is open can be copied today, so asking a saved one needs a way of its own.
- A question to a session that rested for hours costs its whole conversation at full price.
- Two sessions can still agree on something wrong. The owner sees each message in both.

## Related

- [Messages between sessions](../tech/session-messages.md), [Wakes](../tech/wakes.md), [Detached sessions](../tech/detached-sessions.md), `F231`
