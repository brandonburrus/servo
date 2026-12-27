# Servo 

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/banner-dark.png" />
  <img src=".github/banner-light.png" alt="Servo — Agentic AI harness designed for simplicity, transparency, and extensibility" width="100%" />
</picture>

## Install

Install the latest release on macOS or Linux:
```sh
curl -fsSL https://getservo.dev/install.sh | sh
```

This puts the `servo` binary in `~/.local/bin`, after checking it against the checksum of its release. You can verify installation by calling `servo --version` and get started with `servo help`.

With a Rust toolchain you can build it from crates.io instead:
```sh
cargo install servo-agent
```

Both have the default-on terminal UI and OTLP trace export. To install without them:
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

Servo supports OpenAI-compatible Chat Completions APIs, the Anthropic Messages API, the OpenAI Responses API, and Google's Interactions and Generate Content APIs.

## Design Philosophy

Servo is designed with three key tenets in mind:

1. **Simplicity**: Modern LLMs are smart, and less is more. Servo provides a single `bash` tool and a base system prompt under 100 tokens.
2. **Transparency**: You should be able to see exactly what the model is seeing and doing, down to the low-level API call. Session transcripts and system prompts are completely inspectable at any time.
3. **Extensibility**: Everything beyond the core loop is a plugin. Even built-in components like the interactive session TUI are registered as plugins and can be disabled.

## License

`servo-agent-sdk` is [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT) so plugins and external tools can depend on it freely.
Everything else is [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md).
