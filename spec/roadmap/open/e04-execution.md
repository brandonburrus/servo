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
  - [x] **S109** — Choose a backend by what supported kernels allow, and hold commands to the workspace policy with it, for owners who turn it on ([Linux containment](../../tech/executors.md#linux-containment), [ADR-0164](../../adr/0164-bubblewrap-holds-commands-on-linux.md)). Break-out attempts run in CI on Ubuntu 22.04, 24.04, and 26.04 (`plugins/sandbox/src/linux/tests.rs`).
  - [x] **S1037** — Hold host rules, the ports of jobs, and the script of an automation ([ADR-0165](../../adr/0165-servo-carries-a-linux-commands-connections.md)). Tested with a real bubblewrap in `plugins/sandbox/src/linux/tests.rs`, `cli/src/automation/script/tests.rs`, and `testing/e2e/tests/permissions.rs`.
  - [ ] **S110** — Make it the default: rerun questions for what was refused, the line and the `servo doctor` check for a computer where bubblewrap cannot run, and the promises in [security](../../SECURITY.md).
- [ ] **F40 — Container execution** (M21) (P5) (after `F31`, `S129`)
  - [ ] **S111** — Keep the loop on the host and run bash in a container through the executor contract.
  - [ ] **S112** — Verify workspace/socket boundaries, bounded cancellation, and orphan handling per backend.
- [ ] **F41 — Native Windows runtime** (M21) (P5)
  - [ ] **S113** — Define platform equivalents for process control, locks, and hosted command transport.
  - [ ] **S114** — Verify fresh sessions, interrupt, and resume without relying on Unix-only primitives.
- [ ] **F129 — Security hardening** (M13) (P2) (after `F38`, `F54`, `F9`)
  - [ ] **S534** — Review the permission check, subagents, and providers as attack surfaces, and fix or record every finding.
