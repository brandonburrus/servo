---
type: Roadmap
title: "E4 Execution Engine: open"
description: "Unfinished features and slices of the Execution Engine epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E4 — Execution Engine: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e04-execution.md](../delivered/e04-execution.md)

- [ ] **F134 — Interactive programs (deferred)**
  - [ ] **S565** — Let the model type into a running program, such as a debugger, a database prompt, or `ssh`, once it is decided what a permission means for typed text.
- [ ] **F39 — Linux containment** (M21) (P5) (after `F31`, `S129`)
  - [ ] **S109** — Select a supported Linux backend based on kernel support and implement the approved workspace policy.
  - [ ] **S110** — Verify policy, interrupt, and resume on supported Linux systems.
- [ ] **F40 — Container execution** (M21) (P5) (after `F31`, `S129`)
  - [ ] **S111** — Keep the loop on the host and run bash in a container through the executor contract.
  - [ ] **S112** — Verify workspace/socket boundaries, bounded cancellation, and orphan handling per backend.
- [ ] **F41 — Native Windows runtime** (M21) (P5)
  - [ ] **S113** — Define platform equivalents for process control, locks, and hosted command transport.
  - [ ] **S114** — Verify fresh sessions, interrupt, and resume without relying on Unix-only primitives.
- [ ] **F124 — Model-decided permissions** (M11) (P2) (after `F38`) ([ADR-0064](../../adr/0064-auto-refuses-first.md), [spec](../../tech/auto-permissions.md))
  - [ ] **S519** — Add the `auto` mode, in which a reviewer plugin checks each command that no rule decides, sees the owner's messages and earlier commands but never command output, and asks the owner when a review fails.
  - [ ] **S560** — Refuse a flagged command with the reason, and ask the owner when it comes again, when its kind is flagged again, or after three in a row or ten in total, counted from the owner's last message.
  - [ ] **S561** — Run plain project edits without a review when the sandbox is on and checkpoints confirm they can undo them, keeping the restore point from the owner's latest message.
  - [ ] **S562** — Choose the reviewer with `model.permissions`, then `model.decision`, then `model.default`, from the owner's config only, and take a policy in plain words that a project can only tighten.
  - [ ] **S520** — Let a decision model such as Jev fill `model.permissions` or `model.decision` through a `systemone` provider plugin, with a cutoff for each model.
- [ ] **F166 — Local servers in the sandbox** (M17) (P2) ([ADR-0087](../../adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md), [spec](../../tech/executors.md#listening-on-this-computer))
  - [ ] **S750** — Let a job listen on the ports that it names and the owner allows, and end it when others could reach it.
  - [ ] **S751** — Let commands connect to the local ports that the owner lists in config, and never to Servo's own.
- [ ] **F129 — Security hardening** (M13) (P2) (after `F38`, `F54`, `F9`)
  - [ ] **S534** — Review the permission check, subagents, and provider plugins as attack surfaces, and fix or record every finding.
