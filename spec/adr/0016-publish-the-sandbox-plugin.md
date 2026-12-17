---
type: Architecture Decision Record
title: "ADR-0016: Publish the sandbox plugin as the sixth crate"
description: Publish servo-agent-plugin-sandbox alongside the ADR-0013 crates because the CLI links it unconditionally.
tags: [spec, adr]
status: draft
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-17T00:00:00Z" }
---

# ADR-0016: Publish the sandbox plugin as the sixth crate

**Status**: Proposed
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md)

## Context

[ADR-0013](0013-publish-the-secrets-plugin.md) published
`servo-agent-plugin-secrets` as the fifth crate because the CLI links it as a
built-in plugin unconditionally, so `servo-agent` has a path dependency a
registry package cannot resolve unless the plugin is also on crates.io. The
macOS containment feature (`F35`) added the second compiled-in plugin,
`servo-agent-plugin-sandbox`, and the CLI links it the same way through
`servo-agent-plugin-sandbox.workspace = true`. `cargo publish -p servo-agent`
refuses to upload while that dependency is not published, and the plugin is
FSL-1.1-MIT like the other non-SDK crates, so it belongs in the published set.

## Decision

Publish `servo-agent-plugin-sandbox` as the sixth crate, keeping the
`servo-agent` prefix, the FSL-1.1-MIT license, and its own `LICENSE.md`.

- **Published set:** `servo-agent-plugin-sandbox` sets `publish = true`. The
  five ADR-0013 crates stay published with the same names and licenses; the SDK
  remains the only MIT crate. The sandbox plugin depends only on
  `servo-agent-sdk`, and its dev-dependencies are published crates.
- **Order:** `scripts/publish-crates.sh` publishes `servo-agent-sdk`,
  `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`,
  `servo-agent-plugin-sandbox`, then `servo-agent`. The plugin depends only on
  the SDK, so it publishes after the other SDK-only plugin and before the CLI
  that consumes it. The release skill checks the same six crates in the
  crates.io sparse index.
- **Release procedure:** the local release flow in
  [ADR-0014](0014-local-releases-with-the-release-skill.md) is unchanged; only
  its crate list and count move from five to six. No Trusted Publisher or
  GitHub secret is needed.
- **Fixtures and tests:** the plugin exposes no test-only Cargo feature, and
  its dev-dependencies are published crates. The unpublished
  `servo-agent-e2e` crate keeps depending on it without making the published
  crate depend on anything unpublished.

## Alternatives Considered

### Make the sandbox plugin an optional CLI feature

- **Pros:** Keeps the published crate count lower and removes the path
  dependency when the feature is off.
- **Cons:** The `macos` executor is the default on macOS and part of the
  shipped binary; making it optional changes the CLI surface that ADR-0015
  decided and still leaves a feature-gated dependency to package when enabled.
- **Why rejected:** The default build links the sandbox plugin, so
  `cargo install servo-agent` must be able to resolve it.

### Fold the sandbox plugin into `servo-agent-core`

- **Pros:** No sixth crate to publish.
- **Cons:** Moves platform-specific sandbox implementation into the harness
  core and breaks the rule that capabilities arrive as removable plugins
  depending only on the SDK.
- **Why rejected:** The plugin boundary keeps the executor removable and keeps
  core independent of the sandbox plugin.

### Keep it out of `scripts/publish-crates.sh` and publish it by hand

- **Pros:** No script change.
- **Cons:** `servo-agent` fails to publish when the sandbox plugin is missing
  from the index, and the release skill checks only five crates.
- **Why rejected:** Every published dependency of the CLI belongs in the
  ordered publish sequence and the release checks.

## Consequences

- **Easier:** `cargo install servo-agent` resolves the sandbox plugin from
  crates.io, and the release script waits for its index entry before publishing
  the CLI.
- **Harder:** There are six crates to publish and six held in step on each
  version bump; adding another default built-in plugin means repeating this
  ADR.
- **Follow-ups:** `S213` and `S452` carry the six-crate list; `S213` publishes
  the sandbox plugin between the secrets plugin and the CLI.

## Revisit When

- The sandbox plugin stops being a default dependency of `servo-agent`.
- The plugin splits into platform-specific published crates or leaves the
  default published set.

## Related

[ADR-0007](0007-sandbox-as-pluggable-executor.md) · [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0015](0015-macos-containment-policy-and-egress.md) · [Tech spec: Quality gates and release](../tech/quality.md#rollout-and-observability) · [Roadmap: F81](../ROADMAP.md)
