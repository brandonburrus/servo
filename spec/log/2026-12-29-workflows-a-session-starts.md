---
type: Log Entry
---

- A session can start, check, and read a [workflow that it wrote in its temporary folder](../tech/workflows.md), which was refused because that folder is among Servo's own
  files. One of a project that is not trusted is refused with that reason, and not as one that does not exist.
- A question of a plugin [is not waited for in a run that nobody watches](../tech/auto-merge.md), so a workflow whose check finds something is refused at once there.
