---
type: Log Entry
---

- `servo run` no longer ends with an error on a Linux machine without `ps` after it started background jobs: Servo [reads `/proc`](../tech/sessions.md) there.
