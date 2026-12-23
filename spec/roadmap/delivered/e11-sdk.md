---
type: Roadmap
title: "E11 Plugin SDK: delivered"
description: "Finished features and slices of the Plugin SDK epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E11 — Plugin SDK: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e11-sdk.md](../open/e11-sdk.md)

- [x] **F79 — Public Rust API and wire crates** (M1) ([SDK](../../../sdk), [crate names](../../adr/0010-publishable-crates.md), [license decision](../../adr/0006-licensing.md))
  - [x] **S207** — Place plugin contracts and wire types in the MIT SDK crate with protocol modules re-exported at root.
  - [x] **S208** — Keep plugins independent of `servo-agent-core`; enforce the dependency direction in verification.
  - [x] **S209** — Round-trip representative event, message, and prompt types independently of a transport.
- [x] **F81 — Rust SDK distribution** (M3)
  - [x] **S440** — Rename crates to the `servo-agent` prefix while keeping the `servo` binary and default-on TUI feature. ([ADR-0010](../../adr/0010-publishable-crates.md))
  - [x] **S452** — Set manifest publish flags, make the CLI a library plus thin binary, and move the fixture binary to E2E. ([ADR-0042](../../adr/0042-published-set-from-manifests.md), [ADR-0013](../../adr/0013-publish-the-secrets-plugin.md), [ADR-0016](../../adr/0016-publish-the-sandbox-plugin.md), [ADR-0020](../../adr/0020-publish-the-context-and-compaction-plugins.md), [ADR-0024](../../adr/0024-publish-the-skills-plugin.md))
  - [x] **S453** — Release through the repository skill: one release PR, then local publish, tag, and GitHub Release. ([ADR-0014](../../adr/0014-local-releases-with-the-release-skill.md))
  - [x] **S213** — Publish manifest-defined crates in dependency order through the release skill and publish script.
- [x] **F122 — SDK contract pass** (M16) (after `F79`)
  - [x] **S503** — Make protocol and plugin contracts additive and wire-safe with versioning, schemas, owned types, and SDK features. ([ADR-0046](../../adr/0046-typed-plugin-contract-and-host-only-sdk-surface.md), [ADR-0047](../../adr/0047-feature-gated-sdk-crate.md), [ADR-0048](../../adr/0048-canonical-content-blocks-and-protocol-v3.md))
