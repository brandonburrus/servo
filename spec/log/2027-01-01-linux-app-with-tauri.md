---
type: Log Entry
---

- The [Linux app](../tech/linux-app.md) (`F160`) is the Mac app's Tauri shell and page instead of an Electron app, by the owner's choice ([ADR-0189](../adr/0189-the-linux-app-is-the-mac-app-s-shell.md)).
  WebKit's sandbox is always on, and canvases wait until each has a process of its own.
