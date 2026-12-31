---
type: Roadmap
title: "E11 Plugin SDK: open"
description: "Unfinished features and slices of the Plugin SDK epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E11 — Plugin SDK: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e11-sdk.md](../delivered/e11-sdk.md)

- [ ] **F80 — Version compatibility** (M19) (P3)
  - [ ] **S211** — From 1.0, keep public API and protocol changes additive within a major version.
  - [x] **S212** — Define and test supported older event logs and what readers report for unsupported versions.
- [ ] **F227 — Agents in code, TypeScript** (P4) (after `F226`). The package `servo-agent-sdk` on npm.
  - [ ] **S1085** — The same types, tools, and built-ins as in Rust, held to the same cases against a scripted model.
  - [ ] **S1086** — The `servo` program comes with the package, for macOS and Linux on both processors.
- [ ] **F228 — Agents in code, Python** (P4) (after `F227`). The package `servo-agent-sdk` on PyPI, with `@tool` and `@subtool`.
  - [ ] **S1087** — The same types, tools, and built-ins, from annotated functions and classes, held to the same cases.
  - [ ] **S1088** — Wheels for each platform carry the `servo` program.
- [ ] **F82 — Python SDK (deferred)** (after `F81`, `F53`, `F80`)
  - [ ] **S215** — Demonstrate a subprocess command from a typed, decorated Python function with discoverable help.
- [ ] **F83 — TypeScript SDK (deferred)** (after `F82`)
  - [ ] **S216** — Demonstrate a TypeScript external plugin through the same host protocol.
