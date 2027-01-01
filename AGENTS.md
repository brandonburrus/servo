# AGENTS.md

Servo is a personal AI coding agent harness: a minimal model-facing core (one
`bash` tool, progressive command disclosure, model-managed context) with Claude
Code-level features shipped as removable plugins.

**Two kinds of plugin.** *Harness plugins* extend Servo itself: the built-in crates in
`plugins/`, and later external ones. *Agent Plugins* are folders of skills, commands,
agents, MCP servers, and hooks in the plugin format of Claude Code or GitHub Copilot, or the
[Agent Plugins specification](https://github.com/agentplugins/agent-plugins-spec)
([spec](spec/tech/agent-plugins.md), `core/src/packages`, "package" in code). "Plugin" alone means a harness plugin
here; write "Agent Plugin" in full.

Read `spec/index.md` first: it maps the PRD, architecture, roadmap, topic specs,
and decision records. The look of the terminal surfaces is `spec/DESIGN.md`. A
directory with its own `AGENTS.md` keeps its rules there; read it before working
in it.

## Invariants

Breaking one of these is a design change, not a refactor, and needs an ADR in
`spec/adr/`.

- **One model-facing tool.** `bash`. Anything new the model can do is a *command*
  reachable through it, never a second tool definition.
- **The loop is fixed.** Plugins contribute commands, hooks, providers, executors,
  and frontends. They do not run their own loop or mutate conversation directly.
- **The model or the user acts.** Servo carries out what one of them started and tells
  the model what it needs to know. By itself it only guards (sandbox, permissions,
  secrets) and keeps books nobody has to think about (the snapshots behind `/undo`).
- **Providers are thin encoders.** The canonical transcript is Servo's own; a
  provider only encodes it for the wire (`encode` must be deterministic).
- **Frontends are plugins.** `servo-agent-core` must compile and pass its tests
  with no frontend linked, and so must the CLI
  (`cargo check -p servo-agent --no-default-features`).
- **Sandboxing is the executor's job**, not the tool's. A different sandbox is a
  different `Executor`.
- **Plugins depend only on the plugin SDK** (`task deps:rule`), which is MIT. Everything
  else is FSL-1.1-MIT, except the vendored `scripts/okf/` (Apache-2.0) and the
  dictionary in `plugins/tui/src/proof/` (`en_US.LICENSE`), which stay unmodified.
- **Names are prefixed `servo-agent`**, because `servo` is Mozilla's on crates.io.
  The CLI crate is `servo-agent` and its `[[bin]]` is still `servo`.
- **Releases go through `/release`**, never by hand: no `cargo publish`, release
  tag, or GitHub Release outside it. crates.io versions are immutable. Merging the
  release pull request starts the release, and the owner approves the publish. crates.io
  and PyPI trust `release.yml` and the environment `release` by name, so rename neither.
- **Manifests define the published set** (`publish = []` opts out). Never hardcode a
  crate list or count
  ([ADR-0042](spec/adr/0042-published-set-from-manifests.md)).
- `unsafe_code` is forbidden workspace-wide. The one exception is `app/shell/object`, which is never published.
  Ask the owner before you add any `unsafe` code, there too
  ([ADR-0157](spec/adr/0157-the-mac-app-has-one-crate-with-unsafe-code.md), [ADR-0178](spec/adr/0178-two-more-classes-in-the-crate-with-unsafe-code.md)).

## Skills

Load the skill before the work, not after it goes wrong.

| Before you | Load |
|---|---|
| Open a pull request with code in it, or call a change ready | `review-change` |
| Run checks, push, or debug a failing or flaky check | `verify-change` |
| Merge `main` into a branch, or open a PR | `sync-main` |
| Edit `spec/`, the roadmap, or an ADR | `edit-spec` |
| Add, move, rename, or remove a plugin | `add-plugin` |
| Write or edit `docs/content/latest/` | `docs-prose` |

## Working rules

- **Ask the owner first about interface changes** to the TUI, the Mac app, or the web
  app: what a person sees and how they use it. A large one needs a mock that they
  approved before you build it. Contracts (commands, flags, config keys, wire types,
  events, trait signatures) need no review.
- **Ask the owner before you add a crate.** Each one needs their explicit approval,
  a placeholder included. The owner also has to publish its first version by hand and
  set up trusted publishing for it.
- **Breaking changes are fine until 1.0**, to anything. Mark them (`!`,
  `BREAKING CHANGE:`) and add no compatibility code only to avoid one. From 1.0, follow
  semver, avoid breaking changes, and stay backward compatible where possible.
- **A new setting is experimental until its feature is released.** Add its key to
  `UNRELEASED` in `core/src/config/experimental.rs`, and it works only under
  `experimental` in the user config, where builds that do not know it ignore it. Take
  it out of the list in the change that releases the feature
  ([ADR-0117](spec/adr/0117-experimental-mirrors-the-config.md)).
- **The spec is the source of truth, not a history.** Update it in the same change
  that makes it false, and fix a stale line where you find it, whoever caused it.
  Say what changed in a new file under `spec/log/`, never in `spec/log.md`.
  If the right resolution of a drift is unclear, stop and ask the owner.
  Feature work has a deliverable ID in `spec/roadmap/` before it reaches `main`.
- **Every branch edits its own files where it can.** A list that each change adds a line
  to makes every open pull request conflict. Give each entry a file, and print the list
  with a task, as `task spec:log`, `spec:adrs`, and `spec:roadmap` do.
- **Feedback describes only what ships.** Errors, warnings, hints, help, and
  other harness output never cite spec artifacts (roadmap IDs, ADRs, the spec) or
  mention planned work.
- **Docs describe only what ships.** `docs/content/latest/` never mentions
  planned or unimplemented behavior. Editions under `docs/content/versions/` are
  frozen.
- **Ask the owner before you change a docs video**, even its title card. They review every
  video before it goes on a page. `docs/videos/` has a note for each one that says what it
  shows: search it when a command, key, setting, or screen changes, and name the videos
  that are now wrong.
- **Agent access rule.** A command that would trouble the agent (an interactive
  surface) or expose sensitive information is hidden from agent help and refused
  for agent bash calls (`SERVO_BASH`). Sensitive output is redacted before the
  model sees it. `SERVO_BASH` is a guardrail, not the security boundary.
- **Checks:** run `task verify:changed` for Rust, `task spec:check` for `spec/`,
  and `task docs:check-current` for `docs/`. The full `task verify` runs in CI, not here.
- New code arrives with the tests that keep its crate above its coverage floor:
  95% for `servo-agent-core`, 85% for the rest.
- **Plugin session state** lives under `SessionCtx::plugin_dir()` or
  `SessionHandle::plugin_dir(id)`, which the model's commands cannot write, never at
  the session directory's top level
  ([ADR-0034](spec/adr/0034-checkpoints-plugin.md)).
- `todo!()` and `unimplemented!()` are denied by clippy. Land a compiling stub or
  nothing.
- Never open a GitHub issue unless the owner asked. A review comment is fixed on
  the pull request it was raised on, even when it looks out of scope; if the right
  fix is unclear, the owner decides.
- Commits and PR titles follow [Conventional Commits](https://www.conventionalcommits.org):
  `type(scope)!: summary`, imperative, lower case, no trailing period. Scopes:
  `core`, `cli`, `tui`, `protocol`, `plugin`, `jobs`, `benchmark`, `evals`, `spec`,
  `sandbox`, `deps`. One logical change per commit, the why in the body, `Refs: ADR-0004`
  when it implements a decision, and a `BREAKING CHANGE:` footer with `!`.

## Layout

`protocol/`, `plugin-sdk/`, `sdk/`, `core/`, `cli/`, and `plugins/<name>/` are the shipped crates;
[Architecture](spec/ARCHITECTURE.md) says what each does. The rest:

- `app/`: the Mac app, a Tauri shell around a page. `task mac:test` checks it, and `task mac:build` builds it.
  After a wire type changes, run `task app:types`, which writes the TypeScript types of
  `servo rpc` into it from the schema snapshots. `task app:test` tries them.
- `testing/testkit/`: in-process fakes. `testing/e2e/`: real-binary tests, only for
  process behavior.
- `testing/project-walk/`: cases that hold core's project walk and the sandbox
  plugin's copy to each other.
- `testing/jsonc/`: cases that hold the dialects of the config files and of the
  terminal's `keybinds.json` to each other.
- `testing/docs-markdown/`: cases that hold the Markdown of `servo docs` to the docs
  site's.
- `fuzz/`: its own workspace, run nightly. `quality/`: the benchmark against other agents
  and the evals of Servo's own features, in Python (Harbor).
- `docs/`: the public docs site (Astro), versioned archives, and changelog.
