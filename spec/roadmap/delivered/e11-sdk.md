---
type: Roadmap
title: "E11 Plugin SDK: delivered"
description: "Finished features and slices of the Plugin SDK epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E11 — Plugin SDK: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e11-sdk.md](../open/e11-sdk.md)

- [x] **F79 — Public Rust API and wire crates** (M1) ([SDK](../../../plugin-sdk), [crate names](../../adr/0010-publishable-crates.md), [license decision](../../adr/0006-licensing.md))
  - [x] **S207** — Place plugin contracts and wire types in the MIT SDK crate with protocol modules re-exported at root.
  - [x] **S208** — Keep plugins independent of `servo-agent-core`; enforce the dependency direction in verification.
  - [x] **S209** — Round-trip representative event, message, and prompt types independently of a transport.
- [x] **F81 — Rust SDK distribution** (M3)
  - [x] **S440** — Rename crates to the `servo-agent` prefix while keeping the `servo` binary and default-on TUI feature. ([ADR-0010](../../adr/0010-publishable-crates.md))
  - [x] **S452** — Set manifest publish flags, make the CLI a library plus thin binary, and move the fixture binary to E2E. ([ADR-0042](../../adr/0042-published-set-from-manifests.md), [ADR-0013](../../adr/0013-publish-the-secrets-plugin.md), [ADR-0016](../../adr/0016-publish-the-sandbox-plugin.md), [ADR-0020](../../adr/0020-publish-the-context-and-compaction-plugins.md), [ADR-0024](../../adr/0024-publish-the-skills-plugin.md))
  - [x] **S453** — Release through the repository skill: one release PR, then local publish, tag, and GitHub Release. ([ADR-0014](../../adr/0014-local-releases-with-the-release-skill.md))
  - [x] **S213** — Publish manifest-defined crates in dependency order through the release skill and publish script.
- [x] **F122 — SDK contract pass** (M19) (after `F79`)
  - [x] **S503** — Make protocol and plugin contracts additive and wire-safe with versioning, schemas, owned types, and SDK features. ([ADR-0046](../../adr/0046-typed-plugin-contract-and-host-only-sdk-surface.md), [ADR-0047](../../adr/0047-feature-gated-sdk-crate.md), [ADR-0048](../../adr/0048-canonical-content-blocks-and-protocol-v3.md))
- [x] **F226 — Agents in code, Rust** (P3) (after `F157`). [Spec](../../tech/agent-sdk.md), [ADR-0170](../../adr/0170-agents-in-code-run-servo-over-rpc.md).
  - [x] **S1077** — The agent's own commands run without a question in any part of a line of `bash`, and any other program is held to the sandbox and the permission mode. Tests try pipes, loops, redirects, and scripts.
  - [x] **S1078** — `servo rpc` opens a session from a description, with a home of its own, a list of offered commands, the developer's instructions, and a key that is on no disk. A test with a full home of the owner shows that none of it is read.
  - [x] **S1079** — `session.command.run` and `session.command.cancel`: a tool or subtool of the program is a command with flags from its schema, and an interrupt reaches it. Tests: `testing/e2e/tests/built_agents.rs`, as for the slices below.
  - [x] **S1080** — The feature `agent` of the crate: `Agent`, `AgentLoop`, `Tool`, sessions, streams, typed answers in an open session, limits, and permission and question handlers.
  - [x] **S1081** — `Shell::scratch` and `Shell::workspace` in the sandbox on macOS and Linux, with a list of reads, and a refusal to start where the sandbox cannot run.
  - [x] **S1082** — The built-ins `Memory` with a store for each scope, `Subagents` held to the defined agents, `Jobs`, which needs a shell, `Web`, `Mcp`, and `ContextFiles`, each with typed options.
  - [x] **S1083** — Sessions end with the program, also when it is killed, within 5 seconds.
  - [x] **S1084** — A guide with an example that takes the user from the session, and the license sentence in the words that the owner approved.
- [x] **F235 — One crate for agents, one for plugins** (M19) (after `F226`). [ADR-0179](../../adr/0179-three-crates-where-the-sdk-was-one.md), [crate features](../../tech/plugin-system.md#crate-features).
  - [x] **S1132** — `servo-agent-protocol` holds the wire types and the data that processes exchange. Its schema snapshots are those of the former crate, apart from names of crates in descriptions.
  - [x] **S1133** — `servo-agent-plugin-sdk` holds what a plugin is written against, and every built-in plugin depends on it. `task deps:rule` holds them to it.
  - [x] **S1134** — `servo-agent-sdk` holds the types for agents in code and nothing else. Tests: `testing/e2e/tests/built_agents.rs` and `testing/e2e/tests/agents_guide.rs`.
- [x] **F237 — An API for agents like that of other SDKs** (M19) (after `F235`). [Building agents in code](../../tech/agent-sdk.md).
  - [x] **S1135** — An agent has a name, one list of tools for its own and Servo's, `run`, `run_as`, `stream`, a context before any of them, and results with what they used. Tests: `testing/e2e/tests/built_agents.rs`.
  - [x] **S1136** — An agent of an agent is an ordinary one with its own tools, which the agent above it is not offered. Test: `what_only_a_subagent_has_is_not_offered_to_the_agent_above_it`.
  - [x] **S1137** — Hooks before and after a line, before a request, and at the end of a run, in the program. One that fails lets nothing through. Tests: `hooks_see_and_change_what_the_agent_and_those_below_it_do`, `a_hook_that_fails_lets_nothing_through`.
  - [x] **S1138** — The guide shows each, and its examples run as tests in `testing/e2e/tests/agents_guide.rs`.
- [x] **F227 — Agents in code, TypeScript** (P4) (after `F226`). The package `servo-agent-sdk` on npm. [Building agents in code](../../tech/agent-sdk.md#in-typescript).
  - [x] **S1085** — The same types, tools, and built-ins as in Rust, held to the same cases against a scripted model. ([E2E](../../../testing/e2e/tests/agents_in_languages.rs))
  - [x] **S1086** — The `servo` program comes with the package, for macOS and Linux on both processors. ([Distribution](../../tech/distribution.md#the-npm-package))
- [x] **F228 — Agents in code, Python** (P4) (after `F227`). The package `servo-agent-sdk` on PyPI, with `@tool` and `@subtool`. [Building agents in code](../../tech/agent-sdk.md#in-python).
  - [x] **S1087** — The same types, tools, and built-ins, from annotated functions and classes, held to the same cases. ([E2E](../../../testing/e2e/tests/agents_in_languages.rs))
  - [x] **S1088** — Wheels for each platform carry the `servo` program. ([Distribution](../../tech/distribution.md#the-sdk-on-pypi))
- [x] **F82 — Python SDK for plugins** (M20) (after `F81`, `F53`, `F80`)
  - [x] **S215** — Demonstrate a subprocess command from a typed, decorated Python function with discoverable help. ([E2E](../../../testing/e2e/tests/outside_plugins.rs))
- [x] **F83 — TypeScript SDK for plugins** (M20) (after `F82`)
  - [x] **S216** — Demonstrate a TypeScript external plugin through the same host protocol. ([E2E](../../../testing/e2e/tests/outside_plugins.rs))
