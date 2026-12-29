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

- [ ] **F100 — Local automations** (M15) (P3) (after `F136`, `F91`, `F38`) ([ADR-0083](../../adr/0083-automations-run-from-a-small-service.md), [ADR-0104](../../adr/0104-an-automation-can-use-auto.md), [spec](../../tech/automations.md))
  - [x] **S337** — Define an automation as one file in the owner's Servo home, with what starts it, where it goes, its limits, and the task.
  - [x] **S338** — Start runs at repeated times or once, from a small service that is there only while an automation is on, and make up for missed times once.
  - [ ] **S732** — Start a run for each new item that a check finds: a script, GitHub, a branch, files, or a session that ends. Only GitHub is left.
  - [ ] **S733** — Send a run to a new session or to one that goes on, or let a small model choose with `dispatch` among the automation's own.
  - [x] **S340** — Hold every run to the owner's rules and to limits for a run and a day, and wait or refuse when it asks, as the automation says.
  - [x] **S734** — Let the model propose an automation that the owner sees whole and turns on, and turn one off when its content changes.
  - [x] **S339** — Add `servo automation` and `/automation`, with a log of every item, where it went, how it ended, and what it cost.
  - [x] **S779** — Run an automation's check once with `servo automation test`, showing what it finds, starting nothing, and marking nothing as seen.
  - [ ] **S848** — Let a plugin ask its host for sessions (`RunHost`), send a message with its own `RunTerms`, and run a check script in a sandbox that reads only what it is given (`ReadScope`). Only the terms of a message are left. The other slices build on this one.
  - [ ] **S849** — Send a check that fails on a run's own commit back to the session that made it, with two more tries for each branch, and then tell the owner.
  - [ ] **S850** — Let an automation use the permission mode `auto` when its file says so, and give the reviewer only what the owner said for that run, with the fact that something from outside started it.
- [ ] **F86 — Surface entry points** (M14) (P3) (after `F46`, `F66`)
  - [ ] **S269** — Route bare `servo` and `servo app` to their surfaces, reporting unavailable surfaces with fixes.
  - [ ] **S358** — Open the Mac app on the current folder with `servo app`, and say where to get it when there is none.
