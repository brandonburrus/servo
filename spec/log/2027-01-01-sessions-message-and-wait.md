---
type: Log Entry
---

- One session can [write to another](../tech/session-messages.md#sending) with `session send`, and [wait for one](../tech/session-messages.md#waiting-for-a-session) with `wake <id>` (`S1097` to `S1099`). Until the owner writes there, the stricter limits of the two hold. This completes `F231`, and [ADR-0172](../adr/0172-sessions-can-ask-and-message-each-other.md) is accepted.
- Narrower than the spec had it: a session without a sandbox refuses what a sandboxed one writes, a smaller set of hosts takes the whole network away, and a message to a session with a run at work is refused and doesn't wait.
