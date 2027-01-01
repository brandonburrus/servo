---
type: Log Entry
---

- [The nightly fuzzing compiles its targets once](../tech/quality.md), in a job before the runs, and compiles core in parts and with less optimization. Before, each target's job compiled core for itself, which had grown past the 10 minute limit, so no night had run to its end since 2026-12-25.
