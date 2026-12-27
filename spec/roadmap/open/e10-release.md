---
type: Roadmap
title: "E10 Release Tooling: open"
description: "Unfinished features and slices of the Release Tooling epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E10 — Release Tooling: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e10-release.md](../delivered/e10-release.md)

- [ ] **F75 — Distribution and first run** (M13) (P2) ([ADR-0081](../../adr/0081-release-binaries-built-in-ci.md), [spec](../../tech/distribution.md))
  - [ ] **S201** — Build macOS and Linux musl binaries in CI from the release tag, with checksums and attestations, into a draft release that `/release` checks and publishes.
  - [ ] **S890** — Publish the crates from the release workflow through crates.io trusted publishing, after the draft is checked. ([ADR-0114](../../adr/0114-crates-are-published-by-the-release-workflow.md))
  - [x] **S711** — Install a release binary with a script at `getservo.dev/install.sh` that checks it, uses no `sudo`, and edits no profile, and document each way to install.
- [ ] **F156 — GitHub Action** (after `F75`, `F91`) ([spec](../../tech/github-action.md))
  - [ ] **S713** — Run a task in a workflow with `brandonburrus/servo/action@v<version>`, installing the Servo of the same version and applying the run's limits.
  - [ ] **S714** — Refuse a run that someone without write access started or whose code is not the repository's own, unless `allow-untrusted` is set, and never give Servo a GitHub token.
  - [ ] **S715** — Return the answer, status, cost, and a patch as outputs and an artifact.
  - [ ] **S716** — Post the answer or open a draft pull request from a job without a model with `action/publish`, or directly when the workflow asks for it.
- [ ] **F120 — Native Windows distribution** (M21) (P5) (after `F41`, `F75`)
  - [ ] **S202** — Package and smoke-test native Windows; a build recipe is not a published artifact.
