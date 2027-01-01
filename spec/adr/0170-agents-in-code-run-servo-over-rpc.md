---
type: Architecture Decision Record
title: "ADR-0170: Agents built in code run the servo program, and reach only their own commands"
description: The SDK for building agents starts servo and speaks servo rpc, has a type with a few standard commands and one with bash alone, and lets bash run nothing but the agent's commands until the developer opens a shell.
tags: [spec, adr, sdk, protocol, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0170: Agents built in code run the servo program, and reach only their own commands

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amended by**: [ADR-0177](0177-an-agent-in-code-has-a-shell.md) · [ADR-0179](0179-three-crates-where-the-sdk-was-one.md)
**Builds on**: [ADR-0001](0001-single-bash-tool-progressive-disclosure.md) · [ADR-0010](0010-publishable-crates.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md)

## Context

The owner wants developers to build their own agents with `servo-agent-sdk`, as they do with LangChain or the Claude Agent SDK. The crate has the contract for plugins and the wire types, and no loop. The loop is in
`servo-agent-core`, which depends on the SDK. The parts of a session are put together in the CLI.

Servo is made for an owner at their own computer. The users of such an agent can be strangers, and nobody watches the terminal.

## Decision

1. **The SDK starts the `servo` program and speaks `servo rpc`**, in Rust, then TypeScript, then Python. The Rust part is a feature of the existing crate.
2. **There are two types.** `Agent` has a few standard commands, such as `skill`. `AgentLoop` has `bash` and nothing else. Memory, jobs, subagents, and the rest are opt-in for both.
3. **The developer's functions are commands in `bash`**, with subtools as subcommands. They are called back over the connection and run in the developer's program.
4. **With nothing set, `bash` runs only the agent's own commands**, in both types. Servo parses the line and calls the command. No shell is started. A shell in an empty folder or in a workspace is the developer's explicit choice and needs the sandbox.
5. **An agent has its own home** and reads nothing of the owner's Servo. Its sessions end with the program.
6. **The SDKs are MIT and the program stays FSL-1.1-MIT.** An SDK and the program have the same minor version until 1.0.

1, 2, 4, and 6 and the order of the languages are the owner's decisions of 2026-12-30.

## Alternatives Considered

- **The loop as a library, by depending on core.** No second process. It would make core's inside a public API, bring 257 crates where the SDK has 45, put the FSL into every program that links it, and leave TypeScript and Python needing another way.
- **Tools as MCP servers only.** It works today. Each one needs a port or a program, and a keychain or a workaround for its password.
- **The developer's functions as tools of the model.** Familiar from other SDKs. It breaks ADR-0001, and every request carries every schema.
- **A shell in an empty sandboxed folder as the default.** Pipes and `jq` would work. It gives strangers a computer to run programs on, and does not start in a container without user namespaces, where many agents run. It is one line away.
- **That shell for `AgentLoop` only.** The type with less in it would reach more, and changing the type would change the security.
- **Checking the line and then giving it to a shell.** Any gap in the check would be a way out.
- **One type with switches.** The owner chose two, so that the common case is short and the bare one is honest.

## Consequences

- **`bash` in an agent is often no shell.** A model tries a pipe, reads the refusal, and does without. How often that costs a request is measured before the first release.
- **A built-in that runs programs needs a shell.** `Jobs` is refused without one, since `job start -- <program>` is a plain call of an own command.
- **Without a shell, the model needs `read`** for long output and the files of a skill.
- **There is still one tool.** The new part is an executor that starts nothing.
- **The packages are large**: about 30 MB to download for each platform.
- **`servo rpc` has a second kind of client**, which is not the owner's app. Its methods for this are not a public protocol.
- **Core's own commands become optional.** An agent has a list of what it is offered.
- **The model reads another introduction**, which the owner approves before it merges.

## Revisit When

- Refused pipes cost real agents many requests.
- Developers in Rust ask for an agent without a second process.
- Servo 1.0 is released.

## Related

[Building agents in code](../tech/agent-sdk.md) · [servo rpc](../tech/rpc.md) · [Executors](../tech/executors.md) · [ADR-0047](0047-feature-gated-sdk-crate.md)
