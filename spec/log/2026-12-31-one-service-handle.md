---
type: Log Entry
---

- Plugins offer each other [services](../tech/plugin-system.md#other-contribution-traits) with one method and
  one handle, `Registry::service` and `HostContext::service`, and a build has at most one of each.
- The connection between a session and its surface speaks protocol 5: an error keeps its details, and a message
  that a surface cannot read [counts as lost](../tech/detached-sessions.md#versions-and-updates).
- A reader checks the version of [`session.resumed`](../tech/protocols.md#event-schema) as it does that of
  `session.created`.
