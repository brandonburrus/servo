---
type: Log Entry
---

- The [Mac app](../tech/mac-app.md) is a Tauri app in `app/`, and no longer planned in Swift, by owner decision ([ADR-0150](../adr/0150-the-mac-app-is-a-tauri-app.md)). Its first part is there
  (`S967`): the sidebar, sessions, and the conversation. It is not released.
- [`app.bash_verbosity` and `app.transcript_verbosity`](../tech/config.md) say how much of a conversation the Mac app shows, and apps read them with
  [`config.app`](../tech/rpc.md), by owner decision. Both are unreleased.
