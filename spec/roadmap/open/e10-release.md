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

- [ ] **F75 — Distribution and first run** (M12) (P2)
  - [ ] **S201** — Produce and verify macOS and Linux musl release artifacts and the documented install paths.
- [ ] **F76 — Self-update** (M12) (P2) (after `F75`)
  - [ ] **S203** — Define and verify a source and integrity check for updates; retain a working installation on failure.
  - [ ] **S367** — `servo update [--check]` reports the running version against the latest available and installs only on an explicit request; `--check` changes nothing and returns a documented status when an update exists.
- [ ] **F120 — Native Windows distribution** (M17) (P5) (after `F41`, `F75`)
  - [ ] **S202** — Package and smoke-test native Windows; a build recipe is not a published artifact.
