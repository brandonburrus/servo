# servo specs

servo is a personal AI coding agent harness written in Rust. The model gets a minimal surface: one bash tool, a short prompt, and on-demand command discovery. Every other feature, the terminal UI included, is a plugin. It is inspired by [microsoft/FreeHand](https://github.com/microsoft/FreeHand).

## Reading order

1. [product-spec.md](product-spec.md): what and why. Vision, success metrics, M0 features F1–F7, the milestone roadmap (M0–M3), and what is out of scope.
2. [tech-spec.md](tech-spec.md): how. Crates, the agent loop, the bash tool, commands and progressive disclosure, storage, CLI, performance targets, failure modes, testing. **Start with its "Assumptions made in autopilot" table**; those choices need review.
3. [tech/plugin-system.md](tech/plugin-system.md): plugin traits, hooks, the session API, built-in plugins.
4. [tech/protocols.md](tech/protocols.md): the dispatcher socket protocol, the event schema, `serve` (M2), external plugins (M1).
5. [adr/](adr/README.md): the seven foundational decisions, with alternatives and revisit triggers.

## Milestones at a glance

| Milestone | Theme | Headline |
|---|---|---|
| M0 | MVP | Loop + bash, compile-time plugins, TUI, headless `servo run`, resume, inspectability, jobs, evals |
| M1 | Daily driver | macOS sandbox, AGENTS.md, skills, MCP, context management, hooks, undo, more providers, external plugins, subagents, `/btw`, caps, cost |
| M2 | Desktop | Tauri app over `servo serve --stdio`, canvases and extensions, inspector, optional auto-compaction |
| M3 | Expansion | Linux sandbox, Docker executor, workflows, PR agent-merge, voice, ACP, web UI, Windows |

## Build order

The remaining M0 features are written down F1–F7 in reading order, but they land
in dependency order. Each step is one deliverable, and a feature is only built
once everything it cannot be tested without exists.

| # | Deliverable | Needs | Why here |
|---|---|---|---|
| 1 | F1 loop + bash | — | done: the skeleton every later step drives |
| 2 | F4 sessions | F1 | done: the store, `session ls`, `run --resume`, crash recovery; no UI needed |
| 3 | F2 plugin registry | F1 | done: commands and the index, the dispatcher socket and shims, hooks, and child sessions; its independent test is headless, so it needed no UI |
| 4 | F3 terminal UI | F1, F2, F4 | bare `servo`, streaming, command blocks, `/resume`, plugin slash commands, and the UI toggle; it registers as a frontend plugin, so it needs the registry, and it adds the frontend and slash-command contributions F2 did not ship |
| 5 | F6 jobs | F1, F2 | a command plugin, so it needs the registry |
| 6 | F5 inspectability | F1, F3, F4 | request recipes live in the stored log |
| 7 | F7 evals | F1–F6 | it covers every other feature's criteria, so it is last |

F4 comes first because the store needs nothing from anything else and both the
TUI and F5 read it. The registry comes before the TUI because the TUI is a
plugin: it registers a frontend and its slash commands through contracts F3 adds
on top of F2's registry, so building it first would mean refitting it once they
land. F2 does not need the TUI in return, because its commands are exercised
headlessly and through `servo session inspect --system-prompt`.
Hooks are part of F2, because the hook chain is a registry contribution, not a
feature of its own. F6 follows F2 because jobs is a command plugin.

## M0 done when

- A real multi-file change to this repository is completed inside servo's TUI.
- A new command is added through a plugin with zero core edits.
- The TUI plugin can be disabled and `servo run` still works.
- Kill-and-resume preserves full history.
- The offline suite passes against the mock model server, and the 10-task eval baseline is recorded.

## Where the implementation is

Every M0 *contract* below is decided. The walking skeleton along F1 and the F4
store are built and pass `task verify` (the same gate CI runs) and
`task test:e2e`; the rest of M0 is specified but not written. What exists today:

- `servo run "task"` against any OpenAI-compatible Chat Completions endpoint, with retry on transient failures, `--events jsonl`, and exit codes 0/1/2/3. The request always asks for the whole reply: `--no-stream` is the only mode until SSE lands.
- The single `bash` tool: a fresh process per call, a header line with the exit code and duration, a clamped timeout killed by process group, output truncated to a head and tail with the dropped counts and the full output saved under `<session>/outputs/`, an optional `dir`, and a required `description`.
- Every session on disk under `~/.servo/sessions/<ulid>/`: `events.jsonl` appended and fsynced as it happens, `meta.json`, the system prompt as a content-addressed blob, and the lock that stops a second process writing the same session.
- `servo run --resume[=ID]`, which takes the lock, truncates a torn tail and says how much it dropped, closes the turn the process died in with synthetic interrupted results, and appends `session.resumed` — keeping the stored model unless `-m` moves it.
- `servo session ls [--all] [--json]`, newest first: id, last activity, status, title, and the directory under `--all`; NDJSON under `--json`.
- Layered configuration (user file, project file, environment, flags) with the error messages the spec asks for.
- `servo session inspect --system-prompt [--json]`, which renders the prompt without a model, with the tool schema, per-contribution sizes, and the token budget.
- Ctrl-C cancels the turn, kills the running command, and exits 3.
- An offline suite: an axum mock endpoint plus YAML scenarios driven against the real binary in `servo-e2e` (`task test:e2e`).
- The plugin registry (F2): built-in plugins in a static list, commands the model runs through bash as one prompt index line each, hooks at every point of the loop, and child sessions a plugin can start and drive. `servo plugin ls [--json]` shows what this build installs and what each plugin contributes, `servo run --cmd <name>` runs one plugin command with no model in the loop, and `--features fixtures` installs the test-only plugin whose `hello` and `delegate` commands are the regression test.

Not built yet, in [build order](#build-order): the terminal UI and the
frontend and slash-command contributions it registers through (F3); jobs (F6);
evals (F7); any sandbox other than `none`; and persistent shells. The CLI
surfaces those need — `session resume`, `session inspect request`, and bare
`servo` — parse and then exit 2 naming the surface they are waiting on.
