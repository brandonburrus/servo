---
type: Log Entry
---

- [Reflection suggests a hook](../tech/reflection.md#a-command-that-could-be-a-hook) for a command that the owner wants to run every time. It runs at the end of each turn, by the owner's decision. A handler can name a program on `PATH`, and `ConfigAdmin::add_project_hook` writes one with the project still trusted (`S1053`).
