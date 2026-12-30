---
type: Log Entry
---

- Linux has a sandbox that the owner can turn on, `sandbox.mode: "linux"`. Each command runs under
  [bubblewrap](../tech/executors.md#linux-containment) ([ADR-0164](../adr/0164-bubblewrap-holds-commands-on-linux.md)).
  Host rules, rerun questions, and the default follow in `F39`.
