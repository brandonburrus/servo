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
- [ ] **F68 — Canvases and pages** (M17) (P3) (after `F66`, `F71`) ([ADR-0085](../../adr/0085-pages-and-panels-share-one-locked-frame.md), [spec](../../tech/canvases.md))
  - [ ] **S185** — Run a page in a locked frame in the Mac app and the web interface, and prove in a test that no known way out works beyond those the design names.
  - [ ] **S186** — Show, replace, read, and close a page with `canvas`, answered once it is drawn, and bring it back with its session.
  - [ ] **S741** — Ask the owner about each site a page wants, for that page and session, with entries in config.
  - [ ] **S742** — Put what a page says at the message field as the page's own, and let the owner point at something and add a note.
- [ ] **F164 — Browser canvas** (M17) (P3) (after `F68`, `F166`) ([ADR-0086](../../adr/0086-a-browser-the-model-drives-asks-for-each-site.md), [spec](../../tech/browser.md))
  - [ ] **S743** — Show in a prototype that Chromium starts from beside a signed app with its sandbox on, or put it inside. It waits for nothing and can be done now.
  - [ ] **S187** — Drive embedded Chromium (CEF) with `browser`: open, read, click, type, wait, console, and network, in a tab that the owner sees and can take over.
  - [ ] **S744** — Open a session's own servers freely and ask about every other site, held by the plugin and by a proxy, with passwords, files, and scripts left to the owner.
  - [ ] **S745** — Give the model pictures from a command, over every provider API.
  - [ ] **S746** — Publish a signed Chromium for each new CEF after the owner approves, download it on first use, update it, and say when it is old.
- [ ] **F165 — Panels** (M17) (P3) (after `F68`) ([ADR-0085](../../adr/0085-pages-and-panels-share-one-locked-frame.md), [spec](../../tech/canvases.md#panels))
  - [ ] **S747** — Show the pages of MCP servers (MCP Apps), with their calls decided by the permission rules.
  - [ ] **S748** — Let a plugin add a panel through the SDK that calls the plugin, follows the session, and keeps data.
  - [ ] **S749** — Let a panel start, message, and stop sessions of its project, once the owner approved that plugin.
