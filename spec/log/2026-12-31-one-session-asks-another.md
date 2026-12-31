---
type: Log Entry
---

- One session can [ask another](../tech/session-messages.md#asking) what it knows, also a saved one, and `session ls` lists them (`S1095`). `send`, `wake <id>`, and `&` are still planned.
- The connection between a session and its surface speaks protocol 6, because an answer to `session.ask` and the new color role `session` are values that an older one can't read.
