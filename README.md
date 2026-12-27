# Servo 

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/banner-dark.png" />
  <img src=".github/banner-light.png" alt="Servo — Agentic AI harness designed for simplicity, transparency, and extensibility" width="100%" />
</picture>

## Install

On macOS or Linux, on arm64 or x86_64:

```sh
curl -fsSL https://getservo.dev/install.sh | sh
```

> **Note:** the install script works from release 0.20.0 on. Until that is out, install with Cargo.

The script checks the download against the checksum of its release and puts `servo` in `~/.local/bin`. It never uses `sudo`. `servo update` installs newer releases later.

With a Rust toolchain, 1.94 or newer, you can build Servo from crates.io instead:

```sh
cargo install servo-agent
```

Add `--no-default-features` to leave out the terminal interface, voice input, and OpenTelemetry trace export, for a machine that only runs `servo run`.

Check that it works with `servo --version`. [Installing Servo](https://getservo.dev/docs/install/) has more, such as choosing a version or folder.

## First-time Setup

Open a terminal in a project folder and start Servo:

```sh
servo
```

With no model configured, it leads you through setting one up:

1. **Pick a provider.** One whose API key is already in your environment is marked, and so is a model server running on your machine.
2. **Give its key.** Servo uses the environment variable it found, or keeps a key you paste in your operating system's keychain.
3. **Choose a model.** Servo checks the key by asking the provider for its models, and new sessions start on the one you pick.

Your choices are saved in `~/.servo/config.json`. `/provider add` adds another provider later, and `/model` switches between their models.

To set up from a script, without questions:

```sh
export ANTHROPIC_API_KEY="your-key-here"
servo provider add anthropic --model claude-opus-5-6 --default
```

You can also write the file yourself:

```json
{
  "model": {
    "default": "openai/gpt-6.2-sol"
  },
  "providers": {
    "openai": {
      "preset": "openai",
      "api_key_env": "OPENAI_API_KEY"
    }
  }
}
```

[Set Up a Model Provider](https://getservo.dev/docs/setup-provider/) covers GitHub Copilot, gateways, and providers that are not listed.

Servo supports OpenAI-compatible Chat Completions APIs, the Anthropic Messages API, the OpenAI Responses API, and Google's Interactions and Generate Content APIs.

## Design Philosophy

Servo is designed with three key tenets in mind:

1. **Simplicity**: Modern LLMs are smart, and less is more. Servo provides a single `bash` tool and a base system prompt under 100 tokens.
2. **Transparency**: You should be able to see exactly what the model is seeing and doing, down to the low-level API call. Session transcripts and system prompts are completely inspectable at any time.
3. **Extensibility**: Everything beyond the core loop is a plugin. Even built-in components like the interactive session TUI are registered as plugins and can be disabled.

## License

`servo-agent-sdk` is [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT) so plugins and external tools can depend on it freely.
Everything else is [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md).
