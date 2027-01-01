---
type: Log Entry
---

- [Plugins that are programs](../tech/plugin-system.md#plugins-that-are-programs) add tools, hooks, slash commands, prompt text, and a status to a
  session, in TypeScript and without compiling Servo (`F53`, `F85`, [ADR-0181](../adr/0181-a-plugin-from-outside-is-a-program-beside-its-session.md)).
  Their [protocol](../tech/protocols.md#external-plugin-protocol) replaces the draft that mirrored the Rust traits.
