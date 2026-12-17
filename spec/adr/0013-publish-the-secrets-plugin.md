---
type: Architecture Decision Record
title: "ADR-0013: Publish the secrets plugin as the fifth crate"
description: Publish servo-agent-plugin-secrets alongside the four ADR-0010 crates because the CLI depends on it.
tags: [spec, adr]
status: draft
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-16T00:00:00Z" }
---

# ADR-0013: Publish the secrets plugin as the fifth crate

**Status**: Proposed
**Date**: 2026-12-16
**Deciders**: @brandonburrus
**Amends**: [ADR-0010](0010-publishable-crates.md) · [ADR-0012](0012-publish-releases-with-oidc.md)

## Context

[ADR-0010](0010-publishable-crates.md) fixed the published set at four crates,
before the secrets feature added `servo-agent-plugin-secrets`. The CLI links the
secrets plugin as a built-in plugin and does not gate it behind a feature, so
`servo-agent` now has a path dependency on `servo-agent-plugin-secrets`.
`cargo publish -p servo-agent` refuses to upload a package whose published
dependency is not on crates.io, and the plugin is FSL-1.1-MIT like the other
non-SDK crates, so it belongs in the published set.

## Decision

Publish `servo-agent-plugin-secrets` as the fifth crate, keeping the
`servo-agent` prefix and the FSL-1.1-MIT license.

- **Published set:** `servo-agent-plugin-secrets` sets `publish = true` and
  ships its own `LICENSE.md`. The four ADR-0010 crates stay published with the
  same names and licenses; the SDK remains the only MIT crate.
- **Order:** `scripts/publish-crates.sh` publishes `servo-agent-sdk`,
  `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`, then
  `servo-agent`. The plugin depends only on the SDK, so it can publish after the
  TUI and before the CLI that consumes it.
- **Fixtures stay out of release builds:** the plugin's `fixtures` feature adds
  a file-backed test secret backend for the real-binary E2E suite and is never
  enabled by `cargo install servo-agent` or `cargo publish -p
  servo-agent-plugin-secrets`. No published crate links the test-only
  `servo-agent-fixture-plugin`.
- **Bootstrap and automation:** the same stored-token-free Trusted Publishing
  arrangement from [ADR-0012](0012-publish-releases-with-oidc.md) applies. The
  owner's manual `0.1.0` bootstrap now covers five crates, and each needs its
  own Trusted Publisher entry. Later releases publish all five from the release
  workflow.

## Alternatives Considered

### Keep four published crates and make secrets an optional dependency

- **Pros:** Keeps the published crate count unchanged.
- **Cons:** A feature-gated dependency is still resolved from crates.io when
  packaging the CLI if it is non-optional or enabled by default, and making
  secrets off by default removes a shipped feature from `cargo install
  servo-agent`.
- **Why rejected:** The secrets store and redaction hooks are part of the
  shipped default build and have to be installable.

### Fold the secrets plugin into `servo-agent-core`

- **Pros:** No fifth crate to publish or bootstrap.
- **Cons:** Storage backends, the keychain dependency, and redaction hooks would
  move into core, breaking the rule that capabilities arrive as removable
  plugins and depending only on the SDK.
- **Why rejected:** The plugin boundary is the reason the keychain backend can
  be left out by a minimal embedder.

### Publish the plugin while keeping it out of `scripts/publish-crates.sh`

- **Pros:** No script change.
- **Cons:** The CLI could be published before its dependency appears, failing
  with a missing crate on crates.io, and the manual bootstrap would be easy to
  forget.
- **Why rejected:** Publishing order is part of the automation and must include
  every published dependency.

## Consequences

- **Easier:** `cargo install servo-agent` installs a binary with the keychain
  plugin and redaction hooks enabled, and the release script waits for the
  plugin's index entry before publishing the CLI.
- **Harder:** There are five crates to bootstrap and five Trusted Publishers to
  configure, and a version bump must cover the plugin's dependency constraint as
  well as the existing workspace members.
- **Follow-ups:** The owner configures a Trusted Publisher for
  `servo-agent-plugin-secrets` during the `0.1.0` bootstrap; `S213` and `S452`
  carry the updated publish list.

## Revisit When

- The secrets plugin stops being a default dependency of `servo-agent`.
- The plugin grows a published companion crate or another plugin joins the
  default published set.

## Related

[ADR-0010](0010-publishable-crates.md) · [ADR-0012](0012-publish-releases-with-oidc.md) · [Tech spec: Quality gates and release](../tech/quality.md#rollout-and-observability) · [Roadmap: F13](../ROADMAP.md)
