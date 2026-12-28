---
type: Roadmap
title: "E9 Editor Interface: open"
description: "Unfinished features and slices of the Editor Interface epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E9 — Editor Interface: open

**Index**: [Roadmap](../../ROADMAP.md)

- [ ] **F73 — Editor support through the Agent Client Protocol** (M19) (P3) (after `F157`) ([ADR-0132](../../adr/0132-editors-reach-servo-through-a-translator.md), [spec](../../tech/editors.md))
  - [ ] **S196** — Start, list, load, and close sessions from an editor with `servo acp`, send and cancel messages, and show replies and commands from blocks as they come.
  - [ ] **S959** — Ask about trust, permissions, sandbox reruns, and the model's questions in the editor. Refuse an untrusted project where the editor has no form.
  - [ ] **S956** — Show what a turn changed, offer the model, effort, and permission mode as menus, and offer the slash commands that work without a page.
  - [ ] **S957** — Start the MCP servers that the editor sends, as `mcp-<server>` commands of that session only, keep sandboxed commands from writing the project files that editors read servers from, and hold a server from such a file until it is approved.
  - [ ] **S197** — Verify against a scripted editor, in Zed, and in a JetBrains IDE that a task can be sent, followed, interrupted, and resumed. Document the setup.
