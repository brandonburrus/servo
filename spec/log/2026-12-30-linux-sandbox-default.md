---
type: Log Entry
---

- The third part of the [Linux sandbox](../tech/executors.md#linux-containment) is built, which completes it (`F39`): it is on by default where
  bubblewrap runs, and Servo says at the start of a session when it cannot ([ADR-0168](../adr/0168-linux-has-a-sandbox-where-one-can-run.md)).
- A refused command on Linux is [offered another run](../tech/executors.md#escalation-on-denial). What was refused is read from its output.
- [Security](../SECURITY.md) says what stays open: systems that cannot run bubblewrap, and protected names that nothing has yet.
