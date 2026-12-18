---
type: Architecture Decision Record
title: "ADR-0026: Publish the MCP plugin as the eleventh crate"
description: Publish servo-agent-plugin-mcp alongside the ADR-0024 crates because the CLI links it unconditionally.
tags: [spec, adr]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-17T00:00:00Z" }
---

# ADR-0026: Publish the MCP plugin as the eleventh crate

**Status**: Proposed
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0020](0020-publish-the-context-and-compaction-plugins.md) · [ADR-0022](0022-publish-the-context-files-plugin.md) · [ADR-0024](0024-publish-the-skills-plugin.md)

## Context

The MCP client (`F50`, [ADR-0025](0025-mcp-client.md)) ships as
`servo-agent-plugin-mcp`, and the CLI links it the same way it links the
other built-in plugins: through a workspace path dependency, with no feature
gate. `cargo publish -p servo-agent` refuses to upload while that
dependency is not on crates.io, and the plugin is FSL-1.1-MIT like the other
non-SDK crates, so it belongs in the published set.

## Decision

Publish `servo-agent-plugin-mcp` as the eleventh crate, keeping the
`servo-agent` prefix, the FSL-1.1-MIT license, and its own `LICENSE.md`.

- **Published set:** `servo-agent-plugin-mcp` sets `publish = true`. The ten
  earlier crates stay published with the same names and licenses; the SDK
  remains the only MIT crate. The plugin depends only on `servo-agent-sdk` among
  workspace crates, and its dev-dependencies are published crates.
- **Order:** `scripts/publish-crates.sh` publishes `servo-agent-sdk`,
  `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`,
  `servo-agent-plugin-sandbox`, `servo-agent-plugin-context`,
  `servo-agent-plugin-compaction`, `servo-agent-plugin-context-files`,
  `servo-agent-plugin-skills`, `servo-agent-plugin-mcp`, then `servo-agent`. The
  release skill checks the same eleven crates in the crates.io sparse index.
- **Release procedure:** the local release flow in
  [ADR-0014](0014-local-releases-with-the-release-skill.md) is unchanged; only
  its crate list and count move from ten to eleven. The first release after this
  decision publishes the eleventh crate.
- **Fixtures and tests:** the fixture MCP server is an example and test code inside
  the plugin crate, built on dev-dependencies that are published crates, so the
  published plugin depends on nothing unpublished.

## Alternatives Considered

### Make the MCP plugin an optional CLI feature

- **Pros:** Keeps the published crate count lower and keeps the MCP client's
  dependencies out of builds that do not want them.
- **Cons:** MCP is a default capability of the shipped harness, and a feature-gated
  dependency still has to be packaged whenever the feature is on.
- **Why rejected:** The default build links the plugin, so
  `cargo install servo-agent` must be able to resolve it.

### Fold the MCP client into `servo-agent-core`

- **Pros:** No eleventh crate to publish.
- **Cons:** Moves a protocol client and its transports into the harness core and
  breaks the rule that capabilities arrive as removable plugins depending only on
  the SDK.
- **Why rejected:** The plugin boundary keeps MCP removable (`mcp.disabled`) and
  keeps core free of the MCP dependency graph.

## Consequences

- **Easier:** `cargo install servo-agent` resolves the MCP plugin from
  crates.io, and the release script waits for its index entry before publishing
  the CLI.
- **Harder:** There are eleven crates to publish and eleven held in step on each
  version bump.
- **Follow-ups:** `S467` carries the eleven-crate list; `S213` and `S452` record the
  earlier published sets.

## Revisit When

- The MCP plugin stops being a default dependency of `servo-agent`.

## Related

[ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0020](0020-publish-the-context-and-compaction-plugins.md) · [ADR-0022](0022-publish-the-context-files-plugin.md) · [ADR-0024](0024-publish-the-skills-plugin.md) · [ADR-0025](0025-mcp-client.md) · [Roadmap: F50](../ROADMAP.md)
