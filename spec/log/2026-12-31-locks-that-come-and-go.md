---
type: Log Entry
---

- On Linux the entry of a linked worktree [can only be read](../tech/executors.md) for two seconds after a lock is put on it. A command could still fail to start when git took its lock away in the milliseconds before.
