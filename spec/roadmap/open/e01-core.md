---
type: Roadmap
title: "E1 Core Agent Harness: open"
description: "Unfinished features and slices of the Core Agent Harness epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E1 — Core Agent Harness: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e01-core.md](../delivered/e01-core.md)

- [ ] **F8 — Forked workspace isolation (proposed)** (M7) (P3) (after `F7`, `F101`)
  - [ ] **S21** — Keep documentable boundaries between transcript forks and optional Git worktrees.
  - [ ] **S22** — Demonstrate isolated file changes without modifying or automatically deleting the source workspace.
- [ ] **F9 — Alternate providers** (M8) (P3) (after `S129`)
  - [ ] **S23** — Run a session through an Anthropic Messages provider plugin.
  - [ ] **S24** — Run a session through an OpenAI Responses provider plugin.
  - [ ] **S25** — Verify each provider is a deterministic encoder and does not replace the canonical transcript.
