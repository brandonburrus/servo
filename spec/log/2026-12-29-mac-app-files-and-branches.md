---
type: Log Entry
---

- The [Mac app](../tech/mac-app.md#the-panel) shows the files of a project in its side panel and attaches lines of them (`S870`). Its [branch menu](../tech/mac-app.md#the-branch-menu)
  switches and makes branches, starts a session in a new worktree, and moves one there.
- [`servo rpc`](../tech/rpc.md#about-sessions) has `workspaces.branches`, `workspaces.switch`, `sessions.move_to_worktree`, and `base` for a new session.
- `excerpts` can hold [a part of their lines](../tech/terminal-attachments.md#lines-of-a-file), with `part`, so that the app attaches exactly the text that is selected.
- The app [edits files](../tech/mac-app.md#editing-a-file), and they save by themselves. `files.write` saves a text only over the one that the owner began with.
