---
type: Architecture Decision Record
title: "ADR-0150: The Mac app is a Tauri app, and shares its page with the web interface"
description: The Mac app's window shows a page in TypeScript and React in the system's web view, with a small Rust shell around it, instead of being written in Swift.
tags: [spec, adr, desktop]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-29T00:00:00Z" }
---

# ADR-0150: The Mac app is a Tauri app, and shares its page with the web interface

**Status**: Accepted
**Date**: 2026-12-29
**Deciders**: @brandonburrus
**Amends**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0112](0112-the-browser-is-a-part-of-the-mac-app.md)
**Amended by**: [ADR-0183](0183-nothing-in-the-mac-app-is-see-through.md)

## Context

ADR-0082 made the Mac app native. Its first part was built in Swift: the sidebar, sessions, and the conversation. It worked, but
many small differences from the design were left, and each one took interface code of its own to remove. The web interface needs
the same screens again, so every one of them would be designed once and built twice.

The same part was then built with Tauri and compared side by side. It was closer to the design, and the owner preferred it.

## Decision

1. **The Mac app is a [Tauri](https://tauri.app) app** in `app/`. `app/page` is a page in TypeScript and React, which the system's web view draws.
   `app/shell` is a small program in Rust that owns the window, the menu bar, and the `servo rpc` process.
2. **The page is made to be shared.** It reaches everything outside of itself through one interface (`Host`), so the
   [web interface](../tech/web.md) can use the same page with another one behind it.
3. **The rest of ADR-0082 stays**: the app comes first, reaches Servo only through `servo rpc`, and links no crate of Servo's.
4. **The shell is a Cargo workspace of its own.** Neither `servo` nor a published crate gets a dependency from it.
5. **The glass of the sidebar comes from a plugin that calls a private interface of Apple's** (`tauri-plugin-liquid-glass`). Without it the
   sidebar has an ordinary blur.
6. **What the page may do is listed**: it loads nothing from the network, and calls only the commands that the shell names.

## Alternatives Considered

- **Going on in Swift.** The best fit with macOS, and the least memory. Two sets of screens to keep in step, and the most work for each detail of the design.
- **Electron.** It draws the same everywhere and brings its own browser. It is several times as large, uses more memory, and starts more slowly.

## Consequences

- **Widgets, Shortcuts, and the like need Swift beside the app** when they are built, as ADR-0082 said. The owner accepts that.
- **The look depends on the web view of each macOS version**, so it has to be looked at on each one that the app supports.
- **Apple can change the private interface** in any release, and the Mac App Store would refuse it. The app does not go there anyway.
- **More packages to keep up to date**, in JavaScript and in Rust, which Dependabot watches.
- **The logic of the [browser](../tech/browser.md) is no longer a Swift package.** How Chromium gets into the window is settled when it is built.
- **How the app updates itself is open again**, because Tauri has an updater of its own.
- **The Swift types of `servo rpc` have no user in this repository.** They stay until somebody decides otherwise.

## Revisit When

- The web view cannot meet the [performance targets](../tech/mac-app.md#performance-targets).
- A new macOS breaks the glass and its plugin does not follow.

## Related

[ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0112](0112-the-browser-is-a-part-of-the-mac-app.md) · [ADR-0088](0088-the-linux-app-is-electron-and-needs-no-server.md) · [Mac app](../tech/mac-app.md)
