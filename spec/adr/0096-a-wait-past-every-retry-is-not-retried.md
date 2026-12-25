---
type: Architecture Decision Record
title: "ADR-0096: A wait longer than every retry left is not retried"
description: A request whose Retry-After is longer than all the waits still ahead of it fails at once and says so, which replaces the part of ADR-0050 that cut any wait to 60 seconds and retried.
tags: [spec, adr, providers, protocol]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0096: A wait longer than every retry left is not retried

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0050](0050-accepted-review-risks.md)

## Context

[ADR-0050](0050-accepted-review-risks.md) accepted, as part of `COR-18`, that a `Retry-After` above the 60s ceiling is cut to
it and the request retried. A subscription endpoint then answered a spent monthly limit with a 429, a `Retry-After` of
1,463,171 seconds, and an error type of its own (`GoUsageLimitError`), so the `insufficient_quota` rule did not see it. Servo
would have spent five minutes on six attempts that could not succeed. Until the last one failed it showed only
`Retrying, attempt 1`, because `model.retry` did not carry the reason.

## Decision

- After a failed attempt, compare the endpoint's wait with the ceiling times the attempts left. A longer wait ends the request
  at once, and the failure's message says what wait was asked for. A shorter one is still cut to the ceiling and retried.
- `model.retry` gains two optional fields: `message`, the reason in the words `model.error` uses, redacted the same way, and
  `max_attempts`. The schema version stays 6, because an older log reads without them.

## Alternatives Considered

- **Never retry a wait above 60s.** Simpler, but a limit that resets in 61 to 300 seconds is one Servo gets through today.
- **Match each provider's error type.** Every new name would be missed until someone met it. The wait is a number that the
  endpoint already sends. The [planned error kinds](../tech/provider-apis.md#errors) still name a spent limit where it is known.
- **A setting for the ceiling.** Nobody has asked for one, and the default would be the same.

## Consequences

- With the default policy, a first failure is retried when the wait is 5 minutes or less, and a fifth when it is 60s or less.
- An endpoint that sends a longer wait than it needs is no longer retried.
- The error stays `http_status` with its status, so `is_retryable` still says that a later try could work.

## Revisit When

- An endpoint sends long waits that it does not mean, or a [backup model](../tech/provider-setup.md#backup-models) needs the
  wait as a field on `model.error` rather than in its message.

## Related

[ADR-0050](0050-accepted-review-risks.md) · [Providers](../tech/providers.md) · [Protocols](../tech/protocols.md)
