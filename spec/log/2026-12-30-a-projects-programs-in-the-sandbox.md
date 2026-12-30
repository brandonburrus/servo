---
type: Log Entry
---

- A trusted project's stdio [MCP servers](../tech/mcp.md#containment) and command [hooks](../tech/plugin-system.md) run in the sandbox of the model's
  commands ([ADR-0153](../adr/0153-a-projects-programs-run-as-commands-do.md)). `mcp.outside_sandbox` and `hooks.outside_sandbox` in the user config let one out.
