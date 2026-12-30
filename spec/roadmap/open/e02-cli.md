---
type: Roadmap
title: "E2 CLI: open"
description: "Unfinished features and slices of the CLI epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E2 — CLI: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e02-cli.md](../delivered/e02-cli.md)

- [ ] **F86 — Surface entry points** (M14) (P3) (after `F46`, `F66`)
  - [ ] **S269** — Route bare `servo` and `servo app` to their surfaces, reporting unavailable surfaces with fixes.
  - [x] **S358** — Open the Mac app on the current folder with `servo app`, and say how to get it when there is none. It is left out of the help and of completions until the owner makes the app public. ([code](../../../cli/src/mac_app.rs), [E2E](../../../app/page/e2e/window.test.ts), `a folder that servo app opens has a new session`)
- [ ] **F216 — Import from other harnesses** (M20) (P3) (after `F103`) ([spec](../../tech/other-harnesses.md#import))
  - [ ] **S1042** — Show with `servo import` what Claude Code, Codex, Cursor, GitHub Copilot, OpenCode, and Pi hold for the owner, and copy the instructions and MCP servers that stay ticked, with every key in the keychain.
  - [ ] **S1043** — Copy permission rules that mean the same, with allowed commands unticked, and list the others as not copied.
  - [ ] **S1044** — Open the same screen with `/import`, and offer only what is new or changed when it was used before.
  - [ ] **S1045** — Offer the import once in the first setup, when one of the six tools is found.
