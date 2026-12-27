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

- [ ] **F156 — GitHub Action** (after `F75`, `F91`) ([spec](../../tech/github-action.md))
  - [ ] **S713** — Run a task in a workflow with `brandonburrus/servo/action@v<version>`, installing the Servo of the same version and applying the run's limits.
  - [ ] **S714** — Refuse a run that someone without write access started or whose code is not the repository's own, unless `allow-untrusted` is set, and never give Servo a GitHub token.
  - [ ] **S715** — Return the answer, status, cost, and a patch as outputs and an artifact.
  - [ ] **S716** — Post the answer or open a draft pull request from a job without a model with `action/publish`, or directly when the workflow asks for it.
- [ ] **F120 — Native Windows distribution** (M21) (P5) (after `F41`, `F75`)
  - [ ] **S202** — Package and smoke-test native Windows; a build recipe is not a published artifact.
