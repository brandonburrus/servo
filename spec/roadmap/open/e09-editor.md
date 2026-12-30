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
  - [x] **S196** — Start, list, load, and close sessions from an editor with `servo acp`, send and cancel messages, and show replies and commands from blocks as they come. ([code](../../../plugins/acp/src/lib.rs), [E2E](../../../testing/e2e/tests/hosts/editors.rs), `an_editor_opens_talks_to_loads_and_closes_a_session`)
  - [x] **S959** — Ask about trust, permissions, sandbox reruns, and the model's questions in the editor. Refuse an untrusted project where the editor has no form. ([code](../../../plugins/acp/src/lib.rs), [E2E](../../../testing/e2e/tests/hosts/editors.rs), `a_project_is_trusted_by_its_owner_only`)
  - [x] **S956** — Show what a turn changed, offer the model, effort, and permission mode as menus, and offer the slash commands that work without a page. ([code](../../../plugins/acp/src/lib.rs), [E2E](../../../testing/e2e/tests/hosts/editors.rs), `what_a_turn_changed_is_shown_as_diffs`)
  - [x] **S957** — Start the MCP servers that the editor sends, as `mcp-<server>` commands of that session only, keep sandboxed commands from writing the project files that editors read servers from, and hold a server from such a file until it is approved. ([code](../../../plugins/acp/src/lib.rs), [E2E](../../../testing/e2e/tests/hosts/editors.rs), `servers_of_the_editor_are_commands_of_the_session`)
  - [x] **S197** — Verify in Zed and in a JetBrains IDE that a task can be sent, followed, interrupted, and resumed. The owner tried both and found them good on 2026-12-30. The scripted editor and the setup guide are done. ([what was tried](../../tech/editors.md#testing))
  - [ ] **S1036** — Settle the [five open points](../../tech/editors.md#testing) of real editors, about which the owner's try says nothing by itself.
