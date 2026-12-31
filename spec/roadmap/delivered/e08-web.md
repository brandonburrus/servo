---
type: Roadmap
title: "E8 Web Interface: delivered"
description: "Finished features and slices of the Web Interface epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# E8 — Web Interface: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e08-web.md](../open/e08-web.md)

- [x] **F162 — Passkey sign-in** (M16) (P3) (after `F71`) ([ADR-0176](../../adr/0176-a-passkey-comes-on-top-of-the-browsers-key.md), [spec](../../tech/web.md#passkeys), [code](../../../plugins/web/src/passkey.rs), [browser test](../../../app/page/test/web.test.ts))
  - [x] **S739** — Design and add a passkey that is asked for when the page is opened after a pause.
  - [x] **S740** — Make it the default, and move browsers that already have a key: each is offered one, once.
- [x] **F163 — Web changes and agents** (M16) (P3) (after `F71`, `F125`, `F100`) ([spec](../../tech/web.md#the-page), [browser test](../../../app/page/test/web.test.ts))
  - [x] **S324** — Show changes as the Mac app does (`S323`), with comments on lines.
  - [x] **S738** — Show agents, background jobs, and automations.
