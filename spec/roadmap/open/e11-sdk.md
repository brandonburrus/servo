---
type: Roadmap
title: "E11 Plugin SDK: open"
description: "Unfinished features and slices of the Plugin SDK epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E11 — Plugin SDK: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e11-sdk.md](../delivered/e11-sdk.md)

- [ ] **F80 — Version compatibility** (M19) (P3)
  - [ ] **S211** — From 1.0, keep public API and protocol changes additive within a major version.
  - [x] **S212** — Define and test supported older event logs and what readers report for unsupported versions.
- [ ] **F226 — Agents in code, Rust** (P3) (after `F157`). [Spec](../../tech/agent-sdk.md), [ADR-0170](../../adr/0170-agents-in-code-run-servo-over-rpc.md). The owner approved the direction on 2026-12-30 and has not said to build it.
  - [ ] **S1077** — `bash` runs only the agent's own commands: the line is parsed and the command called, with no process started. Tests try every other form of a line.
  - [ ] **S1078** — `servo rpc` opens a session from a description, with a home of its own, a list of offered commands, the developer's instructions, and a key that is on no disk. A test with a full home of the owner shows that none of it is read.
  - [ ] **S1079** — `command.run` and `command.cancel`: a tool or subtool of the program is a command with flags from its schema, and an interrupt reaches it.
  - [ ] **S1080** — The feature `agent` of the crate: `Agent`, `AgentLoop`, `Tool`, sessions, streams, typed answers in an open session, limits, permission and question handlers, and `read` where there is no shell.
  - [ ] **S1081** — `Shell::scratch` and `Shell::workspace` in the sandbox on macOS and Linux, with a list of reads, and a refusal to start where the sandbox cannot run.
  - [ ] **S1082** — The built-ins `Memory` with a store for each scope, `Subagents` held to the defined agents, `Jobs`, which needs a shell, `Web`, `Mcp`, and `ContextFiles`, each with typed options.
  - [ ] **S1083** — Sessions end with the program, also when it is killed, within 5 seconds.
  - [ ] **S1084** — A guide with an example that takes the user from the session, and the license sentence in the words that the owner approved.
- [ ] **F227 — Agents in code, TypeScript** (P4) (after `F226`). The package `servo-agent-sdk` on npm.
  - [ ] **S1085** — The same types, tools, and built-ins as in Rust, held to the same cases against a scripted model.
  - [ ] **S1086** — The `servo` program comes with the package, for macOS and Linux on both processors.
- [ ] **F228 — Agents in code, Python** (P4) (after `F227`). The package `servo-agent-sdk` on PyPI, with `@tool` and `@subtool`.
  - [ ] **S1087** — The same types, tools, and built-ins, from annotated functions and classes, held to the same cases.
  - [ ] **S1088** — Wheels for each platform carry the `servo` program.
- [ ] **F82 — Python SDK (deferred)** (after `F81`, `F53`, `F80`)
  - [ ] **S215** — Demonstrate a subprocess command from a typed, decorated Python function with discoverable help.
- [ ] **F83 — TypeScript SDK (deferred)** (after `F82`)
  - [ ] **S216** — Demonstrate a TypeScript external plugin through the same host protocol.
