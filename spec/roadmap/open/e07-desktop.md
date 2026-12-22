---
type: Roadmap
title: "E7 Desktop App: open"
description: "Unfinished features and slices of the Desktop App epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E7 — Desktop App: open

**Index**: [Roadmap](../../ROADMAP.md)

- [ ] **F65 — Session RPC service (proposed)** (M14) (P3) (after `F4`)
  - [ ] **S180** — Expose session operations to out-of-process clients over a wire-protocol RPC; the transport, framing, and wire format are chosen later, and no client depends on stdio.
  - [ ] **S181** — Negotiate the protocol version and report server version, plugins, and capabilities.
  - [ ] **S249** — Open a session in the requested workspace and return its ID.
  - [ ] **S250** — Open a stored session and return its ID and snapshot or an actionable refusal.
  - [ ] **S251** — Return session summaries filtered by workspace or across workspaces when requested.
  - [ ] **S252** — Queue input for a session and return its turn ID.
  - [ ] **S253** — Interrupt the active turn; an idle session is unchanged.
  - [ ] **S254** — Return the committed session view without altering it.
  - [ ] **S255** — Replay committed events from the requested cursor and emit live event notifications without double delivery.
  - [ ] **S256** — Apply an approval decision only to the named pending approval (after `F36`).
  - [ ] **S257** — Route a registered slash command and deliver its output as events, without sending the command as a model turn.
  - [ ] **S258** — Return the reconstructed body and verification status for the requested event (after `F22`).
  - [ ] **S259** — Return the workspace prompt, tool definitions, and per-contribution sizes.
  - [ ] **S260** — Verify every supported operation over the chosen RPC transport, including writer-lock denial and reattachment to the event stream after reconnect.
  - [ ] **S168** — Drive a full session through the session RPC wire types over an in-process transport once the RPC contract is chosen, beyond individual wire round trips.
- [ ] **F67 — Visual session inspector** (M14) (P3) (after `F22`, `F65`)
  - [ ] **S184** — View events, prompt/context, and stored requests and their verification status.
  - [ ] **S323** — Inspect a pending diff in depth: per-file hunks, syntax highlighting, and side-by-side or unified layout, with no editing. The rich surface is desktop and web; the TUI keeps the basic review from `S296`.
- [ ] **F69 — Additional desktop inputs** (M14) (P3)
  - [ ] **S188** — Attach an image and inspect how it reaches the request (after `F14`).
- [ ] **F66 — Shared desktop sessions** (M14) (P3) (after `F65`)
  - [ ] **S182** — Drive a `servo` process from Tauri without linking the TUI.
  - [ ] **S183** — Open CLI sessions from desktop and vice versa, while enforcing the existing writer lock.
- [ ] **F68 — Extensions and canvases** (M14) (P3) (after `F66`)
  - [ ] **S185** — Design and document the extension/canvas contribution boundary.
  - [ ] **S186** — Open a canvas through that boundary and manage it independently of the session turn.
  - [ ] **S187** — Deliver a first browser canvas distinct from browser access to Servo itself.
- [ ] **F70 — Cross-client read-only following (conditional)** (M14) (P3) (after `F65`)
  - [ ] **S190** — Revisit this if a desktop surface needs to watch an active CLI session.
  - [ ] **S191** — If needed, follow committed events without a writer lock and report interrupted or lagged viewing accurately.
