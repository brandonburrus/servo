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

Or build from source using Cargo:

```sh
cargo install servo-agent
```

See [Installing Servo](https://getservo.dev/docs/install/) for more.

## First-time Setup

Start Servo in a project folder:

```sh
servo
```

The first time, it helps you pick a provider, add its API key, and choose a model. Servo uses your OS Keychain to securely store credentials and has built-in redaction so your keys never reach the model directly.

See [Set Up a Model Provider](https://getservo.dev/docs/setup-provider/) for more.

Servo supports OpenAI-compatible Chat Completions APIs, the Anthropic Messages API, the OpenAI Responses API, and Google's Interactions and Generate Content APIs.

## Design Philosophy

Servo is designed with three key tenets in mind:

1. **Simplicity**: Modern LLMs are smart, and less is more. Servo provides a single `bash` tool and a base system prompt under 100 tokens.
2. **Transparency**: You should be able to see exactly what the model is seeing and doing, down to the low-level API call. Session transcripts and system prompts are completely inspectable at any time.
3. **Extensibility**: Everything beyond the core loop is a plugin. Even built-in components like the interactive session TUI are registered as plugins and can be disabled.

> [!NOTE]
> Servo is currently a highly experimental hobbyist project and is subject to breaking changes every release until 1.0, at which point the project will strive to maintain backwards compatibility.

## License

`servo-agent-sdk`, `servo-agent-plugin-sdk`, and `servo-agent-protocol` are [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT) so plugins and external tools can depend on it freely.
Everything else is [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md).
