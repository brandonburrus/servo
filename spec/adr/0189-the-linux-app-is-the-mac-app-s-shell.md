---
type: Architecture Decision Record
title: "ADR-0189: The Linux app is the Mac app's shell, and draws with the system's WebKitGTK"
description: The Linux app is built from the Tauri shell and the page of the Mac app instead of Electron, always with WebKit's sandbox, and without canvases until each has a process of its own.
tags: [spec, adr, desktop, security]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0189: The Linux app is the Mac app's shell, and draws with the system's WebKitGTK

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0088](0088-the-linux-app-is-electron-and-needs-no-server.md)
**Builds on**: [ADR-0150](0150-the-mac-app-is-a-tauri-app.md)

## Context

ADR-0088 chose Electron when the Mac app was still to be written in Swift. Since then the Mac app
[became a Tauri app](0150-the-mac-app-is-a-tauri-app.md) whose page is shared with the web interface. An Electron app would now be a second shell beside it.

What was tried on Ubuntu 24.04 on 2027-01-01, with Tauri 2.13.1 and WebKitGTK 2.52.6:

- The page draws correctly, and a package without `servo` takes 6 MB.
- **WebKit's sandbox is off.** Tauri has [no setting for it](https://github.com/tauri-apps/wry/issues/935). WebKit has one for its environment, `WEBKIT_FORCE_SANDBOX`, which turns it on for each of its pages, and the page still works, with a real `servo rpc`.
- **A canvas runs in the same process as the page**, so a hole in WebKit would let it speak to Servo as the owner.

What ADR-0088 said of WebKitGTK still holds: Ubuntu stays on 2.52 while WebKit is at 2.54, and the fix of a
[known hole](https://ubuntu.com/security/CVE-2026-135055) is deferred. The owner knew this and chose Tauri.

## Decision

1. **The Linux app is the shell of the Mac app**, built for Linux. What calls a system is in a module for each. This replaces point 1 of ADR-0088.
2. **WebKit's sandbox is always on**, through WebKit's own variable. A process can't change its environment safely once it runs, so the app starts itself once more with it. It then looks at the page's process, and ends when that has no sandbox.
3. **There are no canvases on Linux** until each has a web view and a process of its own.
4. **The rest of ADR-0088 stays**: `servo rpc` without a server, an unsigned `.deb`, and an update program that takes nothing from the owner's side.

## Alternatives Considered

- **Electron**, as ADR-0088 had it. It brings a Chromium that is patched quickly and gives each canvas a process. It is a second shell with its own runtime, a package of
  about 130 MB, and a new version every two months.
- **Waiting for Tauri with its own Chromium.** It would solve the late fixes. It is an alpha version.
- **A copy of Tauri's package `wry`** with one line that turns the sandbox on. It works too, and would have to follow each new version by hand.
- **Tauri without the sandbox**, as it comes. A hole in WebKit would reach every file of the owner.

## Consequences

- **The safety of the window depends on the distribution.** A reply is drawn from a list of tags and nothing is loaded from the network, which leaves little to attack WebKit with.
- **WebKit does not document the variable**, so a version could drop it. The app would then say so and not start, and the test of the real app would fail.
- Nothing of Servo's has to be released for a fix in WebKit, and nothing of Servo's can hurry one.
- The look depends on the system's WebKitGTK and its graphics drivers.
- The page names keys and places by its system, which `servo web` on Linux gains from too.

## Revisit When

- Tauri with its own Chromium is stable.
- A hole in WebKitGTK that can be reached through a reply stays open in Ubuntu.

## Related

[ADR-0088](0088-the-linux-app-is-electron-and-needs-no-server.md) · [ADR-0112](0112-the-browser-is-a-part-of-the-mac-app.md) · [ADR-0150](0150-the-mac-app-is-a-tauri-app.md) · [Linux app](../tech/linux-app.md)
