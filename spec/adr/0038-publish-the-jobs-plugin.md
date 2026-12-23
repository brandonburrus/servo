---
type: Architecture Decision Record
title: "ADR-0038: Publish the jobs plugin"
description: Publish servo-agent-plugin-jobs because the default CLI links it as a built-in plugin, keeping it FSL-1.1-MIT and letting the workspace manifests define its place in the published order.
tags: [spec, adr, plugins, releases]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T00:00:00Z" }
---

# ADR-0038: Publish the jobs plugin

**Status**: Accepted
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md)
**Builds on**: [ADR-0036](0036-session-owned-background-jobs.md) · [ADR-0042](0042-published-set-from-manifests.md)
**Amended by**: [ADR-0040](0040-user-hooks-and-mcp-elicitation.md)

## Context

Background jobs (`F33`, [ADR-0036](0036-session-owned-background-jobs.md)) ship
as the built-in `servo-agent-plugin-jobs` crate. `servo-agent` depends on it
unconditionally, so `cargo publish -p servo-agent` refuses to upload a package
whose dependency is neither on crates.io nor published. The plugin depends only
on the SDK and is FSL-1.1-MIT like the other non-SDK crates.

## Decision

Publish `servo-agent-plugin-jobs` because the default CLI links it as a built-in
plugin.

- **Published set:** `servo-agent-plugin-jobs` sets `publish = true` and stays
  FSL-1.1-MIT under the `servo-agent` prefix. The SDK remains the only MIT
  crate; the test-only crates stay `publish = false`. The workspace manifests
  define the published set and its dependency order, and
  `scripts/publish-plan.py` derives both from `cargo metadata`
  ([ADR-0042](0042-published-set-from-manifests.md));
  `servo-agent-plugin-jobs` depends only on the SDK, so the planner places it
  before `servo-agent`.
- **No catch-up special case:** the release tooling reads the manifests, so the
  next release publishes jobs before the CLI that requires it. Versions already
  in the sparse index remain skipped on reruns.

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
- **Why rejected:** The planner orders every published crate by its path
  dependencies, so the manifest entry alone places jobs before the CLI.

## Consequences

- **Easier:** `cargo install servo-agent` installs a binary with background job
  support, and publishing no longer fails on missing `servo-agent-plugin-jobs`.
- **Easier:** The published set and its order come from the manifests, so adding
  or changing a published crate needs no central list edit.
