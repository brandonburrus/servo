---
type: Log Entry
---

- Specified [building agents in code](../tech/agent-sdk.md) with `servo-agent-sdk`: `Agent` and `AgentLoop`, opt-in memory, jobs, and subagents, and the developer's own tools, over `servo rpc`. Rust, then TypeScript, then Python.
  By the owner's decision ([ADR-0170](../adr/0170-agents-in-code-run-servo-over-rpc.md)), `bash` runs only the agent's commands until the developer opens a shell. Nothing is built.
