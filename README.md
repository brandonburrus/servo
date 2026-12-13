# servo

A personal AI coding agent harness. One model-facing tool (`bash`), commands
instead of tool definitions, and features that ship as plugins you can delete.

```mermaid
flowchart LR
  model[model] -- bash tool --> loop[fixed loop]
  loop -- command index --> cmds[commands]
  cmds --> plugins[plugins]
  plugins --> tui[terminal frontend]
  plugins --> mcp[MCP servers]
  plugins --> skills[skills]
  plugins --> subagents[subagents]
  loop -- executor --> proc[processes on this machine]
```

The whole harness is small on purpose: the model sees a prompt, a workspace, and
one tool. Everything else it might want — MCP servers, skills, subagents, jobs,
memory — is a command it discovers by running `--help`. That keeps the loop
stable while the capability surface grows without bound.

## No sandbox

In M0 every command the model runs executes on your machine with your
permissions: there is no sandbox yet. A session can read, write, and delete
anything you can, and a command it runs sees your environment — minus the API
key, which is withheld from commands and sent only to the endpoint. Treat a
model's command as a command you typed yourself, and run servo where that is
acceptable. Sandboxing is the executor's job and arrives as a different
`Executor`; the milestones are in
[`spec/product-spec.md`](spec/product-spec.md).

## Status

The loop, the `chat-completions` provider, one command tool, session persistence,
resume, the plugin system, and the terminal frontend are built. The M0 scope and
done criteria are in [`spec/product-spec.md`](spec/product-spec.md). The surface's
own numbers come from `python3 scripts/tui-bench.py` against a release build: 14ms cold start,
0.2ms keypress to render, 7MB idle resident set.

## Docs

| Doc | What it answers |
|---|---|
| [`spec/README.md`](spec/README.md) | Reading order and milestone map |
| [`spec/product-spec.md`](spec/product-spec.md) | What servo is for, who it is for, what M0 means |
| [`spec/tech-spec.md`](spec/tech-spec.md) | How it is built: loop, tools, sessions, surfaces |
| [`spec/tech/plugin-system.md`](spec/tech/plugin-system.md) | Plugin lifecycle and contribution points |
| [`spec/tech/protocols.md`](spec/tech/protocols.md) | Event log, dispatcher RPC, `serve` protocol |
| [`spec/adr/`](spec/adr/README.md) | Decisions and why they were made |
| [`AGENTS.md`](AGENTS.md) | Invariants and conventions for contributors |

## Build

Prerequisites: Rust (pinned by `rust-toolchain.toml`), [`task`](https://taskfile.dev),
[`uv`](https://docs.astral.sh/uv/). Install them however you prefer on macOS
(`brew install go-task rustup uv`), then:

```sh
task setup          # pinned toolchain + musl targets, cargo tools, uv environment
task verify:changed  # the crates you touched: fmt, clippy, nextest
task run -- --help
```

CI runs the whole gate as parallel jobs on every PR: `Format`, `Lint`,
`Dependency audit` (advisories, licenses, sources, and the plugin dependency
rule), `Test` (unit, integration, and doctests), and `End-to-end`, with a
`Verification gate` job that requires all five. Every PR check has a 10 minute
hard cap and an 8 minute soft cap: past 8 minutes the gate warns, and the job is
optimized, parallelized, or sharded instead of being given a longer timeout.

Locally, run only what the change needs; `task verify` runs that same full gate in
one place when you want to reproduce CI.

`zig` is only needed for `task build:musl` (static Linux binaries for the eval
harness): `brew install zig`.

Musl cross-builds need a *rustup-managed* toolchain, because Homebrew's `rust`
ships no cross-target std. If `task build:musl` reports that the active `rustc`
has no musl std, put rustup first for that shell:

```sh
rustup target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl
PATH="$HOME/.cargo/bin:$PATH" task build:musl
```

## Layout

```
core/              servo-core          loop, sessions, command runtime
sdk/protocol/      servo-protocol      wire types                      (MIT)
sdk/plugin-api/    servo-plugin-api    plugin contract                 (MIT)
cli/               servo-cli           the `servo` binary
plugins/tui/       servo-tui           terminal frontend
plugins/jobs/      servo-plugin-jobs   background jobs as commands
testing/fixture-plugin/ servo-fixture-plugin test-only plugin (`fixtures` feature)
testing/testkit/   servo-testkit       in-process fakes
testing/e2e/       servo-e2e           real-binary end-to-end suite
evals/benchmark/   servo-bench         Harbor benchmark adapter        (Python)
spec/                                  product and technical specs, ADRs
```

## License

`servo-protocol` and `servo-plugin-api` are [MIT](LICENSE-MIT) so plugins and
external tools can depend on them freely. Everything else is
[FSL-1.1-MIT](LICENSE.md): usable for any purpose that is not a competing
product or service, converting to MIT two years after each release. The reasoning
is in [`spec/adr/0006-licensing.md`](spec/adr/0006-licensing.md).
