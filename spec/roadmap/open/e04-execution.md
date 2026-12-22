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

- [ ] **F38 — Command permissions** (M8) (P1) (after `F36`, `F37`) ([ADR-0054](../../adr/0054-command-permissions.md))
  - [ ] **S107** — Apply `permissions.commands`, a map from a command glob to `allow`, `ask`, or `deny`, to every command in every mode and in every subagent; the strictest match wins, `/permissions` says which entry decided and from which config source, and no entry widens sandbox containment.
  - [ ] **S108** — Define how long an answer lasts, how it is revoked, and that `ask` is `deny` when there is nobody to ask; keep approvals distinct from containment.
  - [ ] **S514** — Read each `bash` call into a syntax tree and check every command in it, wherever it is nested, with length and nesting capped before parsing; what cannot be read is asked about.
  - [ ] **S515** — Add `permissions.mode` with `all` (default) and `manual`, which asks the owner about each command no rule decides.
  - [ ] **S516** — Send a child's question to the surface that owns its top session, labelled with the child (after `F54`).
  - [ ] **S517** — Let a trusted project add `ask` and `deny` entries or a stricter mode, and refuse an `allow` entry or a looser mode there.
  - [ ] **S518** — Check a Servo command again when it is invoked, so a script cannot reach one that the parsed line did not show.
- [ ] **F34 — Named persistent shells** (M11) (P2) (after `F31`)
  - [ ] **S95** — Retain cwd and environment across calls addressed to a named shell.
  - [ ] **S96** — Enforce the per-session shell limit and make loss of state explicit after a timeout reset.
  - [ ] **S97** — Close named shells with the session and verify their executor and recovery behavior.
  - [ ] **S444** — Record named persistent-shell latency against the documented target.
- [ ] **F39 — Linux containment** (M17) (P5) (after `F31`, `S129`)
  - [ ] **S109** — Select a supported Linux backend based on kernel support and implement the approved workspace policy.
  - [ ] **S110** — Verify policy, interrupt, and resume on supported Linux systems.
- [ ] **F40 — Container execution** (M17) (P5) (after `F31`, `S129`)
  - [ ] **S111** — Keep the loop on the host and run bash in a container through the executor contract.
  - [ ] **S112** — Verify workspace/socket boundaries, bounded cancellation, and orphan handling per backend.
- [ ] **F41 — Native Windows runtime** (M17) (P5)
  - [ ] **S113** — Define platform equivalents for process control, locks, and hosted command transport.
  - [ ] **S114** — Verify fresh sessions, interrupt, and resume without relying on Unix-only primitives.
- [ ] **F124 — Model-decided permissions** (M10) (P2) (after `F38`) ([ADR-0054](../../adr/0054-command-permissions.md))
  - [ ] **S519** — Add the `auto` mode, in which a reviewer plugin on the `model.decision` role decides whether a command runs or is asked about, never sees command output, and asks when unsure or on error.
  - [ ] **S520** — Let a decision model such as Jev fill the role through its own adapter, by opt-in.
  - [ ] **S521** — Measure `auto` on a labelled set of commands before it becomes the default.
- [ ] **F129 — Security hardening** (M12) (P2) (after `F38`, `F54`, `F9`)
  - [ ] **S534** — Review the permission check, subagents, and provider plugins as attack surfaces, and fix or record every finding.
