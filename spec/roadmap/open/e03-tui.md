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

- [ ] **F116 — Plan mode (deferred)**
  - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
- [ ] **F115 — Diff review (proposed)** (M16) (P3) (after `F125`)
  - [ ] **S296** — Provide a basic file-by-file diff review with accept and reject decisions, not an inline editor.
- [ ] **F217 — Handoff (proposed)** (M20) (P3) (after `F8`) ([spec](../../tech/handoff.md))
  - [ ] **S1046** — Open a fresh session with `/handoff [task]`, its first message written by the session's model and waiting in the prompt field for the owner to edit, on this session's model and effort or others.
  - [ ] **S1052** — Hand the same message to an agent or a workflow, chosen in the list behind `Tab` or named in the command (after `S1046`).
  - [ ] **S1047** — Link the two sessions in `/sessions` and `/inspect`, and give the draft to the Mac app and the web over `session.handoff`.
