---
type: Log Entry
---

- Long lists and tables, commands in a git checkout, and listings of many sessions [are faster](../tech/quality.md#what-grows-with-a-session). The checkpoint after a
  command is [taken while the model reads its output](../tech/plugin-system.md#checkpoints-plugin), and the next command waits for it.
