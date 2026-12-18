---
type: Architecture Decision Record
title: "ADR-0022: Publish the context files plugin as the ninth crate"
description: Publish servo-agent-plugin-context-files alongside the ADR-0020 crates because the CLI links it unconditionally.
tags: [spec, adr]
status: draft
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-17T00:00:00Z" }
---

# ADR-0022: Publish the context files plugin as the ninth crate

**Status**: Proposed
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0020](0020-publish-the-context-and-compaction-plugins.md)

## Context

[ADR-0016](0016-publish-the-sandbox-plugin.md) published
`servo-agent-plugin-sandbox` as the sixth crate, and
[ADR-0020](0020-publish-the-context-and-compaction-plugins.md) added the context
and compaction plugins as the seventh and eighth, because the CLI links a
built-in plugin unconditionally, so `servo-agent` has a path dependency a registry
package cannot resolve unless the plugin is also on crates.io. `F48` adds the
`context_files` plugin (`servo-agent-plugin-context-files`), which the CLI links
the same way, so `cargo publish -p servo-agent` would refuse to upload while it
is unpublished. The plugin is FSL-1.1-MIT like the other non-SDK crates and
depends only on `servo-agent-sdk`.

## Decision

Publish `servo-agent-plugin-context-files` as the ninth crate, keeping the
`servo-agent` prefix, the FSL-1.1-MIT license, and its own `LICENSE.md`.

- **Published set:** `servo-agent-plugin-context-files` sets `publish = true`.
  The eight earlier crates stay published with the same names and licenses; the
  SDK remains the only MIT crate. The plugin depends only on `servo-agent-sdk`
  (plus third-party crates for glob matching and command tokenizing), and its
  dev-dependencies are published crates.
- **Order:** `scripts/publish-crates.sh` publishes `servo-agent-sdk`,
  `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`,
  `servo-agent-plugin-sandbox`, `servo-agent-plugin-context`,
  `servo-agent-plugin-compaction`, `servo-agent-plugin-context-files`, then
  `servo-agent`. The plugin depends only on the SDK, so it publishes after the
  other SDK-only plugins and before the CLI that consumes it. The release skill
  checks the same nine crates in the crates.io sparse index.
- **Release procedure:** the local release flow in
  [ADR-0014](0014-local-releases-with-the-release-skill.md) is unchanged; only
  its crate list and count move from eight to nine. No Trusted Publisher or
  GitHub secret is needed.
- **First version:** the crate is first published by the `release` skill with the
  workspace version, not bootstrapped by hand.

## Alternatives Considered

### Make the context files plugin an optional CLI feature

- **Pros:** Keeps the published crate count lower and removes the path
  dependency when the feature is off.
- **Cons:** Repository context files are part of the shipped binary's default
  behavior, so the default build links the plugin and `cargo install
  servo-agent` must still resolve it.
- **Why rejected:** A default-on feature does not remove the need to publish.

### Fold the plugin into `servo-agent-core`

- **Pros:** No ninth crate to publish.
- **Cons:** Puts repository file discovery and rule parsing in the harness core
  and breaks the rule that capabilities arrive as removable plugins depending
  only on the SDK.
- **Why rejected:** The plugin boundary keeps the feature removable
  (`context_files.disabled`) and keeps core independent of it.

### Keep it out of `scripts/publish-crates.sh` and publish it by hand

- **Pros:** No script change.
- **Cons:** `servo-agent` fails to publish when the plugin is missing from the
  index, and the release skill checks only eight crates.
- **Why rejected:** Every published dependency of the CLI belongs in the ordered
  publish sequence and the release checks.

## Consequences

- **Easier:** `cargo install servo-agent` resolves the plugin from crates.io, and
  the release script waits for its index entry before publishing the CLI.
- **Harder:** There are nine crates to publish and nine held in step on each
  version bump; adding another default built-in plugin means repeating this ADR.
- **Follow-ups:** `S132` ships the plugin, and the release skill and
  `scripts/publish-crates.sh` carry the nine-crate list.

## Revisit When

- The plugin stops being a default dependency of `servo-agent`.
- The CLI links built-in plugins through a mechanism that does not need each one
  published separately.

## Related

[ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0021](0021-underscore-config-keys-and-plugin-ids.md) · [Tech spec: Quality gates and release](../tech/quality.md#rollout-and-observability) · [Roadmap: F48](../ROADMAP.md)
