# AGENTS.md

Servo is a personal AI coding agent harness: a minimal model-facing core (one
`bash` tool, progressive command disclosure, model-managed context) with Claude
Code-level features shipped as removable plugins.

Read `spec/index.md` first. It is the map: PRD, architecture, roadmap, topic
specs, and decision records. Product truth is `spec/PRD.md`; the visual system
of the terminal surfaces is `spec/DESIGN.md`. A subsystem with its own
`AGENTS.md` (`cli/`, `core/src/connection/`, `plugins/tui/`, `plugins/mcp/`,
`plugins/context-files/`, `plugins/agents/`) keeps its rules there; read it before
working in that directory.

## Invariants

Breaking one of these is a design change, not a refactor, and needs an ADR in
`spec/adr/`.

- **One model-facing tool.** `bash`. Anything new the model can do is a *command*
  reachable through it, never a second tool definition.
- **The loop is fixed.** Plugins contribute commands, hooks, providers, executors,
  and frontends. They do not run their own loop or mutate conversation directly.
- **Providers are thin encoders.** The canonical transcript is Servo's own; a
  provider only encodes it for the wire (`encode` must be deterministic).
- **Frontends are plugins.** `servo-agent-core` must compile and pass its tests
  with no frontend linked; the desktop surface will never link `servo-agent-tui`.
  `cargo check -p servo-agent --no-default-features` holds the CLI to the same
  rule.
- **Sandboxing is the executor's job**, not the tool's. A different sandbox is a
  different `Executor`.
- **Licenses split.** `servo-agent-sdk` is MIT; everything else is FSL-1.1-MIT,
  except the vendored OKF scripts under `scripts/okf/` (Apache-2.0), which stay
  unmodified. Plugins may depend only on the SDK (`task deps:rule`).
- **Names are prefixed `servo-agent`**, because `servo` is Mozilla's on crates.io.
  The CLI crate is `servo-agent` and its `[[bin]]` is still `servo`.
- **Releases go through `/release`**, never by hand: no `cargo publish`, release
  tag, or release GitHub Release outside the skill, a crate's first version
  included. crates.io versions are immutable, so never reuse one.
- **Manifests define the published set.** A crate is published unless it sets
  `publish = []`. Never hardcode a crate list or count in scripts, docs, or
  release tooling; changing the policy needs an ADR
  ([ADR-0042](spec/adr/0042-published-set-from-manifests.md)).
- `unsafe_code` is forbidden workspace-wide.

## Working rules

- **Ask the owner first** about contracts. During planning, review every CLI
  command, API integration, and data schema (flags, config keys, wire types,
  events, trait signatures) with them before implementing it.
- **The spec is the source of truth, not a history.** Update it in the same change
  that makes it false, and fix a stale line where you find it, whoever caused it.
  If the right resolution of a drift is unclear, stop and ask the owner.
- **Docs describe only what ships.** `docs/content/latest/` never mentions
  planned or unimplemented behavior. Editions under `docs/content/versions/` are
  frozen. Use the `docs-prose` skill for pages.
- **Agent access rule.** A command that would trouble the agent (an interactive
  surface) or expose sensitive information is hidden from agent help and refused
  for agent bash calls (`SERVO_BASH`). Sensitive output is redacted before the
  model sees it. `SERVO_BASH` is a guardrail, not the security boundary.
- **Plugin session state** lives under `SessionCtx::plugin_dir()` or
  `SessionHandle::plugin_dir(id)`, never at the session directory's top level. The
  host creates nothing there, a fork does not copy it, and the `macos` executor
  write-denies it, so a plugin can trust what it finds
  ([ADR-0034](spec/adr/0034-checkpoints-plugin.md)).
- **New plugin:** use the `add-plugin` skill.
- `todo!()` and `unimplemented!()` are denied by clippy. Land a compiling stub or
  nothing.
- Feature work has a deliverable ID in `spec/roadmap/` before it reaches `main`.
  Read `spec/ROADMAP.md` (an index with generated tables) and the one epic file
  you need. After editing one, run `task spec:roadmap`; a finished feature's block
  moves from `open/` to `delivered/`. If the work is outside the Terminal MVP
  milestone, say so in the PR description.
- Never open a GitHub issue unless the owner asked. A review comment is fixed on
  the pull request it was raised on, even when it looks out of scope; if the right
  fix is unclear, the owner decides.
- Commits and PR titles follow [Conventional Commits](https://www.conventionalcommits.org):
  `type(scope)!: summary`, imperative, lower case, no trailing period. Scopes:
  `core`, `cli`, `tui`, `protocol`, `plugin`, `jobs`, `evals`, `spec`, `sandbox`,
  `deps`. One logical change per commit, the why in the body, `Refs: ADR-0004`
  when it implements a decision, and a `BREAKING CHANGE:` footer with `!`.

## Checks

`task --list` is authoritative. Run the minimum the change needs; CI runs the rest.

| The change touches | Run |
|---|---|
| Rust code | `task verify:changed` (format, clippy, and tests for the touched crates and their dependents) |
| Process behavior: signals, resume, sandboxing | also `task test:e2e`, which builds the binaries first |
| `spec/` only | `task spec:check` |
| `docs/` only | `task docs:check` (needs `npm ci` in `docs/` once per checkout) |
| A manifest, the lockfile, `rust-toolchain.toml`, `Taskfile.yml`, `scripts/`, `.github/` | `task verify`, the full local gate |

Also use the full `task verify` to reproduce a CI failure, or before committing
code you have not otherwise run.

- `cargo nextest run -p servo-agent-e2e` alone does not rebuild `servo`, so it
  tests a stale binary. Use `task test:e2e`.
- Homebrew's Rust can shadow rustup's, which breaks `task coverage`,
  `task build:musl` (also needs `zig`), and mixed builds. Prefix those with
  `PATH="$HOME/.cargo/bin:$PATH"`.
- New code arrives with the tests that keep its crate above its coverage floor:
  95% for `servo-agent-core`, 85% for the rest (`task coverage`).
- A CI job that passes 8 minutes gets optimized or split, never a longer timeout;
  10 minutes is the hard cap.
- A `SessionStart` hook deletes `target/` from linked worktrees idle for 24 hours,
  so a resumed worktree may rebuild from nothing (`task clean:stale` by hand).

Other tasks worth knowing: `task setup`, `task run -- ...`, `task snap` (review
`insta` snapshots), `task docs:dev`, and `task docs:config` (rewrites the config
reference tables from `core/src/config/schema.rs` and the published schema,
`docs/public/config.json`; run it after any config key changes). What CI requires
and why is in [quality](spec/tech/quality.md).

## Layout

[Architecture](spec/ARCHITECTURE.md) has the crate map with what each plugin does.

| Path | Crate | Role |
|---|---|---|
| `core/` | `servo-agent-core` | Loop, sessions, command runtime, prompt, built-in provider and executor, and both ends of the session connection |
| `sdk/` | `servo-agent-sdk` | Feature-gated wire types, plugin contract, host surface, palette, and `testing` fakes |
| `cli/` | `servo-agent` | The `servo` binary; `tui` and `otlp` are default-on features |
| `plugins/<name>/` | `servo-agent-plugin-<name>` | One built-in plugin each; `plugins/tui/` is `servo-agent-tui` |
| `testing/testkit/` | `servo-agent-testkit` | In-process fakes for deterministic-provider tests |
| `testing/e2e/` | `servo-agent-e2e` | Real-binary tests, their drivers (`src/common/`), and the `servo-fixture` binary; only for process behavior |
| `testing/fixture-plugin/` | `servo-agent-fixture-plugin` | Test-only plugin that `servo-fixture` installs |
| `testing/project-walk/` | (included file) | Cases that hold core's project walk and the sandbox plugin's copy to each other |
| `fuzz/` | (own workspace) | Fuzz targets, run nightly |
| `evals/benchmark/` | `servo-bench` (Python) | Harbor benchmark adapter |
| `docs/` | `servo-docs` (Astro) | Public docs site, versioned archives, and changelog |
