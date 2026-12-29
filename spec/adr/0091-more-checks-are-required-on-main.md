---
type: Architecture Decision Record
title: "ADR-0091: The macOS, Docs, Spec, and CodeQL checks are required on main"
description: The ruleset on main now requires every CI check but the dependency audit, which replaces the part of ADR-0050 that left the macOS and Docs jobs advisory.
tags: [spec, adr, ci, quality]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0091: The macOS, Docs, Spec, and CodeQL checks are required on main

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0050](0050-accepted-review-risks.md)
**Amended by**: [ADR-0145](0145-main-tests-what-was-merged-together.md)

## Context

[ADR-0050](0050-accepted-review-risks.md) accepted, as `BLD-1`, that the `Dependency audit`, `macOS`, and `Docs` jobs were
advisory. The owner has since made more checks required in the ruleset on `main`, and no record said so.

## Decision

The ruleset on `main` requires `Format`, `Lint`, `Spec`, `Test`, `End-to-end`, `macOS`, `Docs`, and `CodeQL`. Only
`Dependency audit` stays advisory.

## Alternatives Considered

- **Leaving `macOS` and `Docs` advisory**, as ADR-0050 did. A break in the sandbox or in the docs could then be merged.
- **Requiring `Dependency audit` as well.** An advisory published overnight would stop every pull request.

## Consequences

- A pull request waits for the macOS job, the slowest one.
- [Quality](../tech/quality.md#testing-strategy) names the required checks and has to follow the ruleset.

## Revisit When

- A required job passes the 8 minute soft cap, or an advisory that the audit found was merged unseen.

## Related

[ADR-0050](0050-accepted-review-risks.md)
