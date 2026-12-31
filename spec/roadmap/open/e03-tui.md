---
type: Roadmap
title: "E3 TUI: open"
description: "Unfinished features and slices of the TUI epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E3 — TUI: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e03-tui.md](../delivered/e03-tui.md)

- [ ] **F233 — Questions of the model** (P2) (after `F29`) ([ADR-0174](../../adr/0174-a-question-can-wait-while-the-model-works.md), [spec](../../tech/questions.md)). The screens need a mock that the owner approves before they are built.
  - [ ] **S1103** — Ask up to 4 questions in one call with `--and`, shown one at a time under a row of their titles, with a way back and a summary before they are sent.
  - [ ] **S1104** — Mark one choice as the model's pick with `--recommend`, and start the selection there.
  - [ ] **S1105** — Show what each choice looks like with `--preview`, beside the choices or below them.
  - [ ] **S1106** — Ask with `--later` and go on working. The question waits above the prompt field, also after a resume, its answer comes as a message in a new event, and `--take-back <id>` withdraws it (after `S1103`).
  - [ ] **S1107** — Do the same in the Mac app, in editors, and over `servo rpc` (after `S1103`, `S1104`, `S1105`, `S1106`).
- [ ] **F116 — Plan mode (deferred)**
  - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
- [ ] **F115 — Diff review (proposed)** (M16) (P3) (after `F125`)
  - [ ] **S296** — Provide a basic file-by-file diff review with accept and reject decisions, not an inline editor.
