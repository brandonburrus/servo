# Servo

Agentic AI harness designed for simplicity, transparency, and extensibility ⚡️

Design inspired by the [Microsoft FreeHand](https://github.com/microsoft/FreeHand) project, exposes only a single `bash` tool to the model, and uses a plugin-based extensible architecture.

## Install

Get the latest release by installing from crates.io:
```sh
cargo install servo-agent
```

This installs the `servo` binary with the default-on terminal UI, you can verify installation by calling `servo --version` and get started with `servo help` .

To install without the built-in TUI:
```bash
cargo install servo-agent --no-default-features
```

## First-time Config Setup

Servo reads its user config from `~/.servo/config.json`. For a first-time setup using OpenAI, create the file with:

```json
{
  "model": {
    "default": "openai/gpt-6.2-sol"
  },
  "providers": {
    "openai": {
      "base_url": "https://api.openai.com/v1",
      "api_key_env": "OPENAI_API_KEY"
    }
  }
}
```

Then export the API key named by `api_key_env`:

```sh
export OPENAI_API_KEY="your-api-key"
```

To use another OpenAI-compatible endpoint, add a provider under `providers`
with its `base_url` and `api_key_env`, and point `model.default` at it as
`<provider>/<model-id>`.

Servo currently only supports the OpenAI-compatible chat completions API model (future providers are planned but not implemented yet).

## Design Philosophy

Servo is designed with three key tenets in mind:

1. **Simplicity**: Modern LLMs are smart, and less is more. Servo provides a single `bash` tool and a base system prompt under 100 tokens.
2. **Transparency**: You should be able to see exactly what the model is seeing and doing, down to the low-level API call. Session transcripts and system prompts are completely inspectable at any time.
3. **Extensibility**: Everything beyond the core loop is a plugin. Even built-in components like the interactive session TUI are registered as plugins and can be disabled.

## Docs

Public documentation for the current release and archived versions lives at
[getservo.dev](https://getservo.dev).

| Doc | What it answers |
|---|---|
| [`docs/`](https://github.com/brandonburrus/servo/blob/main/docs/README.md) | Authoring, versioning, and deployment for the public docs site |
| [`spec/ARCHITECTURE.md`](https://github.com/brandonburrus/servo/blob/main/spec/ARCHITECTURE.md) | Constraints, system context, crate map, and the decision register |
| [`spec/PRD.md`](https://github.com/brandonburrus/servo/blob/main/spec/PRD.md) | What Servo is for, who it is for, and what it must do |
| [`spec/ROADMAP.md`](https://github.com/brandonburrus/servo/blob/main/spec/ROADMAP.md) | Component deliverables, implementation status, and milestone gates |
| [`spec/product/`](https://github.com/brandonburrus/servo/blob/main/spec/product/index.md) | Journeys, acceptance requirements, open questions |
| [`spec/tech/`](https://github.com/brandonburrus/servo/blob/main/spec/tech/index.md) | Loop, providers, executors, sessions, config, surfaces, quality |
| [`spec/adr/`](https://github.com/brandonburrus/servo/blob/main/spec/adr/index.md) | Decisions and why they were made |

## License

`servo-agent-sdk` is [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT) so plugins and external tools can depend on it freely.
Everything else is [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md).
