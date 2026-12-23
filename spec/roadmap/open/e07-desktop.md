---
type: Roadmap
title: "E7 Desktop App: open"
description: "Unfinished features and slices of the Desktop App epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E7 — Desktop App: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e07-desktop.md](../delivered/e07-desktop.md)

- [ ] **F67 — Visual session inspector** (M14) (P3) (after `F22`, `F65`)
  - [ ] **S184** — View events, prompt/context, and stored requests and their verification status.
  - [ ] **S323** — Offer rich desktop and web diff inspection with hunks, highlighting, and layout options without editing.
- [ ] **F69 — Additional desktop inputs** (M14) (P3)
  - [ ] **S188** — Attach an image and inspect how it reaches the request (after `F14`).
- [ ] **F66 — Shared desktop sessions** (M14) (P3) (after `F65`)
  - [ ] **S182** — Drive a `servo` process from Tauri without linking the TUI.
  - [ ] **S183** — Open CLI sessions from desktop and vice versa, while enforcing the existing writer lock.
- [ ] **F68 — Extensions and canvases** (M14) (P3) (after `F66`)
  - [ ] **S185** — Design and document the extension/canvas contribution boundary.
  - [ ] **S186** — Open a canvas through that boundary and manage it independently of the session turn.
  - [ ] **S187** — Deliver a first browser canvas distinct from browser access to Servo itself.
