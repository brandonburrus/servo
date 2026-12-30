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

- [ ] **F71 — Browser surface** (M16) (P3) (after `F157`, `F36`) ([ADR-0084](../../adr/0084-the-web-interface-signs-in-with-a-key.md), [spec](../../tech/web.md))
  - [x] **S735** — Draw the screens that the Mac app's page does not have, such as signing in, and have the owner approve them before they are built.
  - [x] **S192** — Let a browser in with a one-time code and know it by a key it cannot reveal, with nothing but the page's own files served to anyone else.
  - [x] **S1032** — Let the owner set an access password that is asked for on top of the link and after 12 hours away ([spec](../../tech/web.md#an-access-password), [ADR-0160](../../adr/0160-an-access-password-comes-on-top-of-the-link.md)).
  - [ ] **S193** — Verify that another site, port, user, tailnet member, or sandboxed command can neither read a session nor start a turn.
  - [ ] **S359** — Serve on loopback only with `servo web`, keep it on with `start` and `stop`, say who is signed in, forget a browser and those it let in, and offer it to the owner's devices through Tailscale.
  - [ ] **S194** — Show and drive every session and the whole conversation from blocks, with questions and approvals.
  - [ ] **S736** — Lay out everything for a phone, and open from its home screen.
  - [ ] **S195** — Go on after a lost connection of any length without losing a message or sending one twice, and count a hidden or lost page as nobody there.
  - [ ] **S737** — Notify a browser through its push service when it asked for that, with the title and a fixed line only.
- [ ] **F163 — Web changes and agents** (M16) (P3) (after `F71`, `F125`, `F100`) ([spec](../../tech/web.md#the-release-after-the-first))
  - [ ] **S324** — Show changes as the Mac app does (`S323`), read-only, with comments on lines.
  - [ ] **S738** — Show agents, background jobs, and automations.
- [ ] **F162 — Passkey sign-in** (M16) (P3) (after `F71`) ([spec](../../tech/web.md#passkeys-later))
  - [ ] **S739** — Design and add a passkey that is asked for when the page is opened after a pause.
  - [ ] **S740** — Make it the default, and move browsers that already have a key.
- [ ] **F221 — Phone companion app** (M21) (P5) (after `F71`)
  - [ ] **S1051** — Design an app that follows sessions running on the owner's computer, answers their questions, and sends them messages: how a phone is paired, how it reaches the computer, what a notification may say, and which phones. Nothing runs on the phone itself.
