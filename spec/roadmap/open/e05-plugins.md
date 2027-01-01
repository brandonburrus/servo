---
type: Roadmap
title: "E5 Plugin Runtime: open"
description: "Unfinished features and slices of the Plugin Runtime epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E5 — Plugin Runtime: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e05-plugins.md](../delivered/e05-plugins.md)

- [ ] **F53 — Plugins that are programs of their own** (M20) (P3) (after `F37`, `F81`) ([ADR-0181](../../adr/0181-a-plugin-from-outside-is-a-program-beside-its-session.md), [spec](../../tech/plugin-system.md#plugins-that-are-programs))
  - [x] **S142** — Start the program in a folder that `--plugin` names, for `servo`, `servo run`, and a resume, and have it say what it adds. Refuse the flag from a command of the model.
  - [x] **S143** — Run its tools as commands in the model's shell, with flags from their schemas.
  - [x] **S242** — Put its text into the prompt.
  - [x] **S243** — Ask its hooks before and after each line and before each request. A fault in one that guards lets nothing through.
  - [x] **S244** — Run its slash commands, which can print, pick, show a page, and fill the message field.
  - [x] **S145** — Say so when the program ends, and start it again when its files are as they were.
  - [x] **S210** — Refuse a program that speaks another version of the protocol.
  - [x] **S144** — Put the TypeScript SDK beside a plugin, and describe it in a guide that the tests follow. ([E2E](../../../testing/e2e/tests/outside_plugins.rs))
  - [x] **S1139** — Let a plugin define [canvases](../../tech/canvases.md#the-canvas-of-a-plugin), tabs of the side panel with a page of its own, in an app and with `servo web --plugin`. ([test](../../../app/page/e2e/canvas.test.ts))
  - [x] **S1140** — [Install a plugin](../../tech/agent-plugins.md#a-plugin-for-servo-itself) from a folder or a repository, after one question that shows what it is, and load it in every session. ([terminal](../../../cli/src/packages/tests.rs), [app](../../../app/page/e2e/canvas.test.ts))
  - [x] **S214** — Write one in Rust with `servo-agent-plugin-sdk`, and have it run as a program of its own. ([E2E](../../../testing/e2e/tests/outside_plugins.rs))
  - [x] **S1141** — Write one in Python. ([E2E](../../../testing/e2e/tests/outside_plugins.rs), [SDK](../../../scripts/tests/test_python_plugin_sdk.py))
  - [x] **S1153** — Change what the model still reads, as a context policy does. ([E2E](../../../testing/e2e/tests/outside_plugins.rs))
  - [x] **S1154** — Answer for a model provider from outside, in a format of the plugin's or in one of Servo's that it signs in to. ([E2E](../../../testing/e2e/tests/outside_plugins.rs))
  - [ ] **S1142** — Give Servo a sandbox from outside.
- [ ] **F57 — Language-server integration (deferred)**
  - [ ] **S153** — Connect one supported language server to a trusted workspace.
  - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
  - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
- [ ] **F176 — Loops (deferred)** (M20) (P4)
  - [ ] **S800** — Parked by the owner on 2026-12-28, until a use turns up that nothing else covers. Looking at something again after a while is `wake --in` (`F206`), work that comes back every day is an automation (`F100`), and work that goes on until it is done is a goal (`F175`). What would be left is repeating a prompt in one conversation, which grows with each round.
- [ ] **F223 — Claude Code and Codex as agents** (M20) (P4) (after `F54`) ([ADR-0167](../../adr/0167-an-agent-can-be-another-program.md), [spec](../../tech/program-agents.md))
  - [ ] **S1054** — Prove with the real programs that a task, a question about a command, a message on the way, a stop, and a continuation work, whether either runs inside Servo's sandbox, and what OpenAI's terms say. (Claude Code passed on the owner's Mac on 2026-12-30, and Codex here against a model that only pretends. Left: Codex on the owner's plan, and OpenAI's terms.)
  - [x] **S1055** — Ask the owner once in each project, with what Servo doesn't guard, let only the model's own line start one, and have `auto` review its task.
  - [x] **S1056** — Run `@claude-code` as an agent in a worktree of its own, with its questions answered in Servo and its answer delivered to the session.
  - [x] **S1057** — Run `@codex` the same way, and both at once.
  - [x] **S1058** — Show both in `/agents` and as mentions in their own colors, with the plan in place of a price, and offer them for `/handoff` (after `S1052`). ([E2E](../../../testing/e2e/tests/agents_programs.rs))
