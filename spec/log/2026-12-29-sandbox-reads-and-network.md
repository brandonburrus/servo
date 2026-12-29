---
type: Log Entry
---

- Commands in the macOS sandbox [read most of what Servo keeps](../tech/executors.md#macos-containment) and have the network by default (`F213`,
  [ADR-0149](../adr/0149-commands-read-servos-files-and-use-the-network.md)), by owner decision, because nearly every question was about a harmless read. They write only in the project and in package caches, ask before a build fetches new crates,
  and read no key, login, or socket. A run of an automation that a stranger can have a say in [has no network](../tech/automations.md#security). `read_deny` names more logins, and browsers. **Breaking**: `sandbox.network.mode` is `open` and not `off` where nobody set it, and host rules without a mode mean `allowlist`.
