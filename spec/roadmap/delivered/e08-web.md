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

- [x] **F162 — Passkey sign-in** (M16) (P3) (after `F71`) ([ADR-0175](../../adr/0175-a-passkey-comes-on-top-of-the-browsers-key.md), [spec](../../tech/web.md#passkeys), [code](../../../plugins/web/src/passkey.rs), [browser test](../../../app/page/test/web.test.ts))
  - [x] **S739** — Design and add a passkey that is asked for when the page is opened after a pause.
  - [x] **S740** — Make it the default, and move browsers that already have a key: each is offered one, once.
