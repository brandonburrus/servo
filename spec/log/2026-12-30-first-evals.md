---
type: Log Entry
---

- The pilot of the [evals](../tech/quality.md#testing-strategy) ran twice. It says too little to compare arms yet, and showed flaws of the harness that are fixed: attempts at the same time waited
  for each other forever, a model could read the earlier session's log in place of a memory, and Servo was asked for whole replies, which end after 120 seconds.
