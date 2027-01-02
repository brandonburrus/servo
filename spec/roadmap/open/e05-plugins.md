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
- [ ] **F242 — An index of the code as a graph (proposed)** (M23) (P5) (after `F62`, `F214`, `F241`) ([spec](../../tech/linked-files.md#an-index-of-the-code)). The owner asked for it on 2027-01-02 and put it last on the roadmap.
  - [ ] **S1194** — Measure with a prototype whether a model that can ask who calls and uses what does better than with `rg` alone. The owner sees the price first, and decides from the numbers whether the rest is built.
  - [ ] **S1195** — Keep an index of a project's functions, types, calls, and imports on the owner's computer, and read a changed file again before an answer names it (after `S1194`).
  - [ ] **S1196** — Give the model one command that asks the index, with its text approved by the owner (after `S1195`).
  - [ ] **S1197** — Show the code in the graph of the Markdown files (after `S1193`, `S1195`).
