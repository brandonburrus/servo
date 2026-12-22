---
type: Architecture Decision Record
title: "ADR-0048: A faulting redaction hook does not deny a tool result, and schema v4 stores the reply inline"
description: "Corrects two statements in earlier records: at ToolAfter a faulting redaction hook continues behind the host redaction pass, and schema v4 records the parsed reply on model.response with reply_sha256 instead of a reply blob."
tags: [spec, adr, plugins, protocol, security]
status: stable
generated: { by: "claude-code/claude-sonnet-5-6", at: "2026-12-22T00:00:00Z" }
---

# ADR-0048: A faulting redaction hook does not deny a tool result, and schema v4 stores the reply inline

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0044](0044-unverified-review-leads-triage.md) · [ADR-0047](0047-canonical-content-blocks-and-protocol-v3.md)

## Context

Two accepted records no longer describe the build.

[ADR-0044](0044-unverified-review-leads-triage.md) says a faulting redaction
hook denies the tool result. `ToolAfter` has no deny verdict: its one answer is
`Continue`, and under
[ADR-0043](0043-hook-fault-policy-and-staged-events.md) a fail-closed hook at
such a point stays active, drops its changes, and lets the action continue.

[ADR-0047](0047-canonical-content-blocks-and-protocol-v3.md) says
`model.response` stores the reply in `reply_blob`. Schema v4 no longer writes
that blob.

## Decision

- **A faulting redaction hook does not deny a tool result.** At `ToolAfter` the
  fault is reported as `plugin.error`, the hook's changes are dropped, and the
  result goes on. The host's redaction pass, which runs after the hooks with the
  session's redactor and also when the turn was cancelled, is what redacts the
  committed result. The rest of ADR-0044's entry stands.
- **Schema v4 records the reply once, on the event.** `model.response` carries
  the parsed reply inline (`blocks`, `finish_reason`, `usage`) and
  `reply_sha256`, the SHA-256 of its canonical JSON; `reply_blob` is absent.
  Schema v1 through v3 logs keep their `reply_blob` (or `raw_blob`) reference
  and stay readable. `EVENT_SCHEMA_VERSION` is 4; the SDK `API_VERSION` stays 3.

## Consequences

- The committed tool result depends on the host pass, not on the hook. A secret
  only the hook would have caught is committed if the hook faults; today both
  use the same redactor.
- An older build refuses a v4 log as newer than itself.

## Related

- [ADR-0043](0043-hook-fault-policy-and-staged-events.md): hook fault policy.
- [Sessions](../tech/sessions.md): what a reply's record holds.
