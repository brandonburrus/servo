# Servo

A personal AI coding agent harness. One model-facing tool (`bash`), commands
instead of tool definitions, and features that ship as plugins you can delete.
It is inspired by [microsoft/FreeHand](https://github.com/microsoft/FreeHand).

The model sees a prompt, a workspace, and one tool. Model-facing capabilities
are commands on its `PATH`, one line each in the prompt and documented through
`--help`. Frontends are plugins too: the terminal UI is a surface you start, not
a command the model reads. Skills, subagents, MCP servers, and background jobs
are planned plugins; this build links `core`, `headless`, and the terminal UI.

There is no sandbox yet: every command runs on your machine with your
permissions. Servo removes the provider key's variable from a command's
environment, but that is environment filtering, not a permission boundary: an
unsandboxed command can still reach the key another way, such as the process
environment or a file you keep it in. Treat a model's command as a command you
typed yourself.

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
| [`LICENSE.md`](LICENSE.md) | FSL-1.1-MIT; the SDK crate is [MIT](LICENSE-MIT), and the vendored `scripts/okf/` scripts are [Apache-2.0](scripts/okf/LICENSE) |

## License

`servo-agent-sdk` is [MIT](LICENSE-MIT) so plugins and external tools can depend
on it freely. Everything else is
[FSL-1.1-MIT](LICENSE.md): usable for any purpose that is not a competing
product or service, converting to MIT two years after each release. The exception
is the vendored OKF validator and scan scripts under [`scripts/okf/`](scripts/okf/),
which are unchanged third-party files from the Open Knowledge Format project and
stay [Apache-2.0](scripts/okf/LICENSE). The reasoning is in
[`spec/adr/0006-licensing.md`](spec/adr/0006-licensing.md) and
[`spec/adr/0010-publishable-crates.md`](spec/adr/0010-publishable-crates.md).
