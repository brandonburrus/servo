---
type: Log Entry
---

- A session shows a [pull request](../tech/mac-app.md#pull-requests) only when it worked on it: it or an agent of it committed there, pushed, or opened it, or it was started from it. Before, each session in a folder showed that of the branch the folder was on, also one that only asked something there.
- The app asks GitHub again when the turn of such a session ends, so a new pull request shows at once instead of after up to 10 minutes.
