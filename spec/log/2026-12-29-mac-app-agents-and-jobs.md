---
type: Log Entry
---

- The [Mac app](../tech/mac-app.md#the-panel) shows the agents of a session in its panel, opens the conversation of one to write to it or stop it, and has the
  [background jobs](../tech/mac-app.md#background-jobs) behind a button (`S1014`). While agents work, their number stands over the message field.
- An app lists, reads, and stops background jobs with [`jobs.*`](../tech/rpc.md#what-the-session-connection-gains), and reads all that a command of an agent printed
  with `output.read` and its `agent`.
