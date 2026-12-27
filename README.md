# Servo 

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/banner-dark.png" />
  <img src=".github/banner-light.png" alt="Servo — Agentic AI harness designed for simplicity, transparency, and extensibility" width="100%" />
</picture>

## Install

On macOS or Linux:

```sh
curl -fsSL https://getservo.dev/install.sh | sh
```

Or with Cargo, which is the way to install until 0.20.0 is out:

```sh
cargo install servo-agent
```

See [Installing Servo](https://getservo.dev/docs/install/) for more.

## First-time Setup

Start Servo in a project folder:

```sh
servo
```

The first time, it helps you pick a provider, add its API key, and choose a model. Your choices are saved in `~/.servo/config.json`, and `/provider add` adds another provider later.

See [Set Up a Model Provider](https://getservo.dev/docs/setup-provider/) for more.

Servo supports OpenAI-compatible Chat Completions APIs, the Anthropic Messages API, the OpenAI Responses API, and Google's Interactions and Generate Content APIs.

## Design Philosophy

Servo is designed with three key tenets in mind:

1. **Simplicity**: Modern LLMs are smart, and less is more. Servo provides a single `bash` tool and a base system prompt under 100 tokens.
2. **Transparency**: You should be able to see exactly what the model is seeing and doing, down to the low-level API call. Session transcripts and system prompts are completely inspectable at any time.
3. **Extensibility**: Everything beyond the core loop is a plugin. Even built-in components like the interactive session TUI are registered as plugins and can be disabled.

## License

`servo-agent-sdk` is [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT) so plugins and external tools can depend on it freely.
Everything else is [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md).
