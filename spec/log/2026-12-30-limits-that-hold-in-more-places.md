---
type: Log Entry
---

- `ask` and `deny` entries for a command also cover it [behind options](../tech/permissions.md#how-a-command-is-decided).
- `skills.global_dirs` is [user-only](../tech/config.md), and a project's HTTP hook names only secrets that start with
  `hooks-` or `hooks/` ([hooks](../tech/plugin-system.md)).
- A run that a stranger had a say in [passes that on](../tech/automations.md#security) to later runs in its session.
- `servo mcp approve` [prints what it approved](../tech/mcp.md), and [Copilot's program](../tech/copilot.md#signing-in) gets a short list of the owner's environment.
