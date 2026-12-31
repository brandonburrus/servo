---
type: Log Entry
---

- On Linux a command also starts while git or Servo [makes a worktree](../tech/executors.md) of the same repository. The sandbox held the short-lived `locked` file of the new worktree, and bubblewrap refused a command once that was gone.
