# Servo

Agentic AI harness designed for simplicity, transparency, and extensibility ⚡️

Design inspired by the [Microsoft FreeHand](https://github.com/microsoft/FreeHand) project, exposes only a single `bash` tool to the model, and uses a plugin-based extensible architecture.

## Docs

| Doc | What it answers |
|---|---|
| [`spec/ARCHITECTURE.md`](spec/ARCHITECTURE.md) | Constraints, system context, crate map, and the decision register |
| [`spec/PRD.md`](spec/PRD.md) | What Servo is for, who it is for, and what it must do |
| [`spec/ROADMAP.md`](spec/ROADMAP.md) | Component deliverables, implementation status, and milestone gates |
| [`spec/product/`](spec/product/index.md) | Journeys, acceptance requirements, open questions |
| [`spec/tech/`](spec/tech/index.md) | Loop, providers, executors, sessions, config, surfaces, quality |
| [`spec/adr/`](spec/adr/index.md) | Decisions and why they were made |

## Secrets

Provider keys can live in the OS keychain through the removable `secrets`
plugin. Values never go in config, session logs, or diagnostics.

```sh
servo secret set provider/openai   # reads the value from stdin, without echo on a terminal
servo secret ls                   # names and last-updated time, never values
servo secret get provider/openai   # prints the value; refused under SERVO_BASH
servo secret rm provider/openai
```

A provider without `api_key_env` or `api_key_secret` reads the default secret
`provider/<name>`; set `providers.<name>.api_key_secret` to choose another
logical name. Keychain entries use the `servo-agent/` prefix internally.
`api_key_secret` is user config only; `api_key_env` remains the alternative
source, and `SERVO_API_KEY_ENV` overrides either source at the endpoint level.

The plugin also redacts common secret formats, authorization tokens, named
credentials, URL userinfo, PEM private keys, and exact stored values from bash
output before the model sees it, and from user messages and model requests.
Redaction reports only `[redacted]` and the count.

Setting `plugin.secrets.disabled: true` removes keychain storage and lookup,
`servo secret` operations (the command reports the disabled plugin), and
redaction hooks; providers that need a keychain key then fail at startup with an
error naming the plugin. Telemetry keeps its
independent credential sanitizer. `SERVO_BASH` hiding and refusal of `servo
secret` is an implicit guardrail, not a security boundary: the real boundary is
the executor and OS keychain access controls.

Known limits: spill files under `outputs/` and live `tool.output` transient
streams are not rewritten, and pattern matching cannot catch encoded or
transformed copies of a secret.

## License

`servo-agent-sdk` is [MIT](LICENSE-MIT) so plugins and external tools can depend on it freely.
Everything else is [FSL-1.1-MIT](LICENSE.md).
