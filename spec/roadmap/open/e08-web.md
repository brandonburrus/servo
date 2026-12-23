---
type: Roadmap
title: "E8 Web Interface: open"
description: "Unfinished features and slices of the Web Interface epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E8 — Web Interface: open

**Index**: [Roadmap](../../ROADMAP.md)

- [ ] **F71 — Browser surface** (M14) (P3) (after `F65`, `F36`)
  - [ ] **S192** — Define a local access boundary and expose only authorized sessions, transcripts, and session operations.
  - [ ] **S193** — Verify access outside the boundary cannot start a turn or acquire a writer lock.
  - [ ] **S359** — Make `servo web` serve loopback only, print the URL after binding, and fail clearly on bind errors.
  - [ ] **S194** — Send, stream, interrupt, and resume within the approved session boundary.
  - [ ] **S195** — Reconnect to committed history and report ownership conflicts rather than silently switching sessions.
  - [ ] **S324** — Show the same rich diff inspection as the desktop (`S323`), read-only in the browser boundary.
