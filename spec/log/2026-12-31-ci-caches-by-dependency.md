---
type: Log Entry
---

- [CI saves a cache only when a dependency changed](../tech/quality.md#what-a-pull-request-runs). Before, any edit to a dependency table saved 6 GB again, 17 times in 42 hours, so GitHub dropped caches that were in use and the fuzzing corpus each night.
