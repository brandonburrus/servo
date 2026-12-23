# AGENTS.md

Servo is a personal AI coding agent harness: a minimal model-facing core (one
`bash` tool, progressive command disclosure, model-managed context) with Claude
Code-level features shipped as removable plugins.

Read `spec/index.md` first. It is the map: PRD, architecture, roadmap, topic
specs, and decision records. Product truth is `spec/PRD.md`; the visual system
of the terminal surfaces is `spec/DESIGN.md`.

Both records sit in the bundle rather than at the root, which the Impeccable
skill does not search: its `context.mjs` reads `DESIGN.md` from the project or
repository root only (`context.mjs:43`). Run `/impeccable` with
`IMPECCABLE_CONTEXT_DIR=spec` and it resolves `spec/DESIGN.md`. Its
`productPath` stays null by design — this project substitutes `spec/PRD.md` for
`PRODUCT.md`, and the script looks only for `PRODUCT.md` — so `NO_PRODUCT_MD`
is the expected answer here, not a gap to fill with a second file.

## Invariants

These are the load-bearing constraints. Breaking one is a design change, not a
refactor, and needs an ADR in `spec/adr/`.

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
  except the vendored OKF scripts under `scripts/okf/` (Apache-2.0,
  `scripts/okf/LICENSE`), which stay unmodified. Plugins may depend only on the
  SDK (`task deps:rule` enforces this).
- **Names are prefixed `servo-agent`.** `servo` is Mozilla's on crates.io, so the
  CLI crate is `servo-agent` and its `[[bin]]` is still `servo`. The workspace
  manifests define the published set: a crate with `publish = []` is
  unpublished, and one that leaves `publish` unset or names crates.io is
  published. `scripts/publish-plan.py` derives the deterministic dependency
  order from `cargo metadata`; test-only crates stay `publish = []`. See
  `spec/adr/0042-published-set-from-manifests.md`.
- **Releases use the `release` skill.** Cut every release with `/release`
  (`.claude/skills/release/SKILL.md`); never publish crates, push a release tag,
  or create a release GitHub Release by hand. The skill requires a clean
  checkout synced from `main`, writes the changelog and docs archive, runs
  `scripts/set-release-version.py`, and opens one `chore: release v<version>`
  PR. Only after that PR merges does it publish with local cargo credentials
  through `scripts/publish-crates.sh`, push the tag, and create the GitHub
  Release that deploys the docs. crates.io versions are immutable, and
  `cargo publish` verifies packaged dependencies against the registry version,
  not workspace paths; never reuse a published version for changed crates or
  APIs. The manifests are the sole source of the published set and order; do
  not hardcode a crate list or count in scripts, docs, or release tooling. A
  new publishable crate sets its manifest `publish` flag and enters the release
  automatically; changing the published-set policy needs a new ADR. The release
  script verifies `cargo package --workspace --locked` for every published
  crate before the first upload. Never bootstrap a first version by hand outside
  the skill. See
  `spec/adr/0014-local-releases-with-the-release-skill.md` and
  `spec/adr/0042-published-set-from-manifests.md`.

## Layout

| Path | Crate | Role |
|---|---|---|
| `core/` | `servo-agent-core` | Loop, sessions, command runtime, prompt, built-in provider and executor, and both ends of the session connection (`core/src/connection/AGENTS.md`) |
| `sdk/` | `servo-agent-sdk` | Feature-gated wire types (`servo_agent_sdk::protocol`), plugin contract, host surface, palette, and `testing` fakes (MIT) |
| `cli/` | `servo-agent` | The `servo` binary; `tui` and `otlp` are default-on features |
| `plugins/tui/` | `servo-agent-tui` | Terminal frontend |
| `plugins/compaction/` | `servo-agent-plugin-compaction` | `/compact`, the `compaction` policy, optional automatic compaction |
| `plugins/context/` | `servo-agent-plugin-context` | `context` command, `core.edits` policy registration, usage and meter hooks |
| `plugins/worktree/` | `servo-agent-plugin-worktree` | Git checkout detection, worktree creation and removal, `/worktree`, `/branch` |
| `plugins/checkpoints/` | `servo-agent-plugin-checkpoints` | Snapshots the session's checkout into a session-owned shadow repository after each tool call; `/undo` |
| `plugins/jobs/` | `servo-agent-plugin-jobs` | Background jobs: the `job` command, `/jobs`, and job lifecycle bookkeeping |
| `plugins/hooks/` | `servo-agent-plugin-hooks` | User-configured command and HTTP hooks at lifecycle points |
| `plugins/mcp/` | `servo-agent-plugin-mcp` | MCP client: `mcp-<server>` commands and the `/mcp` slash command |
| `plugins/sandbox/` | `servo-agent-plugin-sandbox` | Host-process sandbox executors (macOS containment) |
| `plugins/secrets/` | `servo-agent-plugin-secrets` | Keychain secret store and secret-redaction hooks |
| `plugins/context-files/` | `servo-agent-plugin-context-files` | Repository context files and rule files |
| `plugins/skills/` | `servo-agent-plugin-skills` | Agent skills: the `skill` command, per-skill slash commands, the prompt index |
| `plugins/budgeting/` | `servo-agent-plugin-budgeting` | Session budgets: turns, requests, tokens, and cost limits that stop a session |
| `plugins/btw/` | `servo-agent-plugin-btw` | `/btw`: a question asked of an ephemeral fork and shown in an aside |
| `testing/fixture-plugin/` | `servo-agent-fixture-plugin` | Test-only plugin installed only by the E2E fixture binary |
| `testing/testkit/` | `servo-agent-testkit` | In-process fakes |
| `testing/e2e/` | `servo-agent-e2e` | Real-binary end-to-end tests and the `servo-fixture` test binary |
| `evals/benchmark/` | `servo-bench` (Python) | Harbor benchmark adapter |
| `docs/` | `servo-docs` (Astro) | Public docs site: `content/latest`, versioned archives, changelog, release tooling |

## Commands

`task --list` is authoritative. The ones used constantly:

```sh
task setup            # toolchain, cargo tools, uv sync
task check            # fast type-check
task verify:changed   # fmt + clippy + nextest for the crates the diff touches
task verify           # local gate: fmt, audits, invariants, spec, lint, tests (CI also runs coverage floors, macOS, docs)
task run -- ...       # run the binary
task clean:stale      # delete idle worktrees' target/ (-- --dry-run to list them)
task test:e2e         # end-to-end only
task coverage         # line coverage + the per-crate floors
task spec:check       # every spec check, as the Spec CI job runs them (needs uv)
task spec:validate    # OKF conformance and roadmap checks (needs PyYAML)
task spec:roadmap     # rewrite the tables in spec/ROADMAP.md, print the next free IDs
task spec:lint        # roadmap IDs, checkboxes, relative links, and line length
task docs:check       # Astro types, docs tooling tests, build, and link check
task docs:config      # rewrite the config reference tables from core/src/config/schema.rs
task docs:dev         # docs site dev server
task docs:archive -- <version>   # freeze the tagged docs as /v/<version>/
task docs:release -- <version>   # advance the current docs version
```

Run the minimum the change needs locally; CI runs the whole gate. `task
verify:changed` takes the crates the working tree touches plus their dependents,
and runs the end-to-end suite only when `testing/e2e` itself changed; add `task
test:e2e` when process behavior is the thing under test. During an uncommitted
merge it diffs from the side being merged in, so what `main` brought does not
count as changed. Reach for the
full `task verify` when a build or gate input moves (any workspace manifest or
the lockfile, `rust-toolchain.toml`, `Taskfile.yml`, `scripts/`, `.github/`) or
when reproducing a CI failure, and before a commit whose code you did not
otherwise run. CI (`.github/workflows/ci.yml`) fans the gate out into parallel
jobs (`Format`, `Lint`, `Spec`, `Dependency audit`, `Test`, `End-to-end`, `macOS`,
and `Docs`); a newer push cancels only a pull request's earlier run, so every commit
on `main` is tested. `Lint` runs `task invariants`, so the
no-default-features check, script tests/lint, and eval tests/lint gate every PR.
`Spec` runs `task spec:check`, which `task verify` also runs. Actions are
SHA-pinned, checkouts keep no credentials, cargo commands use `--locked`, and a
weekly advisories workflow runs `cargo deny check advisories` (`dependabot.yml`
updates dependencies weekly).
The ruleset on `main` requires `Format`, `Lint`, `Spec`,
`Test`, `End-to-end`, `macOS`, and `Docs`; `Dependency audit` runs but does not
block a merge. The coverage job is the test job: the suite runs once, under
instrumentation, and the floors are enforced from that one run.
Coverage is a floor per crate rather than a workspace total (95% for
`servo-agent-core`, 85% for the rest); `task coverage`
reproduces it, and new code is expected to arrive with the tests that keep its
crate above its floor. `servo-agent-fixture-plugin` is the one crate reported without
a floor: it is installed only by tests. A change that touches only `spec/` runs
`task spec:check` and no Rust gate. A change that touches only `docs/` runs
`task docs:check` and no Rust gate; if it also moves the spec, run
`task spec:check` too. Frozen editions under `docs/content/versions/` are
never edited after archiving.

Cargo never collects `target/`, and every worktree builds its own, tens of
gigabytes each. A `SessionStart` hook (`.claude/settings.json`) runs
`scripts/prune-targets.py`, which deletes `target/` from any linked worktree not
built in for 24 hours. It spares the main checkout, the session's own worktree,
and a build holding Cargo's lock; a resumed worktree rebuilds from nothing. The
hook runs the main checkout's copy of the script. The same settings file sets
`CARGO_INCREMENTAL=0` for Claude sessions: a fresh workspace build drops from 7.5
GB to 3.1 GB, and rebuilding after an SDK edit slows from about 16s to 42s. Your
own shell keeps incremental builds.

`task build:musl` needs `zig` (`brew install zig`) and a rustup-managed
toolchain with the musl targets installed; Homebrew `rust` has no cross-target
std, so a failure here usually means `~/.cargo/bin` is not first on `PATH`; that
shell needs `PATH="$HOME/.cargo/bin:$PATH" task build:musl`. `task coverage` has
the same shadowing problem (it needs rustup's `llvm-tools-preview` and stops at a
precondition otherwise), so run it as `PATH="$HOME/.cargo/bin:$PATH" task coverage`.
`task docs:check` needs `npm ci` in `docs/` once per checkout; `node_modules` is
gitignored.

## Conventions

- **Agent access rule.** Commands that would cause the agent trouble (for
  example, interactive surfaces) or that would expose sensitive information must
  be hidden from agent help and refused for agent bash-tool calls (`SERVO_BASH`).
  Sensitive command output must be redacted before the model sees it.
  `SERVO_BASH` is an implicit guardrail, not the security boundary.
- **Plugin session state.** A plugin keeps per-session files under
  `SessionCtx::plugin_dir()` or `SessionHandle::plugin_dir(id)`
  (`<session>/plugins/<id>/`), never at the session directory's top level. The
  host creates nothing there, a fork does not copy it, and the `macos` executor
  write-denies `plugins/` so a plugin can trust what it finds
  ([ADR-0034](spec/adr/0034-checkpoints-plugin.md)).
- **Command spellings.** A new CLI verb is declared first in `cli/src/verbs.rs`,
  as one `Verb` with every column: name, aliases, page topic and text, parser,
  agent access, needs (trust policy, plugin set, async runtime, writes user
  config), and the plugin it fronts. Parsing, `servo help`, the "the sub-commands
  are" hints, the agent gate, and the `-c` refusal all read that table, so keep no
  second list of verbs. Its parser and page stay in `cli/src/args.rs`.
  A verb that lists carries `ls` and `list`, one that removes a stored item carries
  `rm`, `remove`, and `delete`, and its help row and page name each alias. The
  inventory tests in `cli/src/verbs/tests.rs` fail otherwise, and want a sample
  command line for the new verb. A slash command's sub-verbs are not in the table,
  so add the spellings to its `details()` and its own tests.
- **`-c` is passed, not ambient.** `Sources::from_process()` carries no
  command-line overrides. A new config read takes `Invocation.overrides` and adds
  them with `Sources::with_overrides` (in the CLI, through `app::sources_at`), or
  it silently ignores `-c`. A command reads config and plugins as its verb's
  needs say (`app::sources_for`, `app::load`), and every plugin set is built by
  `plugins::register`, never `PluginSet::load*` directly. `cargo nextest` does not rebuild the `servo` binary
  for `-p servo-agent-e2e` alone, so build it first or use `task test:e2e`.
- Rust 2024 edition, pinned in `rust-toolchain.toml`. `unsafe_code` is forbidden
  workspace-wide; if a crate ever needs it, that is an ADR.
- `todo!()` and `unimplemented!()` are denied by clippy. Land a compiling stub or
  nothing; do not leave a panicking placeholder.
- `spec/ROADMAP.md` is an index with generated tables; the features are in
  `spec/roadmap/open/` and `spec/roadmap/delivered/`, one file per epic. Read the
  index and the one file you need, not the directory. After editing a file there,
  run `task spec:roadmap`; a finished feature's block moves to `delivered/`.
- Feature work has a deliverable ID in `spec/roadmap/` before it reaches
  `main`. If it is outside the Terminal MVP milestone, say so in the PR
  description.
- Update the spec in the same change that makes it false, whether or not the
  behavior moved: a new field, a corrected cause, a changed limit, or an
  implemented slice invalidates lines elsewhere in the bundle too. The spec is
  the source of truth, not a historical record, so a stale line is fixed where it
  is found rather than left for the change that owns it.
- **Docs describe only what ships.** `docs/content/latest/` covers only behavior
  implemented in the current build; never mention planned, future, or
  unimplemented features.
- Resolve spec drift (spec vs code, or spec vs spec) directly and immediately when
  you find it. If the correct resolution is unclear, stop and raise it with the
  owner before continuing.
- During planning, review every CLI command, API integration, and data schema
  contract (flags, config keys, wire types, events, trait signatures) with the
  owner before implementing it.
- Never open a GitHub issue unless the owner asked for one. A review comment is
  fixed on the pull request it was raised on: an out-of-scope-looking finding is
  still fixed there by default, and where the right fix is genuinely unclear the
  owner decides — filing a tracking issue is not a way to close a thread.
- Commits follow [Conventional Commits](https://www.conventionalcommits.org):
  `type(scope)!: summary` in the imperative mood, lower-case summary, no trailing
  period. Types: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `build`,
  `ci`, `chore`, `revert`. Scopes: `core`, `cli`, `tui`, `protocol`, `plugin`,
  `jobs`, `evals`, `spec`, `sandbox`, `deps`. One logical change per commit; put
  the why in the body and reference the ADR (`Refs: ADR-0004`) when a commit
  implements a decision. Breaking changes use `!` and a `BREAKING CHANGE:` footer.
- PR titles follow the same `type(scope)!: summary` form, so the merge commit
  reads like the change it lands.
- Every job that runs as a PR check has a **10 minute hard cap and an 8 minute
  soft cap**. The hard cap is `timeout-minutes: 10` on every job in
  `.github/workflows/ci.yml`, so the runner stops a runaway job. Nothing
  measures the soft cap, so read job durations in the Actions run; crossing the soft cap means the job gets
  optimized, parallelized, or sharded until it fits again — not a longer
  timeout. The cap applies to the check, not the workflow: four 9 minute jobs
  that run in parallel are fine.

## Testing

- Unit tests live next to the code they test.
- Deterministic-provider tests use the in-process fakes in `servo-agent-testkit` (its own test suite). The end-to-end drivers live in `servo-agent-e2e`'s library (`src/common/`), shared by its integration tests.
- `servo-agent-e2e` spawns the real binary; use it only where process behavior (signals,
  resume, sandboxing) is the thing under test.
- `insta` snapshots for the event log and rendered prompts. `task snap` reviews.
