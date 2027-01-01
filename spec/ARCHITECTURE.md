---
type: Architecture Document
title: Servo architecture
description: "How Servo is built: constraints, system context, crate map, plugin summary, and the decision and risk registers."
tags: [spec, architecture]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:26:31Z" }
---

# Servo architecture

**Status**: Draft for review · **Owner**: @brandonburrus
**Delivery**: [Roadmap](ROADMAP.md) · **Decisions**: [adr/](adr/index.md)

Start here. This document orients a reader in the system as a whole; the deep dives under [tech/](tech/index.md) hold the contracts. Every decision below is recorded in an ADR, and the [roadmap](ROADMAP.md) tracks delivery.

## Summary

Servo is a single Rust binary built from a small core and compile-time plugins. The core runs a fixed agent loop. That loop gives the model one `bash` tool, talks to any OpenAI-compatible Chat Completions endpoint, the Anthropic Messages API, the OpenAI Responses API, or one of Google's Interactions and Generate Content APIs, and records every event to an append-only per-session log.

All other capabilities enter through a plugin registry. Model-facing capabilities are **commands**: executables on the bash `PATH`, listed as one line each in the system prompt and documented through `--help`. Human-facing capabilities are hooks, slash commands, and frontends, and the terminal UI is itself a plugin. Plugins can also drive sessions through the same session API the UI uses, which is what lets subagents, `/btw`, and workflows ship as plugins and not as loop features.

The contracts themselves live in the deep dives: [agent loop](tech/agent-loop.md),
[providers](tech/providers.md), [executors](tech/executors.md),
[sessions](tech/sessions.md), [config](tech/config.md), [surfaces](tech/surfaces.md),
[plugins](tech/plugin-system.md), [protocols](tech/protocols.md), and
[quality gates](tech/quality.md).

## Product Context

The design-relevant requirements are:

- **The core stays small and fixed.** After Terminal MVP, extensions do not change the loop. Optional plugins, including the TUI, can be disabled.
- **The model-facing surface stays tiny.** The base prompt is ≤150 tokens and there is exactly one tool.
- **Crash safety.** 100% of sessions killed mid-turn resume with full history.
- **Byte-exact request reproduction.** Full response inspection without logging credentials; see the [open format question](product/open-questions.md).
- **Headless operation.** `servo run` is independent of the TUI and is the entry point for evals inside Linux containers.

## Constraints and Assumptions

### Hard constraints

- Rust, single static binary per platform. macOS first. The benchmark containers use a Linux musl build. Native Windows support is tracked separately.
- Frontier models only. No prompt scaffolding for weaker models.
- The model or the user acts. Servo by itself only guards and keeps books ([ADR-0146](adr/0146-the-model-or-the-user-acts.md)).
- No PTY: commands run with stdin closed and no controlling terminal.
- License split: `servo-agent-protocol`, `servo-agent-plugin-sdk`, and `servo-agent-sdk` are MIT. Everything else is FSL-1.1-MIT ([ADR-0010](adr/0010-publishable-crates.md)).
- Commands run with the user's permissions under the `none` executor; on macOS the `macos` executor (Seatbelt) is the default. Terminal MVP documents the `none` risk here and in the README, not in a dismissible notice.

### Assumptions

These were decided without a question round to finish the initial design. The
revisit conditions distinguish settled contracts from assumptions to test.

| # | Assumption | Why | Reverse if |
|---|---|---|---|
| A1 | Background jobs are a `job` **command** from the jobs plugin (shipped, [ADR-0036](adr/0036-session-owned-background-jobs.md)). They are not a `background` field on the bash tool. | Keeps the tool schema at three fields. Jobs become disableable like every other feature, consistent with "everything is a command". | Evals show models reaching for `nohup … &` despite the index line |
| A2 | Inside a call, stdout and stderr are merged into one stream (`2>&1`) | Matches what a terminal shows. Order is preserved. | A plugin needs separated streams |
| A3 | Replaced on 2026-12-22 by [ADR-0060](adr/0060-named-shells-are-saved-state.md): a named shell is a folder and exported variables that Servo keeps between fresh processes, so a timeout loses only the changes of the command that timed out. | An approved path, the sandbox profile, and a call's token belong to one process | Interactive programs (`F134`) are taken up |
| A4 | Requests are logged as **hash + recipe** (message count and id hash, params, reasoning effort, encoder version, body sha256). Full bodies are not stored. Making that configurable waits for a concrete use case. | Full bodies grow O(n²) with conversation length. The hash still proves byte-exactness. | Re-encoding verification ever fails in practice, or debugging needs raw bodies |
| A5 | The system prompt is built once per session: at start, at resume, and on `/reload`. It is never rebuilt per turn. | Provider prompt caching ([Providers](tech/providers.md#providers)). Behavior stays stable. | A plugin needs per-turn dynamic prompt content. That must go into tool results or user messages instead. |
| A6 | Runtime stack: tokio, reqwest (rustls), serde/serde_json, lexopt, ratatui + crossterm, OpenTelemetry SDK with OTLP export (gRPC via tonic, HTTP via reqwest) behind core's default-on `otlp` feature, sha2, nix (signals, process groups, `flock`), cpal (the microphone, macOS only), tokio-tungstenite (the speech program), axum (test mock server only). Session ids are ULIDs encoded in-tree rather than through a crate. | Mainstream and maintained. Fits a static musl build. | |
| A7 | Decided 2026-12-09; amended 2026-12-17 and 2026-12-18: config is layered JSONC, `~/.servo/config.json` over `~/.agents/servo.json` when present ([ADR-0126](adr/0126-shared-user-config.md)) plus `.servo.json` files up to the git root, then the environment, then per-invocation `-c key=value` overrides ([ADR-0023](adr/0023-config-commands-and-overrides.md)); `servo config` and `/config` write only the user file. Plugins and built-ins are top-level entries; project plugin entries require a user trust grant recorded in `$SERVO_HOME/trust.json` by canonical root and the project's content digest, while security-owned keys (`providers` endpoints/credentials, `telemetry`, `logging`, `experimental`, `trust.*`, host-owned plugin controls) stay user-only even for a trusted project, a project `sandbox` block may only narrow the effective policy, trusted project plugin blocks are narrowed by manifest-declared rules ([ADR-0043](adr/0043-content-bound-trust-and-host-enforced-narrowing.md)), and TUI presentation keys remain project-settable. Keybinds live in a dedicated user file (`~/.servo/keybinds.json`), not config. The user-only `theme` key names one of five built-in themes or a user file in `~/.servo/themes/` that extends one, with `SERVO_THEME` as its environment layer ([ADR-0033](adr/0033-themes.md)). See [configuration](tech/config.md), [ADR-0011](adr/0011-config-shape-and-trust.md), and [ADR-0017](adr/0017-project-trust-store.md). | Project config stays usable headlessly without a trust grant as long as it cannot redirect secrets or telemetry or weaken sandboxing, while the TUI asks once on startup before loading any untrusted project config; trusting a project allows its plugin settings without relaxing security-owned keys | Letting project config register external code needs a user trust decision |
| A8 | Session storage is plain files: no SQLite, no index file | Listing ≤1k sessions by reading `meta.json` files is fast enough. Recovery stays trivial. | `servo session ls` p95 exceeds 200ms |
| A9 | The token count for the prompt budget is estimated as `bytes / 4`. It is recalibrated per provider from the `usage.prompt_tokens` of the first request. | Avoids bundling tokenizers. The budget is soft anyway. | Estimates are off by more than 20% after calibration |

## System Context

```mermaid
flowchart LR
  U[Owner] -->|keys| TUI[servo TUI<br/>plugin]
  U -->|servo run| RUN[headless runner]
  H[Harbor / scripts] -->|servo run --json| RUN
  DESK[Mac app, later web and Linux, planned] -->|stdin and stdout| RPC[servo rpc]
  ED[Editors] -->|Agent Client Protocol| ACP[servo acp]
  ACP -->|messages of servo rpc| RPC
  RPC -->|session connection| SERVE[session host]
  TUI -->|session connection| SERVE
  RUN --> CORE
  SERVE --> CORE
  subgraph proc[one servo process per session]
    CORE[servo-agent-core<br/>loop + session + registry]
  end
  CORE -->|HTTPS SSE| LLM[(Chat Completions,<br/>Anthropic Messages,<br/>OpenAI Responses, or Google<br/>Interactions or Generate Content)]
  CORE -->|spawn via executor| BASH[bash processes]
  BASH -->|hosted commands<br/>Unix socket| CORE
  CORE -->|OTLP/gRPC or HTTP, opt-in| OTEL[(trace backend)]
  CORE --> FS[(~/.servo/sessions)]
```

- **Upstream:** the owner through a frontend; scripts and Harbor through `servo run`; the planned [Mac app](tech/mac-app.md) and [web interface](tech/web.md) through [`servo rpc`](tech/rpc.md); [editors](tech/editors.md) through `servo acp`.
- **Downstream:** the model endpoint, the local shell, the filesystem, and an optional OTLP collector.
- **Trust boundaries:**
  - Model output is untrusted and executes as bash. The `none` executor does not sandbox it; the `macos` executor confines file writes, protects credential paths, and limits network by projects policy. A refused command can run once more, with more access or unsandboxed, only on an approval ([executors](tech/executors.md#escalation-on-denial)). Commands hosted in the session process run outside the executor's containment, and status surfaces state that boundary.
  - Commands that bash runs can call back into the session over the dispatcher socket, authenticated by a token for each call, job, and command a person typed.
  - Compiled-in plugins are fully trusted.
  - MCP servers the `mcp` plugin starts run on the host, outside the executor and its sandbox. User config is the user's own; a project's server, whether from a `.servo.json` or the project root's `.mcp.json` ([ADR-0127](adr/0127-project-mcp-json-interoperability.md)), runs only when the project is trusted for its current content, which `.mcp.json` is not part of, and that server's exact effective definition is approved in the trust store; Servo config overrides `.mcp.json`. Secret references starting `mcp/` are reserved for logins, and `SERVO_BASH` refuses `servo mcp add|rm|login|approve` ([ADR-0025](adr/0025-mcp-client.md), [MCP client](tech/mcp.md#containment)).
  - The `github` plugin runs `gh` on the host, with the owner's own login, to read an issue or PR that a typed `#<number>` names. That login is not readable by sandboxed commands, so this is a deliberate host-side use of it, only in a trusted project; the plugin reads only, and the text reaches the model as untrusted data ([GitHub references](tech/github.md)).
  - The `auto_merge` plugin writes to GitHub from the host, with the owner's `gh` and Git logins, only for a pull request that the owner turned it on for. The model has it push, answer, and resolve there, and can neither merge nor turn it on ([auto-merge](tech/auto-merge.md)).

### Workspace and crates

| Path | Crate | License | Ships | Role | Depends on |
|---|---|---|---|---|---|
| `protocol` | `servo-agent-protocol` | MIT | yes | Serializable types: events, messages, content parts, JSON-RPC envelopes, dispatcher methods, the session connection's calls, and the data that Servo's processes give each other. No I/O beyond reading and writing a line ([ADR-0179](adr/0179-three-crates-where-the-sdk-was-one.md)) | serde |
| `sdk` | `servo-agent-sdk` | MIT | yes | The types for [agents built in code](tech/agent-sdk.md), which start `servo` and speak `servo rpc` to it. Nothing in Servo depends on it | protocol |
| `plugin-sdk` | `servo-agent-plugin-sdk` | MIT | yes | Everything a harness plugin is written against, with the protocol re-exported. The `Plugin` trait, `Registry`, the `Command`/`Hook`/`Provider`/`Executor`/`ContextPolicy`/`Frontend`/`SlashCommand` traits, the sandbox policy/posture and process contracts (`Executor`, `ExecChild`, `ExecutorInfo`, `ProcessSignal`, `Reaped`, `Signal`, `SpawnSpec`, `Stdin`, `ExitStatus`), the background process contract (`BackgroundProcesses`, `BackgroundState`, `BackgroundStatus`, `BackgroundUnverified`, `BackgroundWake`, `BackgroundWakeEvent`, `BackgroundWakeListener`, `DEFAULT_BACKGROUND_LOG_CAP`), `ProcessExecutor`, the `SessionHandle`, `Sessions`, `SessionControl`, and `SessionSurfaces` traits with the admin traits and `EventSink`, and the ratatui-free palette with its five built-in themes. | protocol |
| `core` | `servo-agent-core` | FSL | yes | Agent loop, session manager, event store, prompt builder, command registry + dispatcher server, both ends of the session connection, shell manager, built-in `chat_completions`, `messages`, `responses`, `generate_content`, and `interactions` providers, `LocalExecutorFactory` (`none` executor), executor registry, retry, tracing (OTLP exporter behind the default-on `otlp` feature) | plugin-sdk |
| `plugins/tui` | `servo-agent-tui` | FSL | yes | `tui` frontend plugin (ratatui) | plugin-sdk |
| `plugins/commands` | `servo-agent-plugin-commands` | FSL | yes | The slash commands that act on a session, such as `/model`, `/config`, and `/reload`, linked with or without the terminal ([ADR-0062](adr/0062-a-session-has-its-own-host.md)) | plugin-sdk |
| `plugins/secrets` | `servo-agent-plugin-secrets` | FSL | yes | Keychain-backed secret store, redactor, and redaction hooks; the `fixtures` feature adds test-only file and in-memory backends | plugin-sdk |
| `plugins/jobs` | `servo-agent-plugin-jobs` | FSL | yes | Background jobs: the `job` command, `/jobs`, `SessionStart`/`SessionEnd` bookkeeping, and per-job metadata under `plugins/jobs/`; core owns the supervised process, guard, and log ([F33](ROADMAP.md), [ADR-0036](adr/0036-session-owned-background-jobs.md)) | plugin-sdk |
| `plugins/agents` | `servo-agent-plugin-agents` | FSL | yes | Subagents: the `agent` command, `/agents` as text, agent definition files, and their prompt block; core runs, queues, and records the agents ([F54](ROADMAP.md), [subagents](tech/subagents.md), [ADR-0056](adr/0056-subagents-are-background-jobs.md)) | plugin-sdk |
| `plugins/sandbox` | `servo-agent-plugin-sandbox` | FSL | yes | Base sandbox plugin; `macos` executor (`sandbox-exec` profile, loopback egress broker, denial audit, denial detection, grants) | plugin-sdk |
| `plugins/context` | `servo-agent-plugin-context` | FSL | yes | `context` command, the `core.edits` policy registration, and the meter hooks ([ADR-0019](adr/0019-model-managed-context-by-edits-and-priority-selection.md)) | plugin-sdk |
| `plugins/compaction` | `servo-agent-plugin-compaction` | FSL | yes | `/compact`, the `compaction` policy that wraps `core.edits`, and optional automatic compaction ([F11, F140](ROADMAP.md)) | plugin-sdk |
| `plugins/context-files` | `servo-agent-plugin-context-files` | FSL | yes | Repository context files (`AGENTS.md` and friends), user-level files in the Servo home, nested-file attachment, and Cursor and Copilot rule files | plugin-sdk |
| `plugins/skills` | `servo-agent-plugin-skills` | FSL | yes | Agent skills: finds `SKILL.md` directories per the Agent Skills specification, lists them in the prompt, and adds the `skill` command and one slash command per skill | plugin-sdk |
| `plugins/mcp` | `servo-agent-plugin-mcp` | FSL | yes | MCP client: one `mcp-<server>` command per configured server over stdio, Streamable HTTP, and legacy SSE, OAuth for remote servers, and the `/mcp` slash command ([MCP client](tech/mcp.md)) | plugin-sdk |
| `plugins/budgeting` | `servo-agent-plugin-budgeting` | FSL | yes | Session budgets: turns, requests, tokens, and cost limits that stop a session, cost priced from config or the cached models.dev catalog with cache rates, totals for the session and everything below it rebuilt from their logs ([ADR-0029](adr/0029-publish-the-budgeting-plugin.md)) | plugin-sdk |
| `plugins/reviewer` | `servo-agent-plugin-reviewer` | FSL | yes | The questions a model answers about a command in the permission mode `auto`, and what the answers come to ([F124](ROADMAP.md), [ADR-0064](adr/0064-auto-refuses-first.md)) | plugin-sdk |
| `plugins/copilot` | `servo-agent-plugin-copilot` | FSL | yes | GitHub Copilot as a provider, Copilot Fusion included: runs the installed `copilot` program and speaks to it with GitHub's Rust SDK ([F185](ROADMAP.md), [GitHub Copilot](tech/copilot.md), [ADR-0106](adr/0106-github-copilot-through-its-own-runtime.md)) | plugin-sdk |
| `plugins/btw` | `servo-agent-plugin-btw` | FSL | yes | `/btw`: a question asked of an ephemeral in-memory fork of the session and shown in a sidebar that leaves no trace ([F55](ROADMAP.md), [ADR-0032](adr/0032-btw-plugin-and-ephemeral-forks.md), [ADR-0100](adr/0100-a-side-question-outlives-its-sidebar.md)) | plugin-sdk |
| `plugins/voice` | `servo-agent-plugin-voice` | FSL | yes | Voice input: `/voice`, the source of spoken text for the prompt field, the download of the model and NVIDIA's program, and the helper process that records and recognizes ([F128](ROADMAP.md), [voice input](tech/voice.md), [ADR-0055](adr/0055-local-voice-input.md)) | plugin-sdk |
| `plugins/checkpoints` | `servo-agent-plugin-checkpoints` | FSL | yes | Restore points for the session's git checkout: a shadow repository in the session's plugin state directory written by `ToolBefore`/`ToolAfter` hooks, and `/undo`, with the `checkpoints.max_history` setting ([F52](ROADMAP.md), [ADR-0034](adr/0034-checkpoints-plugin.md)) | plugin-sdk |
| `plugins/worktree` | `servo-agent-plugin-worktree` | FSL | yes | `/worktree` and `/branch`, and the library the CLI calls to create a session's worktree and read branches ([F101](ROADMAP.md), [ADR-0028](adr/0028-worktree-plugin.md)) | plugin-sdk |
| `plugins/hooks` | `servo-agent-plugin-hooks` | FSL | yes | User-configured command and HTTP handlers across 18 lifecycle events with block vetoes, permission decisions, and MCP elicitation ([F51](ROADMAP.md), [ADR-0040](adr/0040-user-hooks-and-mcp-elicitation.md)) | plugin-sdk |
| `plugins/acp` | `servo-agent-plugin-acp` | FSL | yes | `servo acp`: turns the Agent Client Protocol of an editor into the messages of `servo rpc`, and holds no session ([F73](ROADMAP.md), [editors](tech/editors.md), [ADR-0132](adr/0132-editors-reach-servo-through-a-translator.md)) | plugin-sdk |
| `plugins/auto-merge` | `servo-agent-plugin-auto-merge` | FSL | yes | Takes a pull request of the session to a merge: wakes the model for what is new, pushes and answers for it from outside the sandbox, and merges as the owner chose ([auto-merge](tech/auto-merge.md), [ADR-0147](adr/0147-the-model-looks-after-its-pull-request.md)) | plugin-sdk |
| `plugins/automations` | `servo-agent-plugin-automations` | FSL | yes | Tasks that start at set times or by a check: the file of each and the page that turns it on, the limits, the log, the loop of the service, `automation`, and `/automation`. It asks the CLI for sessions through `RunHost` ([automations](tech/automations.md), [F100](ROADMAP.md), [ADR-0083](adr/0083-automations-run-from-a-small-service.md)) | plugin-sdk |
| `plugins/canvas` | `servo-agent-plugin-canvas` | FSL | yes | Empty placeholder that holds the name for the planned [canvas](tech/canvases.md) plugin ([F68, F165](ROADMAP.md)) | — |
| `plugins/goals` | `servo-agent-plugin-goals` | FSL | yes | `/goal`: starts the session's next turn until what the owner asked for is true, by their check and a second model ([goals](tech/goals.md), [ADR-0135](adr/0135-a-goal-is-judged-by-a-second-model.md)) | plugin-sdk |
| `plugins/plan` | `servo-agent-plugin-plan` | FSL | yes | `/plan`: holds the project until the owner has approved a plan, then keeps its tasks ([plans](tech/plans.md), [ADR-0175](adr/0175-plan-mode-holds-what-git-would-show.md)) | plugin-sdk |
| `plugins/github` | `servo-agent-plugin-github` | FSL | yes | Issues and pull requests that a prompt names with `#`, read through the owner's `gh` ([GitHub](tech/github.md)) | plugin-sdk |
| `plugins/memory` | `servo-agent-plugin-memory` | FSL | yes | Notes that outlast a session: the `memory` command, the list a new session starts with, `/memory`, and what `servo memory` prints ([F131](ROADMAP.md), [memory](tech/memory.md), [ADR-0123](adr/0123-memory-is-the-owners-and-the-model-keeps-it.md)) | plugin-sdk |
| `plugins/search` | `servo-agent-plugin-search` | FSL | yes | `search`: web pages that match a query, through Exa's free trial or a service of the owner's, and the boxes that set one up ([F56](ROADMAP.md), [web search](tech/web-search.md), [ADR-0129](adr/0129-search-starts-as-a-trial-and-halts-at-its-limit.md)) | plugin-sdk |
| `plugins/reflection` | `servo-agent-plugin-reflection` | FSL | yes | Reads finished sessions in the background, and keeps what a later one should know as memories; `/reflect` and `/reflect setup`. Off by default ([F194](ROADMAP.md), [reflection](tech/reflection.md), [ADR-0124](adr/0124-reflection-edits-memory-and-proposes-the-rest.md)) | plugin-sdk |
| `plugins/web` | `servo-agent-plugin-web` | FSL | yes | The server of the [web interface](tech/web.md): the page's files, signing a browser in with a one-time code and a key, and one connection for each page. It holds the page of the [Mac app](tech/mac-app.md), and `servo web` starts it ([F71](ROADMAP.md), [ADR-0084](adr/0084-the-web-interface-signs-in-with-a-key.md)) | plugin-sdk |
| `plugins/workflows` | `servo-agent-plugin-workflows` | FSL | yes | [Workflows](tech/workflows.md): reads and checks a `WORKFLOW.md`, runs its agents and commands, and adds the `workflow` command, `/workflows`, and one slash command per workflow ([F58](ROADMAP.md)) | plugin-sdk |
| `plugins/widgets` | `servo-agent-plugin-widgets` | FSL | yes | [Widgets](tech/widgets.md): starts small programs of the owner's in the sandbox, tells them what happens, checks the rows they describe, and adds `/widgets` and the `widget` command. It asks the CLI for processes, costs, and memory use through `WidgetHost` ([F224](ROADMAP.md)) | plugin-sdk |
| `testing/fixture-plugin` | `servo-agent-fixture-plugin` | FSL | no | Test-only plugin that installs a hosted command and slash command. Linked only by the unpublished E2E `servo-fixture` binary, so no published crate depends on it | plugin-sdk |
| `cli` | `servo-agent` | FSL | yes | Library entry point (`servo_agent::run`) and thin `servo` binary: composition root, arg parsing, headless runner, shim-client mode. Default features are `tui` (terminal frontend), `otlp` (OTLP export in core), `voice` (voice input), and `web` ([web interface](tech/web.md)) | core, plugin-sdk, plugin-agents, plugin-auto-merge, plugin-btw, plugin-checkpoints, plugin-commands, plugin-budgeting, plugin-compaction, plugin-context, plugin-context-files, plugin-copilot, plugin-github, plugin-goals, plugin-hooks, plugin-jobs, plugin-mcp, plugin-plan, plugin-search, plugin-secrets, plugin-sandbox, plugin-skills, plugin-voice (optional), plugin-web (optional), plugin-workflows, plugin-worktree, tui (optional) |
| `testing/testkit` | `servo-agent-testkit` | FSL | no | In-process fakes: scripted provider, session and manager fakes, recording sinks, and reply builders | core, plugin-sdk |
| `testing/e2e` | `servo-agent-e2e` | FSL | no | Shared scenario drivers and mock Chat Completions, Messages, Responses, Generate Content, and Interactions server (axum, SSE) in its library, real-binary end-to-end tests, scenario files, and the `servo-fixture` test binary | servo-agent, fixture-plugin, plugin-secrets (`fixtures`) |
| `quality` | `servo-bench` | FSL | no | Python: the benchmark of Servo against another agent, and the evals of its own changes and features | — |

The `servo-agent` prefix is decided, not provisional: `servo` belongs to Mozilla on crates.io, and `cargo install servo-agent` has to install a binary called `servo`, so the CLI crate carries the prefix while its `[[bin]]` keeps the short name ([ADR-0010](adr/0010-publishable-crates.md)). The workspace manifests define the published set: a crate marked `Ships` sets its publish flag for crates.io, while every other crate, including the test-only crates, stays unpublished with `publish = []`. `scripts/publish-plan.py` derives the dependency order from `cargo metadata`, and publishing runs bottom-up from clean synced `main` after the release PR merges, as described in [ADR-0014](adr/0014-local-releases-with-the-release-skill.md) and [ADR-0042](adr/0042-published-set-from-manifests.md); a release packages and verifies every published crate before the first upload.

Dependency rule: plugins depend only on `servo-agent-plugin-sdk`, never on `servo-agent-core`. `task deps:rule` enforces this from the resolved `cargo metadata` dependency graph, so target-specific, optional, renamed, and transitive edges count. It keeps the plugin boundary honest and the MIT crates self-contained.

### Plugin system

Detailed in [tech/plugin-system.md](tech/plugin-system.md). In summary:

- `trait Plugin { fn manifest(&self) -> Manifest; async fn register(&self, reg: &mut Registry, cfg: &PluginConfig) -> Result<()>; }`
- Plugins are compiled in and listed in `servo-agent`'s composition root ([ADR-0002](adr/0002-compile-time-plugins-then-jsonrpc.md)). Each gets a top-level `<id>` config object. A plugin is enabled unless `<id>.disabled` is `true`; a project layer may set plugin/built-in entries only when the canonical project root is trusted for its current content digest in `$SERVO_HOME/trust.json` (untrusted projects are refused headlessly or asked about in the TUI's startup question box, per [ADR-0017](adr/0017-project-trust-store.md)), while TUI presentation keys remain project-settable and security-owned keys stay user-only even for a trusted project. A build marks the plugins it cannot start without (`core`) and setting `disabled` for one of those is an error.
- Registry contributions: commands, hooks, slash commands, prompt contributions, prompt adornments, providers, executor factories, context policies, frontends, slash command sources, [widgets](tech/widgets.md), and [name sources](tech/plugin-system.md#other-contribution-traits) ([MCP](tech/mcp.md#prompts-and-resources) and [agents](tech/agent-mentions.md), and [GitHub](tech/github.md)).
- Hook points are 22 non-exhaustive points: `session_start`, `session_end`, `turn_start`, `user_message`, `model_request`, `model_response`, `tool_before`, `tool_after`, `headless`, `instructions_loaded`, `pre_turn_end`, `turn_end`, `interrupt`, `pre_compaction`, `post_compaction`, `permission_request`, `worktree_create`, `worktree_remove`, `pre_model_switch`, `post_model_switch`, `mcp_elicitation`, and `mcp_elicitation_result`.
  - Plugin hooks are typed per point, for the first eight points. They run in ascending phase, then plugin id, followed by configured `hooks.handlers` in merged config order; handlers are sequential per event.
  - A plugin hook returns `Continue`, `Stop` (turn-level points), or `Deny` (`tool_before`); a configured handler may also `Allow`, `Ask`, or `Block` where its point permits. The first blocking verdict wins.
  - Each plugin hook runs on a scratch copy of the event; only a valid answer commits its changes. An error, panic, timeout, invalid answer, or cancellation discards them.
  - A plugin hook's fault follows its `fault_policy`: gating points default to fail closed (the hook stays active and returns `Stop`/`Deny` with reason `the hook faulted: <message>`), while observers and bookkeeping default to fail open (that one hook is turned off for the session and the chain continues). The first fault per plugin emits one `plugin.error{plugin, point, message}`.
  - A configured handler fails open on `Err`; a panic or timeout disables only that handler until reload. Every invocation reports `hook.completed`. A hook timeout defaults to 5s (`<id>.hook_timeout_s`).
- **Required capabilities** are checked at startup, with errors that name the candidate plugins:
  - a `Provider` implementation matching the resolved provider's `api`
  - exactly one executor matching `sandbox.mode`
  - for bare `servo`, the `tui` frontend (disabling the `tui` plugin makes bare `servo` an error; `servo run` still works); `servo app` and `servo web` likewise require their own surfaces, and no surface is substituted for a missing one

## Internal protocols

The specs live in [tech/protocols.md](tech/protocols.md):
- **Dispatcher protocol:** JSON-RPC 2.0 over NDJSON on the Unix socket. Methods are `command.invoke` with streamed `command.output` notifications.
- **Event schema** in the log and on the broadcast channel.
- **Session connection:** lets a surface in another process drive a session over a private Unix socket. Each interactive session has a host that opens one ([detached sessions](tech/detached-sessions.md#the-connection)).
- **External plugin protocol** (deferred): JSON-RPC over the plugin subprocess's stdio.

The SDK and log have serializable types with individual round-trip tests, and the
session connection has a loopback suite in one process and an end-to-end one across two.

## Decisions

| Decision | Chosen | Rejected | ADR |
|---|---|---|---|
| Model-facing tool surface | One bash tool + command index with `--help` disclosure | Many native tools; tool search; MCP-native tool lists | [0001](adr/0001-single-bash-tool-progressive-disclosure.md) |
| Plugin mechanism | Compile-time Rust crates; JSON-RPC subprocess plugins deferred | dylib/`abi_stable`; WASM components now | [0002](adr/0002-compile-time-plugins-then-jsonrpc.md) |
| Who acts | The model or the user; Servo informs, guards, and keeps books | Servo finishing work for the model, such as its commits | [0146](adr/0146-the-model-or-the-user-acts.md) |
| Loop extensibility | Fixed loop + hooks + drivable `SessionHandle` | Swappable loop trait; hooks-only | [0003](adr/0003-fixed-loop-drivable-sessions.md) |
| Provider APIs | Built into core behind the `Provider` trait; a plugin can add another | A plugin per vendor; Chat Completions only | [0089](adr/0089-provider-apis-are-built-into-core.md) |
| Process model | One process per session, apart from its terminal ([detached sessions](tech/detached-sessions.md)) | Always-on daemon | [0005](adr/0005-process-per-session.md), [0062](adr/0062-a-session-has-its-own-host.md) |
| License | FSL-1.1-MIT core, MIT SDK/protocol | PolyForm NC; BSL; AGPL+CLA; private | [0006](adr/0006-licensing.md) |
| Sandboxing | Pluggable executor; `macos` default on macOS with narrowable policy and loopback egress broker, `none` elsewhere; Docker planned | Docker-first; no sandbox | [0007](adr/0007-sandbox-as-pluggable-executor.md), [0015](adr/0015-macos-containment-policy-and-egress.md) |
| Event log format | JSONL + content-addressed blobs | SQLite | Not an ADR (cheap to reverse; A8) |
| Jobs as a command | `job` command plugin | `background` tool field | [0036](adr/0036-session-owned-background-jobs.md) |
| Editor help for config | JSON Schema generated from the key tree and plugin settings types | Hand-written schema; serde types for core's keys | [0077](adr/0077-generated-config-schema.md) |

## Risks

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Minimal prompt underperforms on the benchmark subset | Medium | High: the premise | Compare each run with the recorded baseline. Prompt is iterated with evals. Prompt contributions are inspectable. |
| Command index outgrows the budget as plugins accumulate | Medium | Medium | Soft budget warnings, per-server MCP commands, the 60-word summary cap |
| A named shell carries a variable that changes what a later command runs | Medium | Medium | Exported functions and `BASH_ENV` are dropped, and the read-only list applies only when every changed variable is known to be harmless ([named shells](tech/named-shells.md)). |
| Compile-time plugins slow down plugin authorship | High | Low | Accepted while the owner is the only author. Skills, MCP servers, and planned packages (`F183`) need no host rebuild. |
| FSL deters contributors | Medium | Low | MIT for the SDK. Revisit trigger in ADR-0010. |
| Hook API churn breaks plugins | Medium | Medium | Version `servo-agent-plugin-sdk`. Breaks are accepted until 1.0; from then on changes within a major version are additive. |

## Technical open questions

- **Canvas interfaces:** designed and not built ([canvases](tech/canvases.md)), but for the [browser](tech/browser.md) of the Mac app. The contract for a plugin's own panel is tried on built-in plugins before external ones get it.
- **WASM plugins:** deferred (PRD). Revisit only if subprocess plugins, themselves deferred, prove too slow or hard to distribute.
