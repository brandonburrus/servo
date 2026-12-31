---
type: Log Entry
---

- A resume, a fork, and a surface that joins close or show [the same requests and commands](../tech/sessions.md#resume-and-recovery) that a log leaves open, wherever in the log they are. A fork's log names the schema of the build that wrote it.
- A record written to a session that nobody runs is [synced at once](../tech/sessions.md#event-log).
- A process holds [the copy of an Agent Plugin](../tech/agent-plugins.md#updates) only once it loaded it, and an install that was cut off is [cleaned up](../tech/agent-plugins.md#installing) by the next change.
- Exported and logged content of several parts is redacted [before it is encoded](../tech/config.md#configuration).
