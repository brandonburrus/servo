---
type: Architecture Decision Record
title: "ADR-0115: Every request leaves a usage record, with an estimate when it was cut off"
description: Side questions and titles are recorded by their token counts, and a try that ended without the provider's count gets an estimate that reports and limits include.
tags: [spec, adr, sessions, budgeting, plugins]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0115: Every request leaves a usage record, with an estimate when it was cut off

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0029](0029-publish-the-budgeting-plugin.md) · [ADR-0032](0032-btw-plugin-and-ephemeral-forks.md)
**Amended by**: [ADR-0192](0192-what-servo-asks-for-itself-is-kept.md)

## Context

The owner asked whether `/usage` matches a provider's bill for someone who uses only Servo. It does not. A `/btw` question and
a session's title leave no record, and a request that was interrupted, failed, or tried again is one without tokens. A side question sends the whole
conversation, so it is not a small gap. [ADR-0032](0032-btw-plugin-and-ephemeral-forks.md) kept `/btw` out of the log on purpose, to leave nothing behind.

## Decision

1. **`/btw` questions and titles are recorded by their counts**, as `model.side_request` in the session they belong to. What was asked and
   answered stays out of the log.
2. **A try that ended without the provider's count is recorded as `model.unfinished`** with an estimate, unless Servo could
   not connect or the provider answered with an error.
3. **Reports and limits count both.** Reports say how much is estimated.
4. **Neither a side question nor a title is a request** in reports and limits, as a review is not.

[Usage records](../tech/usage-records.md) is the full contract.

## Alternatives Considered

- **Only say how many requests were cut off.** No number would be wrong. The total would still be low, and a limit would still miss a
  series of failing tries.
- **Count only what a provider reported before the end.** It is exact, but most APIs report nothing by then, and
  none reports the output.
- **Let the request finish in the background to get its count.** It would pay for a reply that nobody wants.
- **Put the estimate in `model.response`.** An interrupt before the first word has no reply to record, and a retry has none either.

## Consequences

- `/usage` can also be higher than the bill, where a provider does not charge for what was cut off.
- The log's schema version goes up, and an older Servo cannot open a newer session.
- A cost limit can be reached by side questions and by failing tries.
- The log shows that a side question was asked, and when.

## Related

[Agent visibility](../tech/visibility.md#usage) · [Protocols](../tech/protocols.md) · `F188`
