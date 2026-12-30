---
type: Log Entry
---

- The third part of [workflows](../tech/workflows.md#what-is-built) is built, which completes them: scripts that decide the next steps, `setup` and
  `servo workflow setup`, workflows as steps of others, and [automations that start one](../tech/automations.md#starting-a-workflow) without a model.
- The Python helper is in the folder of each run, in place of `~/.servo/cache/`.
- `servo workflow setup` refuses what the rules would ask about, in place of asking in the terminal, as every headless run does.
