---
type: Log Entry
---

- [Tests](../tech/mac-app.md#testing) use the Mac app's page in WebKit, in CI, as an owner would. They also measure whether lines are level and buttons can be clicked.
- They found six bugs, fixed with them: a new session's new name was lost, a project without sessions had no files, a click beside the `+` menu did not close it, opening
  finished work at the end moved the text, and the project's `×` and the arrow of finished work stood too low.
