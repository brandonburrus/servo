---
type: Architecture Decision Record
title: "ADR-0116: What a session used outlives it"
description: Deleting a session keeps its token counts in one file of Servo's home, with nothing that was said, so that totals do not fall when sessions are removed.
tags: [spec, adr, sessions, storage, budgeting]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0116: What a session used outlives it

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus

## Context

Reports are made from the logs of stored sessions. Deleting one takes its cost out of every total, and a
`servo run --no-session` never appears in one. For someone who runs Servo from scripts that can be most of the bill. The storage limit can also delete
sessions by itself.

## Decision

1. **Deleting a session keeps its counts**, in one line of `<servo home>/usage/kept.jsonl`: the ID, the folder, and the day, model, and tokens of
   each request. Nothing that was said is kept.
2. **Every way to delete does this**, `--no-session` included.
3. **Core writes it**, before the session goes. The session's own log wins while it exists.
4. **There is no setting.** Deleting the file forgets it, and the documentation says so.

[Usage records](../tech/usage-records.md#usage-that-outlives-its-session) is the full contract.

## Alternatives Considered

- **Keep sums by day and model.** Smaller, and it could not be priced again: prices can depend on the size of a request, and they change.
- **Keep the cost as it was.** It would need no prices later. A model without a price then would stay without one, and one report would mix two ways of pricing.
- **Write every request to one file as it happens.** Deletion would need no step of its own. Two records of each request can disagree, and the log
  is the one that a resume trusts.
- **Leave `--no-session` out.** It says that no session is kept, and none is. Leaving it out keeps the largest gap for scripts.

## Consequences

- Deleting a session leaves a trace: that one existed, in which folder, when, and what it used.
- Totals no longer fall when sessions are deleted, and the question before a deletion says so.
- The file only grows. It is far smaller than the logs it replaces.
- What was deleted before this is built stays missing.

## Related

[Storage](../tech/storage.md) · [Session library](../tech/session-library.md#deleting) · [Runs that are not saved](../tech/visibility.md#runs-that-are-not-saved) · `F189`
