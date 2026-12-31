---
type: Log Entry
---

- Plugins offer each other [services](../tech/plugin-system.md#other-contribution-traits) with one method and
  one handle, `Registry::service` and `HostContext::service`, and a build has at most one of each.
- The connection between a session and its surface speaks protocol 5: an error keeps its details, and a message
  that a surface cannot read [counts as lost](../tech/detached-sessions.md#versions-and-updates).
- A reader checks the version of [`session.resumed`](../tech/protocols.md#event-schema) as it does that of
  `session.created`.
- What a module of the SDK or of core makes public is exported with the module, and `task verify:changed` runs
  [the invariants](../tech/quality.md) for the crates they read.
- A plugin runs a command to its end with [`SessionCtx::run_to_end`](../tech/plugin-system.md#hooks), and the values that
  can cross the connection are [held to its protocol number](../tech/detached-sessions.md#versions-and-updates).
- [The action](../tech/github-action.md#who-may-start-it) with `allow-untrusted` needs a checkout without the job's token.
