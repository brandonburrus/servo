---
type: Log Entry
---

- The [Mac app](../tech/mac-app.md#what-comes-first) attaches files to a message by drop, paste, or a button, completes `@` and `#`, and shows the pictures of a sent message (`S188`).
  [`servo rpc`](../tech/rpc.md) gains `files.attach`, `workspaces.references`, and `sessions.blob` for it, which work before a session is open.
