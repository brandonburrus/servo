---
type: Log Entry
---

- [Pictures for the model](../tech/pictures.md) (`F232`) is built: `view-image` opens picture files as a program of the call could, core makes every picture fit, and the model sees the pictures that MCP servers return.
- `CommandIo::picture` became `CommandIo::pictures`, and `CommandIo::read_file` is new ([plugin system](../tech/plugin-system.md)). A PNG that some providers would refuse for its size goes as a JPEG.
