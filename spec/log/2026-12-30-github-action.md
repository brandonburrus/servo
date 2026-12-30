---
type: Log Entry
---

- The [GitHub Action](../tech/github-action.md) is built (`F156`), and is published from `getservo/servo-action`. The owner approved its new inputs and its new home.
- On a Linux runner it keeps Servo [apart from the job](../adr/0162-the-action-keeps-servo-apart-from-its-job.md), so a command has neither root nor the job's token.
- On Linux Servo closes its own process to other programs of the same user, everywhere, and `SERVO_API_KEY_FILE` hands it a key that [no program it starts inherits](../tech/config.md#configuration).
