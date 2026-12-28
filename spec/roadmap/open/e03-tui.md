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
- [ ] **F201 — Title row branch stays current** (P2) ([spec](../../tech/surfaces.md))
  - [ ] **S946** — Read the branch again after each `!` shell line and at least once a second while the surface is idle, so a switch made outside Servo shows.
- [ ] **F202 — Mac key symbols in the terminal** (P3) ([spec](../../tech/surfaces.md#tui-keymap), [DESIGN](../../DESIGN.md))
  - [ ] **S947** — Draw modifiers on macOS as Apple's symbols in Apple's order without `+` (`⌃`, `⌥`, `⇧`) in `/keybinds`, its messages, and status-row hints, and let its search find the written spelling too.
- [ ] **F203 — Markdown highlighting in the prompt field** (P3) ([DESIGN](../../DESIGN.md))
  - [ ] **S949** — Highlight Markdown syntax in the prompt field as it is typed, with role colours for `/`, `!`, `@`, and pastes taking precedence, after a mock the owner approves.
