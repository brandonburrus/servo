---
type: Roadmap
title: "E7 Desktop App: open"
description: "Unfinished features and slices of the Desktop App epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E7 — Desktop App: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e07-desktop.md](../delivered/e07-desktop.md)

- [ ] **F67 — Visual session inspector** (M14) (P3) (after `F22`, `F66`) ([spec](../../tech/mac-app.md#the-release-after-the-first))
  - [ ] **S184** — View events, prompt/context, and stored requests and their verification status.
- [ ] **F66 — Mac app** (M14) (P3) (after `F157`, `F139`, `F125`, `F75`) ([ADR-0082](../../adr/0082-native-mac-app-over-servo-rpc.md), [spec](../../tech/mac-app.md))
  - [ ] **S182** — Drive Servo from a native Mac app through `servo rpc`, linking no crate of Servo's and carrying a `servo` of its own version.
  - [ ] **S183** — Open a session that a terminal has open, and the other way around, with both able to type and to answer.
  - [ ] **S722** — Show every session in a sidebar by what needs the owner, in windows and tabs, where closing one stops nothing.
  - [ ] **S723** — Show and drive the whole conversation: steering, waiting messages, slash commands, completion, search, and questions and approvals that no stray key can answer.
  - [ ] **S188** — Attach files by drop and paste, and show pictures.
  - [ ] **S323** — Show changes with hunks, colors, and one or two columns, comment on lines, and show the tree of agents.
  - [ ] **S724** — Notify the owner with actions, where a command that is shown whole and stays in the sandbox can be approved once.
  - [ ] **S725** — Show who needs the owner in the menu bar, and start or steer a session from a small window with a shortcut.
  - [ ] **S726** — Release the app signed and notarized with each version, signed in CI after the owner approves, and update it.
- [ ] **F158 — Mac integrations** (M14) (P3) (after `F66`) ([spec](../../tech/mac-app.md#the-release-after-the-first))
  - [ ] **S727** — Show sessions in widgets.
  - [ ] **S728** — Offer actions to Shortcuts and Siri, and session titles to Spotlight.
  - [ ] **S729** — Start a session from Finder, and take text, links, and pictures from other apps.
- [ ] **F160 — Linux app** (M18) (P3) (after `F71`, `F163`)
  - [ ] **S730** — Put the web interface in a window of its own on Linux, with notifications, and package it.
- [ ] **F161 — Windows app** (M21) (P5) (after `F160`, `F41`)
  - [ ] **S731** — Offer the same app on Windows, once Servo runs there.
- [ ] **F68 — Extensions and canvases** (M17) (P3) (after `F66`)
  - [ ] **S185** — Design and document the extension/canvas contribution boundary.
  - [ ] **S186** — Open a canvas through that boundary and manage it independently of the session turn.
  - [ ] **S187** — Deliver a browser canvas on embedded Chromium (CEF) that the model drives and the owner can take over, distinct from browser access to Servo itself.
