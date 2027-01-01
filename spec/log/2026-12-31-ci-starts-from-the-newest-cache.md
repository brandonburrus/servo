---
type: Log Entry
---

- A CI job without a cache for its dependencies [starts from the newest one of the job](../tech/quality.md), not from that of the commit before, which may have none. Without any, a macOS part runs into its 10 minute limit.
