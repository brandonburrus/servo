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

- [ ] **F80 — Version compatibility** (M16) (P5)
  - [ ] **S210** — Verify version negotiation and explicit refusal of incompatible external clients (after `F53`).
  - [ ] **S211** — Preserve additive public API and protocol changes within the supported major version.
  - [ ] **S212** — Define and test supported older event logs and what readers report for unsupported versions.
- [ ] **F82 — Python SDK** (M16) (P4) (after `F81`, `F53`, `F80`)
  - [ ] **S215** — Demonstrate a subprocess command from a typed, decorated Python function with discoverable help.
- [ ] **F83 — TypeScript SDK** (M16) (P4) (after `F82`)
  - [ ] **S216** — Demonstrate a TypeScript external plugin through the same host protocol.
