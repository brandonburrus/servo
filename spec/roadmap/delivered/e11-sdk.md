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
  - [x] **S207** — Put plugin contracts and serializable wire types in one MIT crate, `servo-agent-sdk`, with the protocol modules under `servo_agent_sdk::protocol` and re-exported at the root so a plugin author needs one import path.
  - [x] **S208** — Keep plugins independent of `servo-agent-core`; enforce the dependency direction in verification.
  - [x] **S209** — Round-trip representative event, message, and prompt types independently of a transport.
- [x] **F81 — Rust SDK distribution** (M3)
  - [x] **S440** — Choose the crates.io prefix and rename every crate, publishing nothing: `servo` belongs to Mozilla, so the CLI crate is `servo-agent` (its `[[bin]]` still `servo`), the harness `servo-agent-core`, the frontend `servo-agent-tui`, and the MIT crate `servo-agent-sdk`. The TUI is a default-on feature of the CLI, so `cargo install servo-agent` installs everything while a build without it compiles no ratatui. `S452` sets the published crates to `publish = true`. See [ADR-0010](../../adr/0010-publishable-crates.md).
  - [x] **S452** — Prepare the published crates for the registry: only `servo-agent-sdk`, `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`, `servo-agent-plugin-sandbox`, `servo-agent-plugin-context`, `servo-agent-plugin-compaction`, `servo-agent-plugin-skills`, and `servo-agent` set `publish = true`; `servo-agent` becomes a library plus thin binary with no test-only dependencies; and the fixture-enabled `servo-fixture` binary moves to the unpublished `servo-agent-e2e` crate. See [ADR-0013](../../adr/0013-publish-the-secrets-plugin.md), [ADR-0016](../../adr/0016-publish-the-sandbox-plugin.md), [ADR-0020](../../adr/0020-publish-the-context-and-compaction-plugins.md), and [ADR-0024](../../adr/0024-publish-the-skills-plugin.md). `S467` adds `servo-agent-plugin-mcp` to the published set at the next release.
  - [x] **S453** — Release through the repository `release` skill: prepare one `chore: release v<version>` PR from clean synced `main` with the changelog, archived docs, and workspace/lockfile version bump, then after merge publish the crates locally with cargo credentials, push the release tag, and create the GitHub Release that deploys the docs. See [ADR-0014](../../adr/0014-local-releases-with-the-release-skill.md).
  - [x] **S213** — Publish `servo-agent-sdk`, then `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`, `servo-agent-plugin-sandbox`, `servo-agent-plugin-context`, `servo-agent-plugin-compaction`, `servo-agent-plugin-skills`, and `servo-agent`, in that order using the release skill's post-merge step.
