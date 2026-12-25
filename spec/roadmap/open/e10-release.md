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
  - [ ] **S711** — Install a release binary with a script at `getservo.dev/install.sh` that checks it, uses no `sudo`, and edits no profile, and document each way to install.
- [ ] **F76 — Self-update** (M13) (P2) (after `F75`, `F136`) ([ADR-0081](../../adr/0081-release-binaries-built-in-ci.md), [spec](../../tech/distribution.md#servo-update))
  - [ ] **S203** — Check an update against the checksums of its release, over HTTPS from GitHub only, and keep the working installation on any failure.
  - [ ] **S367** — Add `servo update [--check] [--version <v>]`, installing only on explicit request and leaving an installation by Cargo or from source alone.
  - [ ] **S712** — Look for a newer version at most once a day from the terminal and show one line, unless `update.check` is off.
- [ ] **F173 — Uninstall** (M13) (P3) (after `F76`) ([spec](../../tech/distribution.md#servo-uninstall))
  - [ ] **S791** — Remove Servo and what it installed with `servo uninstall`, keeping the owner's data unless `--data` is given and never deleting a worktree that holds work (contract open).
- [ ] **F156 — GitHub Action** (after `F75`, `F91`) ([spec](../../tech/github-action.md))
  - [ ] **S713** — Run a task in a workflow with `brandonburrus/servo/action@v<version>`, installing the Servo of the same version and applying the run's limits.
  - [ ] **S714** — Refuse a run that someone without write access started or whose code is not the repository's own, unless `allow-untrusted` is set, and never give Servo a GitHub token.
  - [ ] **S715** — Return the answer, status, cost, and a patch as outputs and an artifact.
  - [ ] **S716** — Post the answer or open a draft pull request from a job without a model with `action/publish`, or directly when the workflow asks for it.
- [ ] **F120 — Native Windows distribution** (M21) (P5) (after `F41`, `F75`)
  - [ ] **S202** — Package and smoke-test native Windows; a build recipe is not a published artifact.
