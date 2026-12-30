---
type: Log Entry
---

- The second part of [workflows](../tech/workflows.md#what-is-built) is built: questions to the owner, changing, saving, and resuming a run, looking in on a long one, one agent
  for every round, files and images as results, worktrees that a run owns, and `servo run --workflow`.
- A file that a step hands on [stays in the folder of the run](../tech/workflows.md#values), and later steps get its path, in place of a copy for each.
- `servo run --workflow` is always refused from a `bash` call, also where an entry allows `workflow start`.
