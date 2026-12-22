---
type: Architecture Decision Record
title: "ADR-0050: Review findings accepted as recorded risks"
description: "Six architecture findings, one part of a correctness finding, and one part of a build finding are left as they are, each with the reason and the event that reopens it."
tags: [spec, adr, architecture, quality]
status: stable
generated: { by: "claude-code/claude-sonnet-5-6", at: "2026-12-22T00:00:00Z" }
---

# ADR-0050: Review findings accepted as recorded risks

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus

## Context

The [code review](../CODE_REVIEW.md) raised more findings than are worth
fixing now. The ones below cost more than they return at this point. Leaving
them unrecorded would let each read as an oversight, or be fixed without the
reason that would justify it.

## Decision

Accept each of these as a known risk. A trigger reopens the finding; it does not
decide it.

| Finding | Accepted | Reason | Revisit when |
|---|---|---|---|
| `ARCH-28` | The generic slash commands (`/new`, `/resume`, `/model`, `/quit` and the rest) stay in `servo-agent-tui`, and some still read the process working directory. | Moving them means a new published crate that nothing else would use yet. | A second frontend, or a served session, needs them. |
| `ARCH-29` | There is no overlay seam: commands run inside the TUI loop behind one lock, with hand-rolled modal loops. | Rewriting the event loop costs more than the defects it has produced. | `S257` routes slash commands to a served surface, or a command freezes the screen in normal use. |
| `ARCH-30` | `@` mentions are written into the message text and parsed back, and a skill turn is recognised by its shape. A send carries attachments (`Input`), which covers the blocker the finding named. | A typed input with mentions and an origin is an additive log change no shipped feature needs. | A second surface has to show mentions or skill turns, or a parsed-back mention is wrong in a way a user sees. |
| `ARCH-40` | Plugins keep their own frontmatter splitters, directory walkers, containment checks, capped readers and argument parsers. | Shared helpers would widen the published SDK for code that is small and settled. | A defect has to be fixed in two copies, or another plugin needs a third. |
| `ARCH-42` | The MCP plugin keeps its fork of rmcp's reqwest client. | Removing it means moving the workspace to reqwest 0.13. | The next `rmcp` version bump, when the fork has to be re-diffed anyway. |
| `ARCH-27`, what is left | TUI commands and CLI verbs each format the same reports. | Sharing the renderers needs new SDK API. | A third surface needs a report, or two renderings disagree. |
| `COR-18`, one part | A `Retry-After` above the 60s ceiling is cut down to it and the request is retried, not failed. | This is deliberate: an hour-long hint is worth one maximum wait and no more, and the attempt limit bounds the cost. | A provider penalizes the early retry, or a turn's retries run out against such a hint in normal use. |
| `BLD-1`, what is left | The `Dependency audit`, `macOS`, and `Docs` CI jobs stay advisory: the ruleset on `main` requires only `Format`, `Lint`, `Test`, and `End-to-end`. | The owner decided on 2026-12-20 to leave them advisory ([section 9.1](../CODE_REVIEW.md#91-spec-drift)). | The owner decides otherwise; no other trigger was recorded. |

## Consequences

- The findings stay in the review as written; this record is the answer to them.
- The terminal UI is still the only frontend that registers the generic
  commands, so a second one starts without them.

## Related

- [ADR-0051](0051-stop-kind-and-plugin-cli-verbs.md) and
  [ADR-0052](0052-sdk-contract-shape.md): the findings that are being fixed.
- [Providers](../tech/providers.md): the retry policy.
