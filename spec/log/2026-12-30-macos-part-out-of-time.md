---
type: Log Entry
---

- The macOS parts save their Cargo cache on `main` [also when they fail](../tech/quality.md#testing-strategy), so one that ran
  out of time no longer leaves the next run to start from nothing.
- A build without the web interface's page no longer compiles `servo` again each time.
