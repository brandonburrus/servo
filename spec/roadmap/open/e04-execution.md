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
- [ ] **F166 — Local servers in the sandbox** (M17) (P2) ([ADR-0087](../../adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md), [spec](../../tech/executors.md#listening-on-this-computer))
  - [ ] **S750** — Let a job listen on the ports that it names and the owner allows, and end it when others could reach it.
  - [ ] **S751** — Let commands connect to the local ports that the owner lists in config, and never to Servo's own.
- [ ] **F187 — Wakes** (M12) (P2) (after `F33`, `F54`) ([ADR-0111](../../adr/0111-waiting-is-a-command-of-its-own.md), [spec](../../tech/wakes.md))
  - [x] **S884** — Tell the model once that a job ended, however many `job wake` calls cover it, and start no turn for a wake with nothing new to say.
  - [x] **S885** — Take a job that the model stops with `job kill` out of every wake, and still wake the model when the owner or another job stops one.
  - [ ] **S886** — Wait with `wake [all | any | <id>...] [--only agents|commands]` in place of `job wake` and `agent wake`, which exit `2` and name the new line. The help and the prompt say that ending the turn is safe, `job list` shows `wake armed`, and `job kill` and an ended job's status name the job. A session has it when it has `job` or `agent`. This slice and each one after it add their own lines to the help.
  - [ ] **S887** — Arm a wake as a job starts with `job start --wake`, and leave one out of `all` and `any` with `--exclude`. The two together exit `2`, and an excluded job that ends by itself is told with the next wake.
  - [ ] **S888** — Wake after a time with `wake --within TIME`, naming what still runs and stopping nothing.
  - [ ] **S889** — Wake on a line of a job's redacted log with `wake <id> --on-output TEXT`, or when the job ends first.
- [ ] **F129 — Security hardening** (M13) (P2) (after `F38`, `F54`, `F9`)
  - [ ] **S534** — Review the permission check, subagents, and providers as attack surfaces, and fix or record every finding.
