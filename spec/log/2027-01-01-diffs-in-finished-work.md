---
type: Log Entry
---

- In the Mac app, [finished work](../tech/mac-app.md#what-comes-first) says how many files changed and by how many lines, and a command that changed files opens to their diffs (`S1148`).
- [`checkpoints`](../tech/visibility.md#sdk-additions) tells what one command changed: `ChangeSource::commands`, `changes.commands`, and the view `command`. The protocol of a session's connection is 9 for it.
- `servo rpc` has `sessions.changes` and `sessions.file_changes`, which read the same of a [session that nobody has open](../tech/rpc.md#about-sessions).
