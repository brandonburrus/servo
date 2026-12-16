# Servo

Agentic AI harness designed for simplicity, transparency, and extensibility ⚡️

Design inspired by the [Microsoft FreeHand](https://github.com/microsoft/FreeHand) project, exposes only a single `bash` tool to the model, and uses a plugin-based extensible architecture.

## Docs

Public documentation for the current release and archived versions lives at
[getservo.dev](https://getservo.dev).

| Doc | What it answers |
|---|---|
| [`docs/`](docs/README.md) | Authoring, versioning, and deployment for the public docs site |
| [`spec/ARCHITECTURE.md`](spec/ARCHITECTURE.md) | Constraints, system context, crate map, and the decision register |
| [`spec/PRD.md`](spec/PRD.md) | What Servo is for, who it is for, and what it must do |
| [`spec/ROADMAP.md`](spec/ROADMAP.md) | Component deliverables, implementation status, and milestone gates |
| [`spec/product/`](spec/product/index.md) | Journeys, acceptance requirements, open questions |
| [`spec/tech/`](spec/tech/index.md) | Loop, providers, executors, sessions, config, surfaces, quality |
| [`spec/adr/`](spec/adr/index.md) | Decisions and why they were made |

## License

`servo-agent-sdk` is [MIT](LICENSE-MIT) so plugins and external tools can depend on it freely.
Everything else is [FSL-1.1-MIT](LICENSE.md).
