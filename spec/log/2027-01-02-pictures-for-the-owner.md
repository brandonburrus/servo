---
type: Log Entry
---

- `view-image` became `image view`, and [`image show`](../tech/pictures.md#showing-the-owner-a-picture) is new (`F238`): the model puts pictures in the conversation, and two can be compared with a line that is dragged. `browser picture --show` does the same with a page.
- `CommandIo::show` is new, and so is the event `pictures.shown`, with [schema version 19](../tech/protocols.md#event-schema).
