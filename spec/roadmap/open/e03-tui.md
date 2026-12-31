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
- [ ] **F116 — Plans with tasks (proposed)** (P2) ([ADR-0175](../../adr/0175-plan-mode-holds-what-git-would-show.md), [spec](../../tech/plans.md)). The owner approves the design, the screens, the texts for the model, and the new crate before any of it is built.
  - [ ] **S1111** — Give each session `$SESSION/scratch`, which commands can write, a resume finds again, a fork copies, and storage trims last.
  - [ ] **S82** — Hold a running session to what git would show and release it again, under `macos` and `linux`, with the folders that git ignores as a whole left writable, and say so where the sandbox can't.
  - [ ] **S1112** — Start with `/plan` or `plan start`, write it in `$SESSION/plan/<id>`, propose it with `plan propose`, and review it on the whole screen with its tasks, pictures, and Markdown files, and approve it, send it back, or cancel it, also after a resume (after `S82`, `S1111`).
  - [ ] **S1113** — Keep the tasks of an approved plan, mark them with `plan done`, `fail`, `drop`, `wait`, `open`, and `add`, nested up to three levels and in order or in any order, and show them over the prompt field and on the `/plan` page (after `S1112`).
  - [ ] **S1114** — Remind the model of open tasks with the owner's message, after a compaction, after 15 requests without a mark, and once when a turn ends (after `S1113`).
  - [ ] **S1115** — Let `plan.model_starts` be `allow`, `ask`, or `never`, and keep the model from starting a plan in agents, automations, plain `servo run`, and under a goal (after `S1112`).
  - [ ] **S1117** — Change an approved plan while it is carried out: propose it again, with what changed marked and the finished tasks kept, approve it, send it back, or keep the old one, and send notes from `/plan` (after `S1113`).
  - [ ] **S1118** — Approve a plan and hand it off to a new session with its text, files, tasks, and notes, and take a running plan along with `/handoff` (after `S1113`).
  - [ ] **S1119** — Approve a plan and run it as a goal, with a check and limits, met when every task is done (after `S1113`).
  - [ ] **S1116** — Do the same in the Mac app, in editors, and over `servo rpc` (after `S1112`, `S1113`).
- [ ] **F115 — Diff review (proposed)** (M16) (P3) (after `F125`)
  - [ ] **S296** — Provide a basic file-by-file diff review with accept and reject decisions, not an inline editor.
