---
type: Architecture Decision Record
title: "ADR-0019: Publish the context and compaction plugins as the seventh and eighth crates"
description: Publish servo-agent-plugin-context and servo-agent-plugin-compaction alongside the ADR-0013 and ADR-0016 crates because the CLI links them unconditionally.
tags: [spec, adr]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-17T00:00:00Z" }
---

# ADR-0019: Publish the context and compaction plugins as the seventh and eighth crates

**Status**: Proposed
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md)

## Context

[ADR-0013](0013-publish-the-secrets-plugin.md) and
[ADR-0016](0016-publish-the-sandbox-plugin.md) published each plugin the CLI
links unconditionally, because `cargo publish -p servo-agent` refuses to upload
while a path dependency is missing from the registry. Model-managed context
(`F10`, [ADR-0018](0018-model-managed-context-by-edits-and-priority-selection.md))
adds `servo-agent-plugin-context` and compaction (`F11`) adds
`servo-agent-plugin-compaction`. The CLI links both in its composition root, so
neither can stay `publish = false`.

## Decision

Publish both crates, keeping the `servo-agent` prefix, the FSL-1.1-MIT license,
and a `LICENSE.md` in each.

- **Published set:** both set `publish = true`. The six earlier crates stay
  published with the same names and licenses; the SDK remains the only MIT crate.
  Each plugin depends only on `servo-agent-sdk` (the compaction plugin wraps the
  SDK's `EditContextPolicy` rather than the context plugin), and its
  dev-dependencies are published crates.
- **Order:** `scripts/publish-crates.sh` publishes `servo-agent-sdk`,
  `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`,
  `servo-agent-plugin-sandbox`, `servo-agent-plugin-context`,
  `servo-agent-plugin-compaction`, then `servo-agent`. The release skill checks the
  same crates in the crates.io sparse index.
- **Release procedure:** the local flow in
  [ADR-0014](0014-local-releases-with-the-release-skill.md) is unchanged; only its
  crate list and count move. Nothing in this change publishes anything.

## Alternatives Considered

### Link the plugins as optional CLI features

- **Why rejected:** both are in the default build, and `cargo install servo-agent`
  has to resolve every dependency the default build links.

### Fold them into `servo-agent-core`

- **Why rejected:** compaction and context management are removable plugins; a
  build without them must never compact, which is only true if core does not hold
  the code.

## Consequences

- **Easier:** `cargo install servo-agent` resolves both plugins from crates.io.
- **Harder:** eight crates move in step on each version bump; adding another
  default built-in plugin means repeating this ADR.

## Related

[ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0018](0018-model-managed-context-by-edits-and-priority-selection.md)
