---
type: Architecture Decision Record
title: "ADR-0038: Publish the jobs plugin as the sixteenth crate"
description: Publish servo-agent-plugin-jobs because the default CLI links it as a built-in plugin, keeping it FSL-1.1-MIT and publishing it between checkpoints and the CLI.
tags: [spec, adr, plugins, releases]
status: draft
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T00:00:00Z" }
---

# ADR-0038: Publish the jobs plugin as the sixteenth crate

**Status**: Proposed
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md)
**Amended by**: [ADR-0040](0040-user-hooks-and-mcp-elicitation.md)

## Context

Background jobs (`F33`, [ADR-0036](0036-session-owned-background-jobs.md)) ship
as the built-in `servo-agent-plugin-jobs` crate. `servo-agent` depends on it
unconditionally, so `cargo publish -p servo-agent` refuses to upload a package
whose dependency is neither on crates.io nor published. The plugin depends only
on the SDK and is FSL-1.1-MIT like the other non-SDK crates.

## Decision

Publish `servo-agent-plugin-jobs` as the sixteenth crate.

- **Published set:** `servo-agent-plugin-jobs` sets `publish = true` and stays
  FSL-1.1-MIT under the `servo-agent` prefix. The SDK remains the only MIT
  crate; the test-only crates stay `publish = false`.
- **Order:** `scripts/publish-crates.sh` publishes
  `servo-agent-plugin-jobs` after `servo-agent-plugin-checkpoints` and before
  `servo-agent`. The plugin depends only on the SDK, so it can wait until every
  other plugin is published without delaying the CLI. The release skill and
  `spec/tech/quality.md` carry the same sixteen-crate list.
- **No catch-up special case:** the skill and script are updated together, and
  the next release publishes jobs before or alongside the CLI that requires it.
  Versions already in the sparse index remain skipped on reruns.

## Alternatives Considered

### Keep the jobs plugin unpublished and fold it into the CLI

- **Pros:** No published-set change.
- **Cons:** The model-facing job command and `/jobs` would stop being a
  removable plugin over the SDK, or the CLI would publish without a default
  feature it links.
- **Why rejected:** The plugin boundary is part of the F33 design, and the CLI
  links the plugin in its default install.

### Publish jobs before every other plugin

- **Pros:** Jobs only depends on the SDK.
- **Cons:** The order differs from the CLI's composition table without reducing
  wait time for dependents.
- **Why rejected:** Publishing jobs after the other plugins and before the CLI
  keeps the list easy to audit and still satisfies the dependency graph.

## Consequences

- **Easier:** `cargo install servo-agent` installs a binary with background job
  support, and publishing no longer fails on missing `servo-agent-plugin-jobs`.
- **Harder:** There are sixteen crates in the published set to track in release
  tooling and metadata.
