# Servo 

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://github.com/brandonburrus/servo/raw/HEAD/.github/banner-dark.png" />
  <img src="https://github.com/brandonburrus/servo/raw/HEAD/.github/banner-light.png" alt="Servo — Agentic AI harness designed for simplicity, transparency, and extensibility" width="100%" />
</picture>

This crate only reserves a name. It has no functionality yet.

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

> [!NOTE]
> Servo is currently a highly experimental hobbyist project and is subject to breaking changes every release until 1.0, at which point the project will strive to maintain backwards compatibility.

## License

`servo-agent-plugin-automations` is [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md).
