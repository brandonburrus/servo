---
type: Log Entry
---

- Commands in the sandbox can use the owner's [SSH agent, and `gh` through Servo](../tech/executors.md#ssh-agents-and-gh) ([ADR-0193](../adr/0193-commands-use-the-owners-logins-without-holding-them.md)). They hold no login, and `gh` changes only the project's own repositories.
- In plan mode and in a read-only agent, the `bash` of macOS can make [its files for here-documents](../tech/plans.md#what-can-be-written) in the project.
- The model is told when [a line that ended without an error](../tech/executors.md#escalation-on-denial) was refused a login or the config of the repository.
