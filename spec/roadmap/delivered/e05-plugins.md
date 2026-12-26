---
type: Roadmap
title: "E5 Plugin Runtime: delivered"
description: "Finished features and slices of the Plugin Runtime epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E5 — Plugin Runtime: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e05-plugins.md](../open/e05-plugins.md)

- [x] **F42 — Compiled plugin registry** (M1) ([host](../../../core/src/plugins.rs), [composition](../../../cli/src/plugins.rs))
  - [x] **S115** — Register a static plugin set, validate manifests and plugin IDs, and freeze contributions before sessions start.
  - [x] **S116** — Disable optional plugins through user config while refusing to disable required capabilities.
  - [x] **S117** — Demonstrate a fixture adding a command without core changes; refuse duplicate and reserved names.
  - [x] **S235** — Fixture-only `hello <name>` prints the greeting and echoes piped bytes; expose help through the normal dispatcher.
  - [x] **S236** — Fixture-only `delegate <task>` spawns a child with scoped commands, runs the task, and prints the child's answer.
- [x] **F43 — Progressive command disclosure** (M1) ([prompt builder](../../../core/src/prompt.rs), [fixture](../../../testing/fixture-plugin))
  - [x] **S118** — Build a short base prompt and one summary line per hosted command, with no tool help embedded in the prompt.
  - [x] **S119** — Answer `<command> --help` and `<command> -h` on demand without invoking the command handler; tag, order, and size prompt contributions.
  - [x] **S120** — Warn on oversized summaries or the prompt warn limit without blocking the session.
- [x] **F44 — Hosted command dispatcher** (M1) ([dispatcher](../../../core/src/dispatch.rs), [shim](../../../cli/src/shim.rs))
  - [x] **S121** — A PATH shim calls `command.invoke` on the Unix socket with the session token, command name, arguments, cwd, and allowed environment.
  - [x] **S122** — Bound stdin and output backpressure; emit `command.output` notifications for stdout/stderr and return the invocation exit status.
  - [x] **S123** — Record `command.invoked`/`command.finished`; cancel a disconnected shim and drain commands on shutdown.
- [x] **F45 — Plugin hooks** (M1) ([hook tests](../../../testing/testkit/tests/hooks.rs))
  - [x] **S124** — Run ordered hooks at the declared lifecycle points with isolated per-plugin session state.
  - [x] **S125** — Honor allowed rewrite, stop, and veto outcomes and report the reason to the model where relevant.
  - [x] **S126** — Disable a faulting plugin's hooks for the session and report the fault once.
- [x] **F46 — Frontend and slash registrations** (M1) ([SDK contracts](../../../sdk/src/frontend.rs), [plugin composition](../../../cli/src/plugins.rs))
  - [x] **S127** — Register frontends and slash commands without linking the TUI into core.
  - [x] **S128** — Validate frontend IDs, slash names, and aliases and route contributions to the enabled surface.
  - [x] **S237** — Provide fixture-only `/fixture-thing` in the E2E binary with no model turn.
- [x] **F47 — Additional registration and reload** (M3) (P1)
  - [x] **S129** — Add provider, executor, and internal context-policy registry selection without making the loop swappable.
  - [x] **S130** — Register an external executable on the command path and pass additional environment only through its allowlist.
  - [x] **S131** — Provide the explicit prompt refresh used by `/reload`, rebuilding contributions for the session without rebuilding on every turn.
  - [x] **S355** — Add `servo plugin enable|disable` writing user config and reporting resulting contributions.
  - [x] **S356** — Add `/plugin [ls|enable|disable]` with apply timing and refusal when disabling harms the session.
- [x] **F121 — Plugin live status** (M3) (after `F47`) ([ADR-0039](../../adr/0039-lazy-keychain-and-plugin-statuses.md), [SDK](../../../sdk/src/status.rs), [TUI](../../../plugins/tui/src/surface.rs))
  - [x] **S481** — Let plugins register cheap in-process `StatusContribution`s with a command-shaped id, validated unique within the plugin and allowed to repeat across plugins; order them by plugin priority then registration, expose them to `servo plugin ls`/`--json`, install them before the frontend runs, and replace them on `/reload` and session switch.
  - [x] **S482** — Poll installed statuses while drawing and show the first non-empty one as an accent spinner and dim one-line label above the prompt, ahead of an owner question and the turn status, hiding every duration timer and ticking on an idle surface; migrate the `secrets` keychain indicator onto it so the TUI has no secrets dependency.
- [x] **F48 — Context files** (M4) (P2) ([plugin](../../../plugins/context-files/src/lib.rs), [E2E](../../../testing/e2e/scenarios/context-files.yaml), [resume](../../../testing/e2e/scenarios/context-files-resume.yaml), [disabled](../../../testing/e2e/scenarios/context-files-disabled.yaml), [docs](../../../docs/content/latest/reference/built-in-plugins/context-files.mdx))
  - [x] **S132** — Add removable `context_files` plugin loading bounded root context files even without trust.
  - [x] **S441** — Load nested context files only as bash touches directories, parsing shell paths and avoiding duplicates.
  - [x] **S442** — Support Copilot-style `*.instructions.md` files with `applyTo:` frontmatter under `context_files.instruction_files` (`enabled`, `directories`), applying matching instructions only in their applicable scope.
  - [x] **S469** — Support Cursor-style `.mdc` rules in always, glob, described, and manual modes. ([Grok rules format](https://docs.grok.com/build/agents-window/rules))
- [x] **F49 — Skills** (M4) ([plugin](../../../plugins/skills), [command](../../../plugins/skills/src/command.rs), [ADR-0024](../../adr/0024-publish-the-skills-plugin.md))
  - [x] **S133** — Make `skill load <name>` print bounded skill content, path, and companion files with clear errors.
  - [x] **S240** — Discover skills by strict frontmatter metadata and add only a prompt index block, installing commands when skills exist. ([Agent Skills specification](https://agentskills.io/specification))
  - [x] **S305** — Search configurable global and project skill directories with precedence, deduplication, warnings, and trust.
  - [x] **S463** — Add `servo skill [ls] [--json]` and `skill load` over the session’s skill catalog.
  - [x] **S460** — Expose each skill as a `/<name>` command yielding to plugin commands and accepting arguments.
  - [x] **S459** — Honor Claude Code skill frontmatter for argument hints and model or user invocation restrictions.
- [x] **F50 — MCP client** (M4) (P2) (after `F37`) ([plugin](../../../plugins/mcp/src/lib.rs), [tech spec](../../tech/mcp.md), [ADR-0025](../../adr/0025-mcp-client.md), [E2E](../../../testing/e2e/scenarios/mcp-tools.yaml))
  - [x] **S134** — Add `mcp-<server>` and help commands listing tools for each server.
  - [x] **S135** — `mcp-<server> <tool> --help` prints that tool's description and input schema.
  - [x] **S136** — `mcp-<server> <tool> --json '<object>'`, `--json -` for stdin, and `--<property> <value>` for supported scalar properties invoke the tool.
  - [x] **S241** — Format MCP text, structured, and binary results consistently with distinct error and usage exit codes.
  - [x] **S306** — Support Streamable HTTP, legacy SSE, and stdio MCP transport with bounded reconnects outside the sandbox. ([ADR-0025](../../adr/0025-mcp-client.md))
  - [x] **S307** — Add `servo mcp` configuration commands with scoped storage, secrets, project approvals, and agent guards.
  - [x] **S308** — Apply documented MCP scope precedence, report losers, and refuse project definitions until trusted.
  - [x] **S357** — Add `/mcp` matching CLI operations with provenance and startup failure reporting.
  - [x] **S465** — Add the SDK seams the MCP plugin needs for dynamic help, config layers, secrets, and plugin settings. ([ADR-0025](../../adr/0025-mcp-client.md))
  - [x] **S466** — Write-protect project `.servo.json` files and ancestors in the macOS executor. ([ADR-0025](../../adr/0025-mcp-client.md), [ADR-0015](../../adr/0015-macos-containment-policy-and-egress.md))
  - [x] **S467** — Publish `servo-agent-plugin-mcp` after its dependencies in the manifest-derived release order at the next release; it shipped in `0.7.0`. See [ADR-0026](../../adr/0026-publish-the-mcp-plugin.md).
- [x] **F52 — Checkpoints and undo** (M5) (P2) ([ADR-0034](../../adr/0034-checkpoints-plugin.md), [plugin](../../../plugins/checkpoints/src/lib.rs), [E2E](../../../testing/e2e/tests/tui.rs), `undo_restores_the_files_a_turn_changed_and_names_what_it_restored`)
  - [x] **S139** — Snapshot changed workspaces into a session-owned shadow repository after calls and undo, bounded by history. ([hooks.rs](../../../plugins/checkpoints/src/hooks.rs), [shadow.rs](../../../plugins/checkpoints/src/shadow.rs), [settings.rs](../../../plugins/checkpoints/src/settings.rs))
  - [x] **S140** — Add idle-only `/undo` restoring selected checkpoints and noting disk changes to the model. ([undo.rs](../../../plugins/checkpoints/src/undo.rs))
  - [x] **S141** — Keep shadow checkpoints out of user Git history while defining delete, create, and partial-failure behavior. ([plugin system spec](../../tech/plugin-system.md#checkpoints-plugin), [shadow.rs](../../../plugins/checkpoints/src/shadow.rs))
  - [x] **S475** — Add plugin per-session state directories, redaction helpers, and hook-activity inspection to the SDK. ([ADR-0034](../../adr/0034-checkpoints-plugin.md), [session.rs](../../../sdk/src/session.rs), [hooks.rs](../../../sdk/src/hooks.rs), [lib.rs](../../../plugins/sandbox/src/lib.rs))
  - [x] **S476** — Publish `servo-agent-plugin-checkpoints` in manifest-derived order at the next release. ([ADR-0034](../../adr/0034-checkpoints-plugin.md))
- [x] **F55 — Ephemeral side questions** (M7) (after `F5`) ([ADR-0032](../../adr/0032-btw-plugin-and-ephemeral-forks.md), [plugin](../../../plugins/btw/src/lib.rs), [fork](../../../core/src/fork.rs), [box](../../../plugins/tui/src/aside.rs), [E2E](../../../testing/e2e/tests/tui.rs), `a_side_question_is_answered_in_a_box_and_leaves_no_trace`)
  - [x] **S148** — Seed `/btw` from committed context via an ephemeral fork that refuses all tool calls.
  - [x] **S149** — Show `/btw` replies in a dismissible box without modifying the transcript or stopping the turn.
  - [x] **S473** — Add the three additive SDK seams side questions need: `SessionHandle::ephemeral_fork` (an in-memory copy of a session that refuses every call, ended when its last handle drops), `FrontendServices::aside` (an answer shown apart from the conversation, the surface owning the future), and `SlashCommand::echoed` (whether the line that ran a command is shown). See [ADR-0032](../../adr/0032-btw-plugin-and-ephemeral-forks.md).
  - [x] **S474** — Publish `servo-agent-plugin-btw` in manifest-derived order at the next release. ([ADR-0032](../../adr/0032-btw-plugin-and-ephemeral-forks.md))
- [x] **F54 — Subagents** (M7) (P1) (after `F5`, `F6`) ([ADR-0056](../../adr/0056-subagents-are-background-jobs.md), [spec](../../tech/subagents.md), [plugin](../../../plugins/agents/src/lib.rs), [core](../../../core/src/agents.rs), [E2E](../../../testing/e2e/tests/agents.rs))
  - [x] **S146** — Add the `agent` command with `run`, which starts a child session no broader than its parent, waits with the shell timeout paused, and prints its answer. ([command.rs](../../../plugins/agents/src/command.rs), [E2E](../../../testing/e2e/tests/agents.rs), `run_outlasts_the_timeout_of_the_call_it_is_in`)
  - [x] **S147** — Deliver each ended agent's last message to its parent, during a turn or as a new one, as a report that never carries developer authority, exactly once across a crash. ([mail.rs](../../../core/src/agents/mail.rs), [E2E](../../../testing/e2e/tests/agents_security.rs))
  - [x] **S539** — Hold child sessions in the background service with `agent start`, `list`, `wake`, and `stop`, sharing job IDs, wakes, and cleanup, with `--only` on `job list` and `job wake`. ([background.rs](../../../core/src/background.rs), [jobs](../../../plugins/jobs/src/agents.rs), [E2E](../../../testing/e2e/tests/agents.rs), `jobs_and_agents_share_one_set_of_ids`)
  - [x] **S540** — Send a message to a running agent or continue one that ended with `agent send`, and read its conversation with `agent transcript`. ([agents.rs](../../../core/src/agents.rs), [transcript.rs](../../../plugins/agents/src/transcript.rs))
  - [x] **S541** — Start an agent with a copy of the parent's conversation with `--fork`. ([forking.rs](../../../core/src/store/forking.rs), [agent.rs](../../../cli/src/agent.rs))
  - [x] **S511** — Run several agents at once, with a caution past `agents.caution_at`, a queue past `agents.max_running`, and a depth limit, where an agent waiting on its own agents holds no slot. ([tree.rs](../../../core/src/tree.rs), [E2E](../../../testing/e2e/tests/agents.rs), `agents_waiting_on_agents_at_a_full_cap_still_finish`)
  - [x] **S512** — Give an agent its own worktree with `--worktree`, starting from the parent's files with uncommitted changes, and return a branch with the command that takes only its work, running no repository hook (after `F101`). ([git](../../../plugins/worktree/src/git/agent.rs), [host](../../../cli/src/agent/worktree.rs), [E2E](../../../testing/e2e/tests/agents_worktree.rs))
  - [x] **S513** — Count what an agent spends against every session above it, with a smaller limit for one agent and a default for all (after `F12`). ([accounts.rs](../../../core/src/tree/accounts.rs), [budgeting](../../../plugins/budgeting/src/hooks.rs), [E2E](../../../testing/e2e/tests/agents_budget.rs))
  - [x] **S464** — Load Markdown definitions from Servo's folders and then other tools' folders, the project's only when it is trusted, reporting duplicates and unreadable files. ([catalog.rs](../../../plugins/agents/src/catalog.rs), [trust.rs](../../../core/src/trust.rs), [E2E](../../../testing/e2e/tests/agents_definitions.rs))
  - [x] **S319** — Give each definition its own instructions, skills, model, effort, commands, and limits, and refuse one whose model is missing. ([definition.rs](../../../plugins/agents/src/definition.rs), [E2E](../../../testing/e2e/tests/agents_definitions.rs))
  - [x] **S542** — Run an agent with no write access to the project, enforced by the sandbox, passed down to what it starts, and refused where nothing enforces it. ([layout.rs](../../../plugins/sandbox/src/layout.rs), [E2E](../../../testing/e2e/tests/agents_read_only.rs))
  - [x] **S545** — Refuse a read-only agent's call to an MCP tool that is tagged as changing or destroying things, or is not tagged. ([command.rs](../../../plugins/mcp/src/command.rs), [E2E](../../../testing/e2e/tests/agents_read_only.rs), `a_read_only_agent_may_call_only_the_tools_tagged_as_reading`)
  - [x] **S320** — Run a headless session as a definition with `servo run --agent`. ([run.rs](../../../cli/src/run.rs), [E2E](../../../testing/e2e/tests/agents.rs), `a_whole_run_follows_a_definition`)
  - [x] **S543** — Start, watch, message, and stop agents from `/agents`, telling the parent what the owner did. ([agents.rs](../../../plugins/tui/src/agents.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [x] **S544** — Settle agents as interrupted after a crash, deliver what was not delivered, and continue one only when asked. ([agents.rs](../../../core/src/agents.rs), [E2E](../../../testing/e2e/tests/agents_recovery.rs))
- [x] **F51 — User hooks** (M19) (P3) (after `F37`, `F45`) ([ADR-0040](../../adr/0040-user-hooks-and-mcp-elicitation.md))
  - [x] **S137** — Supply the documented event to a handler configured under `hooks.handlers` (event, handler type, and bounded `timeout_s`): `command` runs an absolute path directly with JSON on stdin and an allowlisted environment, `http` posts redacted JSON with only configured headers (literal or `secret` references), and `timeout_s` is 1–600 (default 30) capped by host-owned `hooks.hook_timeout_s`. ([config.rs](../../../plugins/hooks/src/config.rs), [hook.rs](../../../plugins/hooks/src/hook.rs))
  - [x] **S138** — Honor a permitted veto and report hook failures or timeouts without hiding them: `Block` stops block-capable events with a reason, permission `allow` consumes only an offered capability once and never unsandboxes, errors fail open, and panic or timeout disables only that handler until reload. ([hooks.rs](../../../core/src/hooks.rs), [hook.rs](../../../plugins/hooks/src/hook.rs))
  - [x] **S309** — Cover the full event set for `hooks.handlers` entries: 18 configurable events (`headless`, `instructions_loaded`, `session_start`, `session_end`, `user_message`, `turn_end`, `interrupt`, `tool_before`, `tool_after`, `pre_compaction`, `post_compaction`, `permission_request`, `worktree_create`, `worktree_remove`, `pre_model_switch`, `post_model_switch`, `mcp_elicitation`, `mcp_elicitation_result`) over 21 hook points; block-capable events are `user_message`, `tool_before`, `pre_compaction`, `permission_request`, `worktree_create`, `worktree_remove`, `pre_model_switch`, and `mcp_elicitation`. `notification` is removed (no producer) and `file_changed` is deferred. ([hook.rs](../../../sdk/src/protocol/hook.rs), [plugins/hooks](../../../plugins/hooks/src/lib.rs))
  - [x] **S310** — Support an HTTP handler type alongside the command handler in `hooks.handlers`, with bounded `timeout_s`, only configured headers, no proxy or redirects, and a failure that never blocks the turn. ([hook.rs](../../../plugins/hooks/src/hook.rs))
  - [x] **S311** — Record `hook.completed` with its event, handler, outcome, duration, and redacted reason, so a hook that silently did nothing is visible. ([protocols](../../tech/protocols.md))
  - [x] **S510** — Let MCP servers elicit the owner: advertise form and URL elicitation, gate requests through `mcp_elicitation` hooks (decline on deny/block) and the owner or no-owner policy, record `mcp.elicitation.requested`/`resolved`, validate form schemas, and fire `mcp_elicitation_result`. ([elicit.rs](../../../core/src/session/elicit.rs), [mcp](../../../plugins/mcp/src/client.rs))
- [x] **F182 — A screen for MCP servers, with prompts and resources** (M12) (P2) (after `F50`, `S818`) ([spec](../../tech/mcp.md))
  - [x] **S830** — Apply a config that a screen changed without `/reload`: at once when the session is idle, after the turn when it is not, and its permissions from the next command either way. ([contract](../../tech/plugin-system.md#session-api), [driver](../../../core/src/actor.rs), [E2E](../../../testing/e2e/tests/connection.rs))
  - [x] **S831** — Run a server's prompts as `/server:prompt`, with their arguments in the menu. ([contract](../../tech/mcp.md#prompts-and-resources), [prompts](../../../plugins/mcp/src/prompts.rs), [tests](../../../plugins/mcp/src/prompts/tests.rs), [E2E](../../../testing/e2e/tests/tui/mcp.rs))
  - [x] **S832** — Attach a server's resources with `@server:address`, found by title, and let the model list and read them through `mcp-<name>`. ([contract](../../tech/mcp.md#prompts-and-resources), [resources](../../../plugins/mcp/src/resources.rs), [tests](../../../plugins/mcp/src/resources/tests.rs), [E2E](../../../testing/e2e/tests/tui/mcp.rs))
  - [x] **S833** — Open `/mcp` as a screen of servers by what they need, with what each one offers, a search over all of it, and approving, logging in, restarting, and turning off from it. ([contract](../../tech/mcp.md#the-page), [page](../../../plugins/mcp/src/screen.rs), [tests](../../../plugins/mcp/src/screen/tests.rs), [E2E](../../../testing/e2e/tests/tui/mcp.rs))
  - [x] **S834** — Add and remove a server from `/mcp` in guided steps, with a typed key kept in the keychain. ([contract](../../tech/mcp.md#the-page), [steps](../../../plugins/mcp/src/screen/adding.rs), [tests](../../../plugins/mcp/src/screen/adding/tests.rs))
