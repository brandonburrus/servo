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

- [ ] **F38 — Broader command permissions (proposed)** (M9) (P3) (after `F36`, `F37`)
  - [ ] **S107** — Define ordered, command-centric `permissions.rules` as `{ command, decision: allow|ask|deny }` with no `tool` field because `bash` is the only model-facing tool; first match wins, provenance is shown, `/permissions` says which first-match entry decided and from which config source, and rules never widen sandbox containment.
  - [ ] **S108** — Define scope, revocation, and headless behavior; keep approvals distinct from containment.
- [ ] **F34 — Named persistent shells** (M10) (P3) (after `F31`)
  - [ ] **S95** — Retain cwd and environment across calls addressed to a named shell.
  - [ ] **S96** — Enforce the per-session shell limit and make loss of state explicit after a timeout reset.
  - [ ] **S97** — Close named shells with the session and verify their executor and recovery behavior.
  - [ ] **S444** — Record named persistent-shell latency against the documented target.
- [ ] **F39 — Linux containment** (M16) (P4) (after `F31`, `S129`)
  - [ ] **S109** — Select a supported Linux backend based on kernel support and implement the approved workspace policy.
  - [ ] **S110** — Verify policy, interrupt, and resume on supported Linux systems.
- [ ] **F40 — Container execution** (M16) (P4) (after `F31`, `S129`)
  - [ ] **S111** — Keep the loop on the host and run bash in a container through the executor contract.
  - [ ] **S112** — Verify workspace/socket boundaries, bounded cancellation, and orphan handling per backend.
- [ ] **F41 — Native Windows runtime** (M16) (P5)
  - [ ] **S113** — Define platform equivalents for process control, locks, and hosted command transport.
  - [ ] **S114** — Verify fresh sessions, interrupt, and resume without relying on Unix-only primitives.
