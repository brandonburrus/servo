---
type: Log Entry
---

- Built [agents in code](../tech/agent-sdk.md) for Rust (`F226`), as the feature `agent` of `servo-agent-sdk`, and accepted [ADR-0170](../adr/0170-agents-in-code-run-servo-over-rpc.md). A program describes an agent in
  `sessions.open`, and its functions are called back over the connection. The spec now has what was built where the plan said otherwise: memory asks nobody, and a job ends with the answer that started it.
  `session.interrupt` has `run`, and `sessions.close` has `delete`.
