---
type: Architecture Decision Record
title: "ADR-0112: The browser is a part of the Mac app"
description: The browser canvas is built into the Mac app, with no plugin or crate of its own, nothing for it in the terminal, and no Linux version. The session's host only passes its command on and asks the owner.
tags: [spec, adr, desktop, browser]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0112: The browser is a part of the Mac app

**Status**: Proposed
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0086](0086-a-browser-the-model-drives-asks-for-each-site.md) · [ADR-0088](0088-the-linux-app-is-electron-and-needs-no-server.md)
**Amended by**: [ADR-0150](0150-the-mac-app-is-a-tauri-app.md) · [ADR-0156](0156-the-mac-app-has-one-crate-with-unsafe-code.md)
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md)

## Context

ADR-0086 put the browser's logic into a plugin, `browser`, so that it could be tested without the app and used again by the
Linux app, for which ADR-0088 planned it as a later step. The plugin would have been in every session, the terminal's
included, for a browser that only an app can show.

The owner decided that the browser belongs to the Mac app only. Someone in a terminal can install a command line browser
for the model, such as Vercel's agent-browser, and Servo has nothing to add to it.

## Decision

1. **The Mac app has the browser and all of its logic.** There is no `browser` plugin and no crate for it. This replaces
   point 6 of ADR-0086, and in its point 4 the app holds the rules in the plugin's place. The proxy stays in `servo rpc`.
2. **The Linux app does not get it.** This removes point 5 of ADR-0088.
3. **Only a session that was started or resumed in the Mac app has the `browser` command.** Elsewhere it does not exist, and
   the prompt does not name it.
4. **The session's host passes the command to the app, asks the owner, and keeps the answers.** The `canvas` plugin does the
   passing on.

The rest of ADR-0086 stands: which sites are asked about, what stays with the owner, and who may call the command.

## Alternatives Considered

- **A plugin with the logic**, as before. It can be tested anywhere and used by another app. No other app is to have it, and
  the terminal would carry a crate that does nothing there.
- **The command in every session, for whenever the app runs.** A session in a terminal could use the app's browser. Every
  prompt would name a command that mostly fails.
- **The app asks the owner by itself.** Fewer calls between the two. Config, earlier answers, and the rules for when nobody
  is there would then exist twice.

## Consequences

- The logic is written in Swift, and its tests need macOS.
- The Linux app and the web interface show what was done and no browser. Bringing one to Linux later means writing the logic again.
- The browser needs the `canvas` plugin.
- A session from a terminal needs `/reload` in the app before the model can use the browser.

## Revisit When

- Another app should have the browser.
- Owners often open terminal sessions in the app to use it.

## Related

[Browser canvas](../tech/browser.md) · [Canvases](../tech/canvases.md) · [ADR-0085](0085-pages-and-panels-share-one-locked-frame.md)
