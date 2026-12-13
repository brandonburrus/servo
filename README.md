# Servo

A personal AI coding agent harness. One model-facing tool (`bash`), commands
instead of tool definitions, and features that ship as plugins you can delete.
It is inspired by [microsoft/FreeHand](https://github.com/microsoft/FreeHand).

The model sees a prompt, a workspace, and one tool. Everything else — MCP
servers, skills, subagents, background jobs, the terminal UI — is a command it
discovers at runtime. The loop stays fixed while the capability surface grows.

There is no sandbox yet: every command runs on your machine with your
permissions, minus the API key. Treat a model's command as a command you typed
yourself.

## Docs

| Doc | What it answers |
|---|---|
| [`spec/index.md`](spec/index.md) | Reading order and spec index |
| [`spec/PRD.md`](spec/PRD.md) | What Servo is for, who it is for, and what it must do |
| [`spec/ARCHITECTURE.md`](spec/ARCHITECTURE.md) | Constraints, system context, crate map, and the decision register |
| [`spec/ROADMAP.md`](spec/ROADMAP.md) | Component deliverables, implementation status, and milestone gates |
| [`spec/product/`](spec/product/index.md) | Journeys, acceptance requirements, open questions |
| [`spec/tech/`](spec/tech/index.md) | Loop, providers, executors, sessions, config, surfaces, quality |
| [`spec/adr/`](spec/adr/index.md) | Decisions and why they were made |
| [`AGENTS.md`](AGENTS.md) | Invariants, layout, build commands, and commit conventions for contributors |
| [`LICENSE.md`](LICENSE.md) | FSL-1.1-MIT; the two SDK crates are [MIT](LICENSE-MIT) |

## License

`servo-protocol` and `servo-plugin-api` are [MIT](LICENSE-MIT) so plugins and
external tools can depend on them freely. Everything else is
[FSL-1.1-MIT](LICENSE.md): usable for any purpose that is not a competing
product or service, converting to MIT two years after each release. The reasoning
is in [`spec/adr/0006-licensing.md`](spec/adr/0006-licensing.md).
