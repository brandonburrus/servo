---
type: Roadmap
title: "E11 Plugin SDK: open"
description: "Unfinished features and slices of the Plugin SDK epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E11 — Plugin SDK: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e11-sdk.md](../delivered/e11-sdk.md)

- [ ] **F80 — Version compatibility** (M19) (P3)
  - [ ] **S211** — From 1.0, keep public API and protocol changes additive within a major version.
  - [x] **S212** — Define and test supported older event logs and what readers report for unsupported versions.
- [ ] **F228 — Agents in code, Python** (P4) (after `F227`). The package `servo-agent-sdk` on PyPI, with `@tool` and `@subtool`.
  - [ ] **S1087** — The same types, tools, and built-ins, from annotated functions and classes, held to the same cases.
  - [ ] **S1088** — Wheels for each platform carry the `servo` program.
