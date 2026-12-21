---
type: Roadmap
title: Servo roadmap
description: "The delivery checklist: milestones, epics, features, and slices, including completed work and planned surfaces."
tags: [spec, roadmap]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }
---

# Servo roadmap

This is the delivery checklist. The [PRD](PRD.md) owns outcomes and scope, the
[architecture](ARCHITECTURE.md) and [topic specs](tech/index.md) own contracts,
the [feature requirements](product/requirements.md) own acceptance criteria, and
the [ADRs](adr/index.md) record decisions.

## How to read this

- **Structure.** Deliverables are **Epic → Feature → Slice**. A slice is checked
  when the checkout holds its evidence; a feature or epic is checked when all
  its required children are.
- **Milestones** bundle features across epics. One closes when every feature
  under **Requires** is complete **and** every exit-gate item has evidence. The
  milestone after a feature's name is its primary home; a feature not named
  under **Requires** can land whenever its dependencies are ready.
- **Priority.** An open feature carries `(P1)` to `(P5)`: 1 is the immediate
  next work, 5 is nice-to-have. Dependencies (`after ...`) still set exact order
  and can pull a lower-priority enabler forward. Deferred items carry none.
- **Proposed** means scope or design is not committed. An unchecked item is not
  necessarily planned for the next milestone.
- **IDs.** `M`, `E`, `F`, and `S` IDs are unique within their type, not per
  parent. An item keeps its ID when it moves, and retired IDs are never reused:
  `S345` (folded into `S331`), `M11`, and `M12`. `S456`, `S457`, `S465`, and
  `S466` were each issued to two slices; the later slice of each pair was renumbered
  `S469`, `S470`, `S471`, and `S472`. Milestone numbers in historical
  ADRs refer to the plan as it stood then; [`adr/index.md`](adr/index.md) maps
  them onto this one.
- **Slices** name the command, key, protocol method, event, or visible action
  delivered, with the arguments that change behavior and the exit or refusal
  conditions. Proposed work describes the operation without committing to a
  spelling or wire format. Whether an operation ships as a CLI verb, a slash
  command, or both is a [surface contract](tech/surfaces.md#command-structure).
- [Deferred](#deferred) records owner decisions not to build something yet; it
  is not a backlog.

## Milestones

M1, M2, and M3 are delivered, and M1 remains the agreed MVP boundary. `M4` to
`M10` and `M13` to `M17` are proposed outcome groups ordered by owner priority.

- [x] **M1 — Terminal MVP.** Run a real coding task through the minimal harness. **Requires:** `F1`, `F2`, `F3`, `F4`, `F17`, `F18`, `F19`, `F21`, `F24`, `F25`, `F31`, `F32`, `F42`, `F43`, `F44`, `F45`, `F46`, `F60`, `F79`.
  Execution is local and unsandboxed at this gate. Jobs, request replay, and the benchmark baseline are not MVP requirements.
  **Exit gate:**
  - [x] Record the session log.
  - [x] Merge a real multi-file Servo change made entirely in the TUI.
  - [x] Demonstrate offline that a plugin adds a command without core edits.
  - [x] Demonstrate a killed run resumes with its history intact.
  - [x] Demonstrate headless runs work with the TUI disabled.
- [x] **M2 — Measurable runs.** Explain a run and reproduce a stored request. **Requires:** `F15`, `F22`.
  The Harbor harness and fixed 10-task subset (`F62`) are in place for a future run; recording the first live baseline (`S173`) and FreeHand parity (`F63`) are deferred.
  **Exit gate:**
  - [x] Replay a stored request byte-for-byte with a matching hash.
- [x] **M3 — Trusted core.** Run routine macOS coding tasks with containment, trust decisions, secrets, dynamic registration, and per-turn reasoning, and publish the crates. **Requires:** `F13`, `F35`, `F36`, `F37`, `F47`, `F81`, `F87`.
  **Exit gate:**
  - [x] Demonstrate a workspace task under the default sandbox with an escalation that waits for approval. ([E2E](../testing/e2e/tests/tui.rs), `a_refused_command_is_answered_at_the_surface`)
  - [x] Demonstrate a project trust decision. ([E2E](../testing/e2e/tests/trust.rs))
  - [x] Demonstrate secret redaction. ([E2E](../testing/e2e/scenarios/secrets-redaction.yaml))
  - [x] Demonstrate plugin enable/disable and prompt reload. ([E2E](../testing/e2e/tests/tui.rs), `reload_and_plugin_work_from_the_surface`; [CLI](../testing/e2e/scenarios/plugin-admin.yaml))
  - [x] Demonstrate reasoning-effort switching.
  - [x] Publish `servo-agent-sdk`, `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`, `servo-agent-plugin-sandbox`, and `servo-agent`, in that order. All six are on crates.io as of `0.3.0`; `servo-agent-plugin-sandbox` joined the published set at that version ([ADR-0016](adr/0016-publish-the-sandbox-plugin.md)), and `servo-agent-plugin-context` and `servo-agent-plugin-compaction` join it before `servo-agent` ([ADR-0020](adr/0020-publish-the-context-and-compaction-plugins.md)), followed by `servo-agent-plugin-context-files` ([ADR-0022](adr/0022-publish-the-context-files-plugin.md)) and `servo-agent-plugin-skills` ([ADR-0024](adr/0024-publish-the-skills-plugin.md)).
- [ ] **M4 — Context and instructions (proposed).** Bring repository instructions, skills, MCP, managed context, compaction, and caching. **Requires:** `F10`, `F11`, `F48`, `F49`, `F50`, `F99`, `F102`.
  `F99` is pulled forward because project bootstrap depends on repo instructions.
  **Exit gate:**
  - [x] Use repository context files, skills, and MCP in a session without changing the loop. ([context files](../testing/e2e/scenarios/context-files.yaml), [skills](../testing/e2e/scenarios/skill-load.yaml), [MCP](../testing/e2e/scenarios/mcp-tools.yaml))
  - [ ] Bootstrap project instructions.
  - [x] Inspect and edit context across resume. ([E2E](../testing/e2e/scenarios/context.yaml))
  - [x] Keep the cached prefix stable. ([E2E](../testing/e2e/scenarios/prompt-cache-prefix.yaml))
  - [x] Enable and remove compaction. ([enabled](../testing/e2e/scenarios/compaction.yaml), [removed](../testing/e2e/scenarios/compaction-disabled.yaml))
- [ ] **M5 — Configuration, distribution, and performance (proposed).** Make configuration and command surfaces consistent, distribute releases, and record performance evidence. **Requires:** `F64`, `F75`, `F89`, `F105`, `F119`.
  **Exit gate:**
  - [x] Manage configuration through the documented CLI and slash surfaces. ([CLI E2E](../testing/e2e/scenarios/config-admin.yaml), [override E2E](../testing/e2e/scenarios/config-override.yaml), [edit E2E](../testing/e2e/scenarios/config-edit.yaml), [TUI E2E](../testing/e2e/tests/tui.rs), `config_reads_and_writes_the_user_file_from_the_surface`; [docs](../docs/content/latest/reference/commands/config.mdx))
  - [ ] Install a release and complete first run.
  - [ ] Record performance evidence against the targets.
  - [x] Publish the versioned documentation site at getservo.dev.
- [ ] **M6 — Turn control and recovery (proposed).** Run background jobs, steer and control delivery, ask questions, and recover with checkpoints. **Requires:** `F6`, `F29`, `F33`, `F52`, `F88`, `F92`.
  **Exit gate:**
  - [ ] Demonstrate a running job.
  - [x] Demonstrate a checkpoint undo. ([E2E](../testing/e2e/tests/tui.rs), `undo_restores_the_files_a_turn_changed_and_names_what_it_restored`; [docs](../docs/content/latest/reference/slash-commands/undo.mdx))
  - [x] Demonstrate turn steering and delivery control. ([E2E](../testing/e2e/tests/tui.rs), `a_line_typed_over_a_running_turn_steers_it_by_default` and `a_line_typed_over_a_running_turn_queues_when_the_config_says_to`)
  - [ ] Demonstrate an ask-user round trip.
  - [ ] Demonstrate clean nested cancellation.
- [ ] **M7 — Delegation and fork isolation (proposed).** Delegate to cancelable subagents, ask tool-free side questions, and fork durable isolated workspaces. **Requires:** `F7`, `F8`, `F54`, `F55`, `F101`.
  `F7` is pulled forward because `F8` depends on it, and `F8` gives a fork the worktree `F101` creates.
  **Exit gate:**
  - [ ] Demonstrate a cancelable subagent.
  - [x] Demonstrate a side question answered without running a command. ([E2E](../testing/e2e/tests/tui.rs), `a_side_question_is_answered_in_a_box_and_leaves_no_trace` and `a_side_question_asked_over_a_running_turn_leaves_the_turn_alone`)
  - [ ] Demonstrate a durable fork restored independently with automatic worktree isolation.
- [ ] **M8 — Providers and inputs (proposed).** Run alternate and local providers, manage providers and session preferences, and accept rich media. **Requires:** `F9`, `F14`, `F94`, `F103`.
  Local provider plugin (`F98`) and expanded Chat Completions field coverage (`F112`) remain proposals assigned here and do not gate the milestone.
  **Exit gate:**
  - [ ] Run a session through an alternate provider with per-session preferences.
  - [ ] Manage providers and test keys.
  - [ ] Accept images and PDFs.
- [ ] **M9 — Extensions and policy (proposed).** Extend sessions through external plugins, hooks, templates, and named agents, and widen command and network policy. **Requires:** `F51`, `F53`, `F85`, `F96`, `F97`.
  The SDK contract pass (`F122`) must land before `F53`, `F65`, `F80`, `F82`, and `F83`.
  Broader command permissions (`F38`) and web search/fetch (`F56`) remain proposals assigned here and do not gate the milestone.
  **Exit gate:**
  - [ ] Invoke a user hook at documented points.
  - [ ] Load a minimal Rust external plugin with prompt, hook, slash-command, and session operations.
  - [ ] Use the prompt template and named agent plugins.
- [ ] **M10 — Session operations and controls (proposed).** Inspect and control sessions, and support persistent shells, diagnostics, and updates. **Requires:** `F23`, `F26`, `F34`, `F76`, `F90`.
  Session RPC (`F65`) remains proposed and does not gate the milestone. Editing ergonomics (`F28`) shipped ahead of the milestone and does not gate it.
  **Exit gate:**
  - [ ] Inspect and control a session through the shared session API.
  - [ ] Use named persistent shells and the session library.
  - [ ] Record diagnostics and update the binary.
- [ ] **M13 — Automation and review (proposed).** Run reviewable workflows, auto-merge, and GitHub mentions. **Requires:** `F58`, `F59`, `F95`.
  Local automations (`F100`) need their own ADR first and do not gate the milestone.
  **Exit gate:**
  - [ ] Show a recorded workflow outcome.
  - [ ] Show a PR run the owner can review and stop, with no merge without explicit authorization.
  - [ ] Resolve GitHub issue and PR mentions.
- [ ] **M14 — Desktop surface and review (proposed).** Expand the desktop surface with inspection, richer input, themes, editing aids, and review flows. **Requires:** `F27`, `F67`, `F69`.
  Language-server integration (`F57`), plan mode (`F116`), and diff review (`F115`) remain proposals assigned here and do not gate the milestone. Keybinding overrides and the `/keybinds` screen (`F93`/`S299`, `S412`) have shipped; only modal editing (`S300`) is still planned here, and it does not gate the milestone either.
  **Exit gate:**
  - [ ] Inspect a session visually in the desktop app.
  - [ ] Use additional desktop inputs.
  - [x] Apply a theme.
- [ ] **M15 — Budgets, diagnostics, and coverage (proposed).** Add budgets, headless contract extensions, diagnostics, and acceptance coverage. **Requires:** `F12`, `F61`, `F91`, `F104`.
  Automatic model pricing (`F118`) is assigned here and does not gate the milestone.
  **Exit gate:**
  - [x] Enforce a budget plugin. ([plugin](../plugins/budgeting/src/lib.rs), [ADR-0029](adr/0029-publish-the-budgeting-plugin.md), [request limit](../testing/e2e/scenarios/budget-requests.yaml), [cost limit](../testing/e2e/scenarios/budget-cost.yaml), [resume](../testing/e2e/scenarios/budget-resume.yaml))
  - [ ] Extend the headless run contract.
  - [ ] Write a local diagnostic log.
  - [ ] Keep acceptance and transport coverage current, including the session RPC contract.
- [ ] **M16 — Portability and language SDKs (proposed).** Run with supported Linux and container executors and distribute the language SDKs. **Requires:** `F39`, `F40`, `F80`, `F82`, `F83`.
  Version compatibility (`F80`) is pulled forward because the SDKs depend on it; Native Windows runtime (`F41`) and its distribution (`F120`) are assigned here as an optional platform and do not gate.
  **Exit gate:**
  - [ ] On Linux and container backends, demonstrate workspace containment, interrupt, and resume.
  - [ ] Publish the Python SDK under the version-compatibility policy.
  - [ ] Publish the TypeScript SDK under the version-compatibility policy.
- [ ] **M17 — Optional clients and surfaces (proposed).** Drive the harness from a full browser surface and an ACP editor client, and share desktop sessions. **Requires:** `F66`, `F68`, `F71`, `F73`, `F86`.
  Cross-client read-only following (`F70`) stays conditional and read-only terminal viewing (`F30`) depends on it; neither gates the milestone.
  **Exit gate:**
  - [ ] Send a turn, inspect the result, and interrupt it from the browser surface.
  - [ ] Send a turn, inspect the result, and interrupt it from the ACP editor.
  - [ ] Share a desktop session with extensions and canvases.
  - [ ] Use the unified surface entry points.

## Deliverables

- [ ] **E1 — Core Agent Harness**
  - [x] **F1 — Conversation loop** (M1) ([loop tests](../testing/testkit/tests/loop.rs), [tool schema](../sdk/src/protocol/tool.rs))
    - [x] **S1** — Use a provider-independent transcript. Offer just `bash` with required `command` and `description` and optional `dir` and `timeout`; do not expose the planned named-shell `session` argument yet.
    - [x] **S2** — Run calls in reply order, return malformed calls as tool errors and keep going, and commit `turn.finished` on a reply without calls.
  - [x] **F2 — Chat Completions provider** (M1) ([implementation](../core/src/provider/chat_completions.rs), [scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S3** — Accept named OpenAI-compatible endpoints and encode the same canonical request deterministically.
    - [x] **S4** — Encode streaming Chat Completions requests by default; translate SSE text and call chunks into `model.delta` and include usage in the final reply. Decode a whole JSON body when `--no-stream` is selected.
    - [x] **S5** — Record transient retries as `model.retry` before the first delta. If the stream breaks after a delta, commit received text and report `model.error` instead of replaying the stream.
  - [x] **F3 — Durable session storage** (M1) ([store](../core/src/store.rs), [resume tests](../testing/testkit/tests/resume.rs))
    - [x] **S6** — Append and sync `events.jsonl` before broadcasting committed events; keep `model.delta` and `tool.output` transient. Store blobs and output in owner-only locations.
    - [x] **S7** — Use `lock` to enforce one writer and rebuild the atomic `meta.json` cache from `events.jsonl` when it is stale or missing.
    - [x] **S8** — Repair and report a torn tail, reject complete corrupt records without truncating them, and retain all completed messages.
    - [x] **S9** — Restore tool-call/result pairing on interruption or resume; stop with an error if the event log cannot be written.
    - [x] **S411** — Create a session's directory and identity at its first message, not at `open`, and remove the directory on a clean close if nothing was recorded. A surface opened and left, an abandoned `/new`, and a silent headless run leave no session; a run killed before it says anything leaves one the next `open` removes.
  - [x] **F4 — Session control** (M1) ([actor](../core/src/actor.rs), [handle tests](../testing/testkit/tests/actor.rs))
    - [x] **S10** — Expose `SessionHandle::send`, `interrupt`, `wait_idle`, `snapshot`, and `subscribe`; queue turns, replay committed events after the requested sequence, and report dropped transient items.
    - [x] **S11** — Stop queued work on close, release subscribers, and report failed turns without treating partial output as success.
    - [x] **S12** — Apply `SessionHandle::set_model` between turns. Commit `model.changed` only after model resolution, and resume on the last model unless explicitly overridden.
    - [x] **S268** — Share `SessionManager::{create,resume,list,models,close}` across frontends, including open-time warnings and workspace-filtered listing.
  - [x] **F15 — Request and response records** (M2) ([session](../core/src/session.rs), [blob tests](../testing/testkit/tests/loop.rs))
    - [x] **S37** — Record encoder version, message IDs, prompt hash, parameters, and body fingerprint in `model.request`, including hook changes but excluding authorization headers.
    - [x] **S38** — Write the parsed reply blob before `model.response` cites it, without claiming it is the raw provider wire response.
  - [x] **F16 — Opt-in operational tracing** (M2) ([telemetry](../core/src/telemetry.rs), [telemetry tests](../core/src/telemetry.rs))
    - [x] **S39** — Export `servo.session`, `servo.turn`, `gen_ai.chat`, `servo.tool.bash`, `servo.command`, and `servo.hook` spans to `telemetry.otlp.endpoint`.
    - [x] **S40** — Export nothing without a configured collector; omit message content unless `telemetry.otlp.include_content` is enabled, and exclude credentials even then.
    - [x] **S41** — Continue the session with a bounded warning if the exporter fails.
  - [x] **F13 — Secrets plugin** (M3) ([plugin](../plugins/secrets/src/lib.rs), [store](../plugins/secrets/src/store.rs), [redaction](../plugins/secrets/src/redact.rs), [CLI](../cli/src/secrets.rs))
    - [x] **S34** — Resolve provider credentials from the OS keychain without exposing secrets to commands or diagnostics. ([key resolution](../core/src/provider/mod.rs), [E2E](../testing/e2e/scenarios/secrets-provider.yaml))
    - [x] **S273** — Store and retrieve named secrets, including provider API keys and MCP OAuth tokens, in the OS keychain; never write a secret value to config, a session log, or diagnostics. ([CLI](../cli/src/secrets.rs), [store](../plugins/secrets/src/store.rs))
    - [x] **S274** — Detect common secret formats in command output, tool results, and attached content and redact them before the model sees them, reporting that a redaction happened without printing the value. ([redaction](../plugins/secrets/src/redact.rs), [E2E](../testing/e2e/scenarios/secrets-redaction.yaml))
    - [x] **S275** — Keep storage and redaction in a removable plugin and document what is not covered when it is disabled. ([plugin](../plugins/secrets/src/lib.rs), [disabled E2E](../testing/e2e/scenarios/secrets-disabled.yaml), [README](../README.md), [quality](tech/quality.md))
    - [x] **S454** — Mark commands the bash tool spawns with `SERVO_BASH=1`; when set, the CLI hides and refuses interactive commands such as bare `servo` and `servo session resume` before reading config or starting a surface. ([shell](../core/src/shell.rs), [CLI access](../cli/src/args.rs))
  - [x] **F87 — Reasoning effort control** (M3) (after `F2`, `S12`) ([config](../core/src/config/mod.rs), [session](../core/src/session.rs), [encoder](../core/src/provider/chat_completions.rs), [TUI](../plugins/tui/src/commands.rs))
    - [x] **S277** — Keep one reasoning level per turn in the canonical transcript and encode it in the provider's own field (`reasoning_effort` for `chat_completions`, the only encoder), omitting it when the model has no such control. Selecting a level never changes the transcript.
    - [x] **S278** — Use `servo run --effort <level>` and `servo run --thinking <level>` for a new or resumed run; both spellings set the same stored level, overriding `providers.<name>.models.<id>.default_reasoning_effort`, and a level the resolved model does not support is refused with the supported set.
    - [x] **S279** — Carry the level across resume, apply a mid-session change only between turns, and commit it after the encoder accepts it.
    - [x] **S280** — `/effort [level]` and `/thinking [level]` show or change the session level from the TUI, remember the chosen level per provider/model across model switches and resume, refuse during an active turn, and report the effective level in the status line.
    - [x] **S391** — Carry reasoning as its own event rather than as text, so a surface can show the model thinking instead of inferring it from silence. The decoder reads the provider's reasoning field (`S394`); a provider that sends none emits none, and the encoder proves the kind is not folded into `model.delta`. The surface fills its thought line separately (`S396`).
  - [x] **F11 — Compaction plugin** (M4) (after `F10`) ([plugin](../plugins/compaction/src/lib.rs), [E2E](../testing/e2e/tests/tui.rs), [scenarios](../testing/e2e/scenarios/compaction.yaml))
    - [x] **S29** — Wrap the edit-applying policy with a summarizing child session inside a removable plugin; `compaction.auto` defaults to `false` and a build without the plugin never compacts. Context-policy selection stays internal with no `context.policy` config key. The `compaction` policy delegates to `core.edits` and registers at a manifest priority above the `context` plugin's, so the host selects it when installed. A `TurnStart` hook (registered only when `auto` is on) compares the last reply's `input_tokens` with `compaction.auto_threshold_percent` of the model's window and compacts; an unknown window or no usage yet skips, with one warning for an unknown window, and a timeout or summarizer error never stops the turn.
    - [x] **S366** — `/compact` summarizes the current session on demand through the same policy as `S29`, reports what it replaced and roughly what it saved, and refuses instead of discarding turns when the summarizer fails. Everything before the last turn except pinned messages is replaced by one summary written by a child on the `summarizer` model role that is offered no tool; a failure, an interrupt, or an answer cut off at the output limit commits nothing, and `Esc` or `Ctrl-C` cancels `/compact` while the summarizer works (the summarizer is stopped and nothing is changed). Summaries an earlier compaction left are read into the new one and superseded by it, so there is one summary of everything before the last turn. Automatic compaction is configured by `compaction.auto` and `compaction.auto_threshold_percent` (integer 1–100, default `80`, percentage of the resolved model's context window, used only when `auto` is true). The plugin declares a 120 second hook timeout in its manifest, and `compaction.hook_timeout_s` overrides it.
    - [x] **S30** — Preserve pinned context and expose the resulting edits for inspection through `context usage`.
    - [x] **S456** — Fall back to the models.dev catalog for a model's context window when `providers.<name>.models.<id>.context_window` is unset: the config value always wins, the catalog is fetched at most once a day into a cache under the servo home by a background task that never delays or fails a turn, a session reads only the cache, and a model the cache does not list has an unknown window. The body is read as it streams and refused past 16 MiB, a refresh attempt (successful or not) is recorded so an unreachable catalog is tried once a day and not by every session, saves go through a file of their own, and a window the cache supplies is still refreshed when it goes stale. Moved forward from `F118`/`S447`; the same cache also holds the models' prices (`S447`).
  - [x] **F10 — Model-managed context** (M4) (after `S129`) ([ADR-0019](adr/0019-model-managed-context-by-edits-and-priority-selection.md), [plugin](../plugins/context/src/lib.rs), [policy](../sdk/src/context.rs), [E2E](../testing/e2e/scenarios/context.yaml))
    - [x] **S26** — Report use and model limit with `context usage`; include a bounded meter in tool results. The limit is `providers.<name>.models.<id>.context_window`, unset means unknown, and the meter is one `[context <percent>%]` line appended to a text result the first time the window reaches each 10% step from 50% up (silent below 50% and while the limit is unknown), so the model hears about a filling window once per step rather than on every call. From 90% the line is a warning that names the `context` command and `context --help`.
    - [x] **S27** — Use `context drop <ids>` to exclude selected messages through a `context.edit` event, not by deleting their log records.
    - [x] **S238** — Use `context summarize <ids> --text` to replace selected messages in the model's view while preserving the original events.
    - [x] **S239** — Use `context pin <ids>` to protect context and `context unpin <ids>` to reverse a pin through an `unpin` edit.
    - [x] **S28** — Apply edits through `ContextPolicy` both live and on replay; the same committed edits produce the same model view after resume.
  - [x] **F102 — Prompt caching** (M4) (after `F10`) ([providers](tech/providers.md#providers), [config](../core/src/config/mod.rs), [encoder](../core/src/provider/chat_completions.rs), [prefix E2E](../testing/e2e/scenarios/prompt-cache-prefix.yaml))
    - [x] **S346** — Keep the cached prefix byte-identical across turns: the system prompt, command index, and tool schema come first, and volatile values (clock, session and request ids, per-request nonces, the tool's working directory) never enter it. The prompt itself carries only what is fixed while a process holds the session (os, arch, workspace, and the day it was rendered), so a resume or `/reload` on a later day renders it again, and `S351` says so. Stability is proved by the `extends_previous` assertion, which holds every request after the first to the previous request's tool schema and messages, through tool rounds, the context meter, and a resume in a new process. ([E2E](../testing/e2e/scenarios/prompt-cache-prefix.yaml), [assertion](../testing/e2e/tests/common/mock.rs))
    - [x] **S347** — Place explicit cache markers where a provider requires them, within that provider's limit, advancing them as the transcript grows and retiring the oldest without disturbing the ones after it. In `markers` mode `chat_completions` encodes every system, user, and tool message as text parts and puts `cache_control: {"type":"ephemeral"}` on at most three: the system message, the end of the previous request (the message before the newest assistant message), and the last message. An assistant message or an empty text is never marked, so the one breakpoint a drop costs is dropped rather than misplaced. The markers exist on the wire only: `model.request.cache_markers` records that they were asked for, so a replay builds the same bytes and no log holds a marker. ([encoder](../core/src/provider/chat_completions.rs), [replay](../core/src/replay.rs), [E2E](../testing/e2e/scenarios/cache-modes.yaml))
    - [x] **S348** — Declare caching per endpoint and model profile in `providers.<name>.caching.mode` and `providers.<name>.models.<id>.caching.mode`, never guess per request: `prefix` (the default) sends nothing extra, `markers` gets the markers of `S347`, and `none` sends none and says nothing about what invalidates a cache (`S351`). A model's mode overrides its endpoint's, and both are user-only. The cache rates `caching.read_per_mtok` and `caching.write_per_mtok` sit beside the mode and are read by `S468`; they win over the catalog's rates (`S447`). ([config](../core/src/config/mod.rs), [E2E](../testing/e2e/scenarios/cache-modes.yaml))
    - [x] **S349** — Read cache-read and cache-write tokens from the reply onto the usage event: `usage.cached_tokens` and the new `usage.cache_write_tokens`, both parts of `input_tokens` and absent when the provider reports none. `chat_completions` reads `prompt_tokens_details.cached_tokens` and `.cache_write_tokens`, DeepSeek's `prompt_cache_hit_tokens`, and LiteLLM's `cache_creation_input_tokens`, the nested form winning. `servo session inspect response` and the `--json` event stream carry them. No surface in `F102` shows a hit rate or a cost, because anything the model reads would then depend on whether a request hit (`S350`): hit rate and discounted cost move to `/cost`, `/usage`, and `servo usage` (`S74`, `S330`, `S328`), which read these fields and price them with the cache rates of `S468`, else the catalog's (`S447`). `servo usage` shows them to a person (`S468`) and withholds them, and the cost they move, from a bash tool call (`S328`); `/cost` and `/usage` are still planned. ([decode](../core/src/provider/chat_completions.rs), [inspect](../cli/src/inspect.rs), [E2E](../testing/e2e/scenarios/cache-usage.yaml))
    - [x] **S350** — A miss changes cost and latency only, never what the model reads: no turn's content, ordering, or tool behavior depends on whether the cache hit. Whether a reply reports a hit, a miss, a write, or nothing leaves every request, event, and tool call the same, and no surface the model reads shows a hit rate: `servo usage` withholds its cache figures from a bash tool call (`S328`). ([session](../core/src/session.rs), `what_the_model_reads_does_not_depend_on_whether_the_cache_hit`)
    - [x] **S351** — State the cache consequence of anything that rewrites the prefix, unless the model's `caching.mode` is `none`. `context drop` and `context summarize` say the provider's prompt cache is invalidated from the earliest message they name; a compaction (`F11`) summarizes where it invalidates the smallest suffix and says so; `/reload` warns that the cache is invalidated in full when the rendered prompt changed or the cache markers were turned on or off, and says nothing when it renders the same prompt; and a resume commits a `prompt_cache` warning when the prompt is not the one the last request sent (a new day, a plugin, or a config change can do it) or the encoder version moved, so neither silently reprices the session. A log with no request has no cache to lose and is not warned. ([session](../core/src/session.rs), [context](../plugins/context/src/command.rs), [compaction](../plugins/compaction/src/compact.rs), [E2E](../testing/e2e/scenarios/cache-resume.yaml))
  - [x] **F88 — Turn steering** (M6) (P2) (after `S10`) ([inbox](../core/src/steer.rs), [loop](../core/src/session.rs), [actor](../core/src/actor.rs), [actor tests](../testing/testkit/tests/actor.rs), [resume test](../testing/testkit/tests/resume.rs))
    - [x] **S281** — Add a core operation that delivers input to the running turn as steering, distinct from queueing the next turn, and record it so a resumed session reproduces the same model view. `SessionHandle::steer` leaves the input for the turn's next round boundary, where it is committed as a `user.message` with `steered: true`. Input accepted but unread when its turn ends interrupted, failed, or stopped runs next as a turn of its own, ahead of turns queued behind it.
    - [x] **S282** — Reject steering once the reply is committed and report whether a given input was steered or queued. `steer` answers `Delivery::Steered` or `Delivery::Queued`; the running turn closes its inbox just before it commits a reply with no calls, so an input arriving after that point queues, and one accepted before it keeps the turn going.
  - [x] **F5 — Child session API** (M6) ([assembly](../cli/src/child.rs), [child scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S13** — Return a `Spawned` handle and first reply from `SessionHandle::spawn(ChildSpec)`; use `ask` for follow-ups and refuse reentrant calls into the waiting parent.
    - [x] **S14** — Record `child.spawned` and give the child a separate log and token, resolved model and workspace, and a hosted command grant no wider than its parent's.
    - [x] **S15** — Preserve depth and effective grants through resume; refuse a resume whose lineage cannot establish the grant.
  - [x] **F6 — Nested cancellation and recovery** (M6) (after `F5`, `F32`) ([ADR-0027](adr/0027-settle-descendants-on-resume.md), [interrupt chain](../core/src/dispatch.rs), [crash scenarios](../testing/e2e/scenarios/child-crash.yaml))
    - [x] **S16** — Propagate interruption to a child turn the parent is waiting on. ([dispatcher](../core/src/dispatch.rs), [child](../core/src/child.rs), [TUI E2E](../testing/e2e/tests/tui.rs))
    - [x] **S17** — Decide and verify which session reconciles descendants' orphaned work after a crash; never silently report it stopped. ([ADR-0027](adr/0027-settle-descendants-on-resume.md), [recovery](../core/src/recover.rs), [assembly](../cli/src/assemble.rs), [crash scenarios](../testing/e2e/scenarios/child-crash.yaml))
  - [x] **F7 — Durable user forks** (M7) (after `F3`, `F5`, `F37`) ([store](../core/src/store.rs), [cut](../core/src/fork.rs), [CLI](../cli/src/sessions.rs), [TUI](../plugins/tui/src/commands.rs), [scenario](../testing/e2e/scenarios/session-fork.yaml), [E2E](../testing/e2e/tests/fork.rs), [rename scenario](../testing/e2e/scenarios/session-rename.yaml), [title E2E](../testing/e2e/tests/title.rs), [titler](../core/src/titler.rs), [spec](tech/sessions.md#forks))
    - [x] **S18** — Start an independent, resumable session from a finished turn without changing the source log: the fork holds its own copy of the source's records up to the cut and of every blob and saved output they cite.
    - [x] **S19** — Show lineage (`forked_from` on `session.created` and `meta.json`, and a `(forked)` mark after the title in `session ls` and the `/resume` picker) and use the fork's own lock, reading the source without its lock; resumed forks do not acquire broader grants, because a child is never forked and a fork is a depth-0 session nobody spawned.
    - [x] **S20** — Refuse, before anything is made, a session with no finished turn, a turn the log does not have, an unfinished turn, a session another session started, a source missing a file a kept record cites, and a log from before `$SESSION` naming whose results name a saved output by its full path.
    - [x] **S365** — `servo session fork <id> [--at <turn>]` starts the fork from a finished turn, defaulting to the latest, and ships with `/fork [turn]`, which switches to the fork; both name the source session and turn, refuse a turn the log does not have, and print the new session ID and how to reach it.
    - [x] **S470** — `/rename <name>` and `servo session rename <id> <name>` name a session: a committed `session.renamed` whose latest record is the title in `session ls`, the `/resume` picker, `meta.json`, and a fork's copy of it. The name is trimmed, one line, and cut to 60 characters with an ellipsis; `/rename` works while a turn runs and is refused before the session's first message, and the CLI command is refused for a session another process holds. A rename is not activity: it does not date the session or change which one a bare resume picks.
    - [x] **S458** — A new session is titled from its first message: with `session.auto_title` on (the default), the message goes as one request, with no tools and no child session, to the `model.summarizer` role (the default model when unset), and the few words it answers with are committed as a generated `session.renamed`. The request runs beside the turn and never holds it up, is best effort (a failure leaves the first line of the message as the title, with no warning), and is skipped for a resumed, forked, or child session. A generated title never replaces a name a person gave, whichever landed first. A summarizer on another provider keeps its own endpoint and key.
  - [ ] **F8 — Forked workspace isolation (proposed)** (M7) (P3) (after `F7`, `F101`)
    - [ ] **S21** — Keep documentable boundaries between transcript forks and optional Git worktrees.
    - [ ] **S22** — Demonstrate isolated file changes without modifying or automatically deleting the source workspace.
  - [x] **F101 — Automatic worktrees** (M7) ([ADR-0028](adr/0028-worktree-plugin.md), [plugin](../plugins/worktree/src/lib.rs), [E2E](../testing/e2e/tests/worktree.rs), [TUI E2E](../testing/e2e/tests/tui.rs), `worktrees_are_made_on_the_first_prompt_and_managed_from_the_surface`)
    - [x] **S341** — Detect a Git workspace or an existing worktree, and report the main checkout, the current branch, and whether another session already holds that branch, without writing outside the worktree. Detection (`git::Checkout::detect`, [git.rs](../plugins/worktree/src/git.rs)) reads files only; `/worktree` with no argument reports it ([commands.rs](../plugins/worktree/src/commands.rs)).
    - [x] **S342** — `servo run --worktree[=NAME]` creates a per-session worktree at `<worktree.root>/<repo>/<name>` on its own `servo/<name>` branch from HEAD, copies the source checkout's trust decision to it ([ADR-0028](adr/0028-worktree-plugin.md)), and opens the session there. The session's recorded `cwd` is the worktree, so a resume reattaches instead of creating a second one. `--no-worktree` runs in place. `--worktree` is refused with `--resume`, outside a git checkout, on an unborn HEAD, for a name or branch already taken, with the `worktree` plugin disabled, and under `SERVO_BASH`. ([run.rs](../cli/src/run.rs), [worktree.rs](../cli/src/worktree.rs), [E2E](../testing/e2e/tests/worktree.rs))
    - [x] **S368** — `/worktree [new|ls|rm]` covers the same three operations from the TUI, showing the current worktree, its branch, and any unmerged commits or dirty files before a removal is offered. ([commands.rs](../plugins/worktree/src/commands.rs))
    - [x] **S369** — `/branch [name]` reports, creates, or switches the session's Git branch in place, refusing a switch that would strand uncommitted work and naming the worktree and upstream it settled on. Switching a branch never changes the transcript, and a session started with `--worktree` gets its own branch rather than the main checkout's. ([commands.rs](../plugins/worktree/src/commands.rs))
    - [x] **S343** — Remove a session worktree only on explicit request: report unmerged commits and dirty files first, and never force-remove. Removal deletes its `servo/*` branch only when `git branch -d` accepts it, keeps and names it otherwise, and revokes the trust creation copied. A failure after the worktree exists (the trust write, or the session built in it) discards it rather than leaving it for a retry to multiply. ([worktree.rs](../cli/src/worktree.rs))
    - [x] **S344** — Show the worktree and branch in the session view and `servo session ls`, so it is always clear which checkout a session edits. ([sessions.rs](../cli/src/sessions.rs) BRANCH column, [frontend.rs](../plugins/tui/src/frontend.rs) title row)
    - [x] **S457** — With `worktree.auto`, every new top-level session (TUI startup, `/new`, `servo run`) gets its own worktree, created lazily on the first prompt through `SessionManager::before_first_send`, so a session opened and closed unused leaves no checkout. A directory that is not a git checkout, is already a linked worktree, or has no commit runs in place with one note. Resumes and child sessions are never moved. ([manager.rs](../cli/src/manager.rs))
  - [x] **F14 — Image and document inputs** (M8) (P3) ([attachments](../core/src/attachment.rs), [session](../core/src/session.rs), [encoder](../core/src/provider/chat_completions.rs), [CLI](../cli/src/run.rs), [TUI](../plugins/tui/src/view.rs), [E2E](../testing/e2e/tests/attach.rs))
    - [x] **S35** — Accept `ContentPart::Image`, store its media type and blob reference with the session, and restore it on resume. A person's message carries PNG, JPEG, GIF, or WebP files (32 MiB each, kind read from the bytes), written to `blobs/` before anything is committed and cited by the `user.message` with the name given; a resume reads each back by hash. ([attachments](../core/src/attachment.rs), [session](../core/src/session.rs), [fork](../core/src/fork.rs), [replay](../core/src/replay.rs), [spec](tech/sessions.md))
    - [x] **S36** — Deliver images through an encoder that supports them; report unsupported inputs explicitly. `chat_completions` sends an `image_url` data URL from the bytes the host puts in `ModelRequest.media`; a model the config declares not to take images (`capabilities.parts`) refuses a new attachment and is sent a note for one already in the history, with one warning. ([encoder](../core/src/provider/chat_completions.rs), [spec](tech/providers.md))
    - [x] **S276** — Accept PDF documents as input, store the media type and blob, and deliver them through an encoder that supports them or report the unsupported case explicitly. A PDF is a `ContentPart::Document` sent as a `file` part; any other document type is refused at encode time. Notebook (`.ipynb`) input stays deferred.
    - [x] **S471** — `servo run --attach <path>` (repeatable) puts the files ahead of the task text. Each is read and checked before the session opens: a file that is missing, not a regular file, unreadable, empty, over 32 MiB, or not an image or a PDF, or of a kind the model is declared not to take, ends the run with exit 2 and a remedy, and no session is created. ([args](../cli/src/args.rs), [run](../cli/src/run.rs), [E2E](../testing/e2e/tests/attach.rs), [spec](tech/surfaces.md))
    - [x] **S472** — Show an attachment in a user turn as a dim row naming its kind and file name, in the order sent, so a resumed session shows what was submitted; a message of attachments alone still draws its turn. Attaching from the TUI itself stays in `S229`. ([row](../plugins/tui/src/view.rs), [fold](../plugins/tui/src/app.rs), [design](DESIGN.md))
  - [ ] **F9 — Alternate providers** (M8) (P3) (after `S129`)
    - [ ] **S23** — Run a session through an Anthropic Messages provider plugin.
    - [ ] **S24** — Run a session through an OpenAI Responses provider plugin.
    - [ ] **S25** — Verify each provider is a deterministic encoder and does not replace the canonical transcript.
  - [ ] **F104 — Local diagnostic log** (M15) (P4) (after `F16`, `F90`)
    - [x] **S374** — Write `~/.servo/logs/servo.log` at the configured level, applying the same redaction rules as OTLP export: no credentials, and no message content unless content logging is explicitly enabled. ([logging](../core/src/logging.rs), [logging tests](../core/src/logging.rs))
    - [x] **S375** — Rotate the log daily, keep 7 files, and delete the oldest. A log that cannot be written degrades to no file with one warning and never fails a turn.
    - [ ] **S376** — `servo doctor` reports the log path, its current size, and when it next rotates, so a failed run has one place to look.
  - [x] **F12 — Budgeting plugin** (M15) (after `F10`, `F15`) ([ADR-0029](adr/0029-publish-the-budgeting-plugin.md), [plugin](../plugins/budgeting/src/lib.rs), [pricing](../sdk/src/pricing.rs), [narrowing](../core/src/config/mod.rs), [exit code](../cli/src/run.rs), [usage](../cli/src/usage.rs), [E2E](../testing/e2e/tests/usage.rs), [scenarios](../testing/e2e/scenarios/budget-cost.yaml))
    - [x] **S31** — Price input and output tokens with explicit `providers.<name>.pricing` and per-model `providers.<name>.models.<id>.pricing` overrides: `{ "input_per_mtok", "output_per_mtok" }` in USD per million tokens, both required, finite, and at least 0 (an explicit `0` is free), the model's winning over the provider's. Pricing is user-only: a project file may not set it, trusted or not, so a repository cannot zero a cost cap. The prices enforce `budgeting.limits.cost` and cost the `servo usage` report (`S328`) at the prices configured now; a request on a model with no price adds nothing to cost, and with a `cost` limit set the turn stops before sending a request with `budget cannot be checked:` naming the model, or naming the session model when none resolved, which fails closed. `input_tokens` already contains every cached token (`S349`); the cache rates `caching.read_per_mtok` and `caching.write_per_mtok` beside `caching.mode` (`S468`) price the cached and written parts of it, and a model with no explicit price takes the one the models.dev catalog states (`S447`). An explicit price, a zero included, wins over the catalog's and replaces it entirely. ([pricing](../sdk/src/pricing.rs), [config](../core/src/config/mod.rs), [E2E](../testing/e2e/scenarios/budget-cost.yaml), [unpriced](../testing/e2e/scenarios/budget-unpriced.yaml))
    - [x] **S32** — Stop further turns or requests at the limits the owner configures under `budgeting.limits`: `turns` (Servo turns that sent a request), `requests` (model rounds), `tokens` (input plus output), and `cost` (USD at the configured prices), each optional and counted over the whole session, rebuilt from the session's own log so a resume cannot reset a cap. With `budgeting.predictive_stopping` (default on) a request whose estimated input alone would cross `tokens` or `cost` is refused before it is sent; output is unknowable, so a reply can still overshoot by one request. The plugin supplies no cap of its own, so an install with no limits configured is unbounded and the plugin registers no hook. The budgeting manifest declares the `budgeting` narrow rules core enforces: a trusted project file may add a limit, lower one, or turn `predictive_stopping` on, never raise a limit or turn it off (`-c` is not narrowed), and a log the plugin cannot read stops the turn instead of lapsing the cap. ([plugin](../plugins/budgeting/src/lib.rs), [narrowing](../core/src/config/mod.rs), [requests](../testing/e2e/scenarios/budget-requests.yaml), [resume](../testing/e2e/scenarios/budget-resume.yaml), [cost](../testing/e2e/scenarios/budget-cost.yaml), [project](../testing/e2e/scenarios/budget-project.yaml), [fail closed](../testing/e2e/scenarios/budget-failclosed.yaml))
    - [x] **S33** — Stop via `TurnStart` or `ModelRequest`, record `turn.finished` with `reason: stopped` and `stopped_by` naming the plugin (`budgeting`) and the budget reason, and return headless exit code `4` instead of model-error exit `1`. `servo run` and the headless frontend answer through one function keyed on `stopped_by.plugin`, not on the reason's text, so any other plugin's stop keeps exiting `0`; stderr carries the reason and how to resume (`servo run -r`) even under `-q` and `--json`. Limits come from `budgeting.limits`; absent limits leave the run unbounded. ([exit code](../cli/src/run.rs), [headless](../cli/src/headless.rs), [E2E](../testing/e2e/scenarios/budget-requests.yaml))
    - [x] **S328** — `servo usage [--session <id>] [--since YYYY-MM-DD] [--json]` reports turns, requests, tokens, and cost from stored session logs, one row per UTC day and model plus a total; with no session selected it aggregates every stored session, children included, and `--session` takes a unique id prefix. Costs use the prices in force now (configured, else the models.dev catalog's, `S447`), at the cache rates of `S468`, and a model with no known price shows `-` and a line counts the requests left out. Cache reads, cache writes, and the hit rate sit beside the tokens (`S468`). Run with `SERVO_BASH` set (a bash tool call), the report withholds them: `CACHE READ`, `CACHE WRITE`, and `HIT RATE` are `-` and `cached_tokens`, `cache_write_tokens`, and `cache_hit_rate` are null, the columns and keys still present, and every request is priced as one that reported no cache tokens, all of its input at the input rate, so the cost does not move with hits and nothing the model reads depends on one (`S350`). `--json` prints one object with `schema_version: 1`, which the cache fields extend without changing it. It never contacts a provider, does not count a fork's copied prefix twice, and is read-only, so it is allowed under `SERVO_BASH`; a disabled `budgeting` plugin is refused with `servo plugin enable budgeting`. ([command](../cli/src/usage.rs), [report](../plugins/budgeting/src/usage.rs), [E2E](../testing/e2e/tests/usage.rs))
    - [x] **S329** — Make the scope of the report explicit in its first line: inside a session (`SERVO_SESSION_ID` set) the default is that session, outside one the default is the whole local history, and `--session` wins over the variable. ([command](../cli/src/usage.rs), [E2E](../testing/e2e/tests/usage.rs))
  - [x] **F118 — Automatic model pricing** (M15) (after `F12`, `F102`) ([prices](../sdk/src/pricing.rs), [catalog](../core/src/config/models_dev.rs), [cost](../plugins/budgeting/src/cost.rs), [report](../plugins/budgeting/src/usage.rs))
    - [x] **S447** — Infer a model's input and output rates, its cache read and write rates, and its context tiers from the cached models.dev catalog when no explicit price states them. It is the catalog `S456` fetches, in the same file, from the same URL variable, at the same once-a-day bound and 16 MiB cap, and it now also holds each model's prices under `prices` in USD per million tokens; a session reads only that cache. A price needs a finite `cost.input` and `cost.output` of at least 0; a tier (`cost.tiers`: a `context` size, past which every token of a request is charged at the tier's rates, not a band) that is malformed or of another type leaves the whole model unpriced, because a dropped tier would understate a spend cap; the listing is kept, so no other provider's price for the same model id stands in for it. A tier that states no cache rate charges its own input rate for those tokens, the legacy `context_over_200k` key is ignored, and so are the reasoning and audio rates, since usage cannot separate those tokens. An explicit `pricing`, a zero included, replaces the catalog's price for that model entirely, cache rates and tiers too, and explicit cache rates (`S468`) refine whichever price the model has; a model priced explicitly is flat, because config cannot state tiers. A provider named unlike the catalog's still matches when every provider that lists the model id agrees on its whole price and none lists it without a usable one, and a model the catalog lacks, an unreachable catalog, or a cache that cannot be read leaves cost unknown (`-` in `servo usage`); a `cost` limit then stops before a request naming the model, failing closed (`S31`), while without a cost limit the turn still runs. A cache written before prices existed counts as stale, so it refreshes within the day bound, and the background refresh runs when the default model's price is not stated, not only when its window is unset. Builds on `F12`/`S31` and `F102`/`S348`/`S349`. ([prices](../sdk/src/pricing.rs), [catalog](../core/src/config/models_dev.rs), [cost](../plugins/budgeting/src/cost.rs), [E2E](../testing/e2e/scenarios/budget-catalog.yaml))
    - [x] **S468** — Price cache reads and writes with `caching.read_per_mtok` and `caching.write_per_mtok` beside the `caching.mode` that `S348` ships, on a provider and under `models.<id>`: USD per million tokens, finite and at least 0 (`0` is free), user-only like `pricing`, and each rate resolved on its own, the model's winning over the provider's. They replace the catalog's cache rates (`S447`) in the base rates and in every tier, so an explicit rate is flat, and a rate left out is the catalog's when the price is the catalog's, else the input rate. With no price at all they price nothing and are not an error. `usage.cached_tokens` and `usage.cache_write_tokens` (parts of `input_tokens`, `S349`; a count past what is left of the input is clamped, reads first) are charged at their own rates and the rest of `input_tokens` at the input rate, in the budget's cost (`F12`) and `servo usage`; the estimate before a request cannot know whether it will hit, so it prices the whole input at the input rate (a ceiling of [ADR-0029](adr/0029-publish-the-budgeting-plugin.md)). `servo usage` also shows the reads, the writes, and the hit rate beside the tokens (`CACHE READ`, `CACHE WRITE`, `HIT RATE`, and `cached_tokens`, `cache_write_tokens`, `cache_hit_rate` in the JSON, `schema_version` still 1) to a person and not to a bash tool call (`S328`); the same figures in `/cost` stay `S74`. ([cost](../plugins/budgeting/src/cost.rs), [report](../plugins/budgeting/src/usage.rs), [config](../core/src/config/mod.rs), [prices](../sdk/src/pricing.rs), [E2E](../testing/e2e/tests/usage.rs))
- [ ] **E2 — CLI**
  - [x] **F17 — Setup, configuration, and help** (M1) ([args](../cli/src/args.rs), [config](../core/src/config/mod.rs))
    - [x] **S42** — Load JSONC user config from `~/.servo/config.json` (`SERVO_HOME` changes the directory; `SERVO_CONFIG` changes the file), with comments and trailing commas allowed. Apply workspace `.servo.json` layers, `SERVO_MODEL`/`SERVO_BASE_URL`/`SERVO_API_KEY_ENV`, then CLI model flags. Resolve `model` roles (`default`, optional `summarizer`, optional `decision`) and `budgets.system_prompt_warn_limit` (default `4000`). Use the stored workspace on resume.
    - [x] **S43** — Refuse project overrides of provider endpoint, API, header, capability, and key-source settings; telemetry, logging, and `experimental`; `bash.env_strip`; session-behavior `tui.submit_while_running`; planned `permissions` and `session`; and every plugin/built-in top-level entry (including `<id>.disabled` and `<id>.hook_timeout_s`). TUI rendering preferences (`tui.bash_verbosity`, `tui.transcript_verbosity`, and future `tui.components`) remain project-settable. Report the file, key, and remedy. `F35` supersedes the sandbox exclusion: a project `sandbox` block is shape-checked and accepted only where it narrows the effective user policy.
    - [x] **S44** — Resolve the default, summarizer, and decision model roles and each role's endpoint before starting a task; fail early on missing configuration or credentials, naming the role and source file.
    - [x] **S45** — Show the short command index with `servo --help`, `servo -h`, or `servo help`.
    - [x] **S217** — Give topic help through `servo help <command> [subcommand...]` or that command's `--help`/`-h`; cover `run`, `session`, `session ls`, `session resume`, `session inspect`, `session inspect request`, `plugin`, and `plugin ls`.
  - [x] **F18 — Headless execution** (M1) ([runner](../cli/src/run.rs), [entry point](../cli/src/main.rs))
    - [x] **S46** — Run `servo run <task|->` headlessly; `-` reads the task from stdin. Print the final answer to stdout, diagnostics to stderr, and return `0` on completion, `1` on runtime failure, `2` on usage/config error, or `3` on interruption.
    - [x] **S47** — With `servo run --json <task|->`, reserve stdout for JSON lines and leave diagnostics on stderr.
    - [x] **S48** — Use `servo run [-r|--resume[=ID]] <task|->` to continue an explicit session or the newest session a person started in the workspace; preserve the stored model unless overridden.
    - [x] **S49** — Run without invoking a TUI frontend, even when that plugin is disabled.
    - [x] **S218** — Use `servo run --no-stream <task|->` to request a complete response instead of SSE deltas.
    - [x] **S397** — Draw the reply as it arrives: each `model.delta` reaches the answer stream as text, and a round's end closes its line so a two-round turn reads as two. `--no-stream` draws the same text once, when the turn ends. The reply carries no markdown or syntax chrome in either mode (`S387` tints the block around it). `--json` records the same deltas and final reply in both modes, and a streamed reply is not drawn again when the turn's answer lands.
    - [x] **S219** — Use `servo run -q <task|->` or `servo run --quiet <task|->` to suppress progress without suppressing failures.
    - [x] **S220** — Use `servo run -m <model> <task|->` or `servo run --model <model> <task|->` to select a configured model for a new or resumed task.
  - [x] **F19 — Session discovery and interactive entry points** (M1) ([sessions](../cli/src/sessions.rs), [manager](../cli/src/manager.rs))
    - [x] **S50** — `servo session [ls] [--all] [--json]` lists workspace sessions newest first with title, activity, and status. `--all` includes other workspaces and their paths; `--json` emits one complete record per line. Omitting `ls` lists by default.
    - [x] **S51** — `servo session resume [id]` opens the newest local session a person started or a unique ID/prefix in the terminal. Report ambiguity, a writer lock, or a disabled TUI rather than picking another session.
    - [x] **S52** — Skip unreadable entries with diagnostics and preserve the newest-session ordering when cached metadata is stale.
    - [x] **S221** — Bare `servo` opens a fresh interactive terminal session. If the TUI is disabled, point to `servo run` rather than silently switching to a different frontend.
  - [x] **F20 — Plugin diagnostics** (M1) ([plugin listing and routing](../cli/src/plugins.rs), [scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S53** — `servo plugin [ls] [--json]` lists installed plugins, enablement, and effective contributions with no model required. Disabled plugins remain visible with no contributions; `--json` emits one object per plugin.
  - [x] **F21 — Prompt inspection** (M1) ([CLI report](../cli/src/inspect.rs))
    - [x] **S55** — `servo session inspect --system-prompt [--json]` renders the prompt, command index, and tool schema without a configured model.
    - [x] **S56** — Report per-contribution sizes, budget estimates, and warnings in text and JSON.
  - [x] **F22 — Stored-request replay** (M2) (after `F15`)
    - [x] **S57** — Implement `servo session inspect request <session> <seq>`. Resolve the session and `model.request` event, replay the recorded inputs, and compare the bytes with the original body hash.
    - [x] **S58** — Inspect a committed request from a session another process owns without taking its writer lock.
    - [x] **S59** — Report a missing blob, incompatible encoder, non-request event, or hash mismatch rather than presenting an unverified body as exact.
  - [x] **F84 — Full response inspection** (M2) (after `F15`)
    - [x] **S222** — Settle original-wire versus parsed-reply fidelity with the [inspectability requirements](product/requirements.md#inspectability) without weakening credential redaction.
    - [x] **S223** — Make the full response available locally for inspection and state its fidelity; distinguish the existing parsed-reply blob from raw wire bytes.
  - [x] **F89 — Configuration commands** (M5) (after `F17`) ([CLI](../cli/src/config.rs), [writes](../core/src/config/write.rs), [keys](../core/src/config/keys.rs), [timing](../core/src/config/apply.rs), [ADR-0023](adr/0023-config-commands-and-overrides.md))
    - [x] **S285** — `servo config get <key>`, `servo config set <key> <value>`, `servo config ls [--json]` (alias `list`), and `servo config unset <key>` read and write the JSONC user config file only, preserving comments, trailing commas, and key order. Every key is writable there, including the user-only keys `S43` forbids in a project override; the command never reads or writes a `.servo.json`. A key is dot-separated, with a segment holding a dot quoted (`models."gpt-4.1"`) or bracketed (`models[gpt-4.1]`); a value is JSON when it parses and text otherwise. A write validates the whole candidate file (schema, values, plugin settings) and a refusal leaves it untouched; `<plugin>.disabled` goes through the `servo plugin enable|disable` path. ([E2E](../testing/e2e/scenarios/config-admin.yaml))
    - [x] **S286** — Accept a global, repeatable `-c <key>=<value>` before the command as a per-invocation override in precedence `defaults < user < project < env < -c < dedicated flags`; a `SERVO_*` variable yields to a `-c` of the same key. Unknown or misspelled keys are already rejected unconditionally by the config schema, so this slice adds no strict-mode flag. `-c` and every `servo config` command are refused under `SERVO_BASH`. ([E2E](../testing/e2e/scenarios/config-override.yaml))
    - [x] **S287** — Report, for each key a write changes, when a running servo applies it: `after /reload` (the reload refresher rebuilds it), `next session`, or `restart` (read once per process). `-c` is this run's by construction. One table serves the CLI and the TUI. ([table](../core/src/config/apply.rs))
    - [x] **S325** — `servo config edit` opens a draft of the user config in `$VISUAL` or `$EDITOR`, validates the JSONC result on save, reports a nonzero editor exit without overwriting the file, keeps a draft that does not validate (or that a concurrent write overtook) and names it, and reports when each changed key applies. ([E2E](../testing/e2e/scenarios/config-edit.yaml))
    - [x] **S352** — `/config get|set|list|unset` reads and writes the same JSONC-preserving user config from the TUI, including the user-only keys `S43` forbids in a project override, and names whether a change applies after `/reload`, in the next session, or after a restart. It never applies a change to the running session itself, so nothing reaches the executor or provider mid-turn; `/reload` (idle-only) is what picks up a reload-able change. ([slash command](../plugins/tui/src/commands.rs), [E2E](../testing/e2e/tests/tui.rs), `config_reads_and_writes_the_user_file_from_the_surface`)
  - [x] **F105 — Command surface conventions** (M5) (P2) (after `F89`) ([verb table and inventory test](../cli/src/verbs.rs), [E2E](../testing/e2e/scenarios/command-aliases.yaml), [TUI E2E](../testing/e2e/tests/tui.rs), `list_is_ls_on_the_slash_commands_that_list`)
    - [x] **S377** — Every CLI verb and slash command resolves its conventional aliases to the same operation and lists them in that surface's help rather than hiding them. `list` joins `ls` on `session`, `skill`, `plugin`, and `/plugin` and `/permissions`; `ls` is the leading spelling on every page, `config` included. Other operations (`config unset`, `trust revoke`, `plugin disable`) keep one spelling.
    - [x] **S378** — One inventory test enumerates every CLI verb and slash command with its aliases and help line, so a command added without either fails CI instead of shipping an undocumented spelling. The CLI half reads the table the parser resolves through; the slash half covers command names, aliases, and summaries, and a slash command's sub-verbs are pinned by its own tests.
  - [ ] **F103 — Provider management** (M8) (P3) (after `F9`, `F13`, `F89`)
    - [ ] **S360** — `servo provider [ls|show|add|remove|test]` lists the providers the config resolves, shows one provider's API, endpoint, key source, and models without printing a secret, and adds or removes one by writing `providers.<name>`.
    - [ ] **S361** — `/provider [ls|show|add|remove|test]` gives the surface the same operations as `servo provider`, including which provider and model the current session is running and whether a change needs `/reload` or a new session.
    - [ ] **S362** — An added provider's API key is stored by the secrets plugin (`F13`/`S273`) under `provider/<name>` and never in config, which holds at most a key-source reference (`api_key_env` or `api_key_secret`); the provider reports its key source (keychain or environment) and `test` reaches the endpoint once, reporting a bad key, a bad URL, and an unreachable host as distinct results.
    - [ ] **S363** — Refuse a provider the running build has no implementation for, or a name that collides with a configured one, rather than storing a definition nothing can load.
    - [ ] **S364** — `/model` lists models grouped by the configured providers and marks the one in use; a model belonging to a provider added this session is refused with the `/reload` or new-session step that would make it selectable, rather than failing to resolve.
  - [ ] **F90 — Environment diagnostics** (M10) (P3)
    - [ ] **S288** — `servo doctor [--json]` checks the install, resolved config and its sources, credential presence (never values), workspace trust, terminal capability, and Git, and returns a nonzero status when a check fails.
    - [ ] **S289** — Print a bounded, credential-free diagnostic bundle suitable for pasting into a bug report.
    - [ ] **S326** — `/changelog` shows the changelog for the running version and reports when the installed changelog is missing rather than showing an empty view.
    - [x] **S372** — `servo --version` (and `-V`) prints the version and build target, for example `0.3.0 (aarch64-apple-darwin)`: the version first, so a script can compare it, then the build target, without resolving config or credentials. It exists without a subcommand so scripts can probe an install. `/changelog` and `servo doctor` report the same version string.
  - [ ] **F23 — Session library** (M10) (P3) (after `F19`, `F37`)
    - [ ] **S60** — `servo session export <id> [--out FILE]` writes a read-only transcript without changing its source session, and `servo session search <query>` searches within a workspace; both ship as `/session export [--out FILE]` and `/session search <query>` in the TUI.
    - [ ] **S61** — `servo session archive|unarchive` ships with `/session archive|unarchive`; archived sessions stay on disk and are hidden from default listings, and both surfaces report where the session went and how to bring it back. Renaming is `S470`.
    - [ ] **S283** — `servo session delete <id>` ships with `/session delete <id>`; an explicit deletion happens only on a request naming the session, shows exactly what is removed, and refuses without a typed confirmation of that name. Automatic storage-limit pruning is defined separately by `S443`.
    - [ ] **S284** — `servo session search <query>` covers prompt history across sessions and reports each match with its session, turn, and timestamp when the query reaches beyond prompt text.
    - [ ] **S443** — Enforce a configurable total session-storage limit via `session.storage_limit`, a size string accepting SI units (`KB`/`MB`/`GB`/`TB`, powers of 1000) and IEC units (`KiB`/`MiB`/`GiB`/`TiB`, powers of 1024), e.g. `"10mb"` or `"100KiB"` (proposed default `"32GiB"`), by pruning the oldest inactive sessions when stored sessions exceed it; never prune an active or locked session, and report what was removed and how much space it freed.
  - [ ] **F100 — Local automations (proposed)** (M13) (P3)
    - [ ] **S337** — Define an automation as a schedule plus a durable prompt that wakes an existing session with its context, stored as inspectable plain data rather than hidden state.
    - [ ] **S338** — Support recurring and one-time triggers with enabled/disabled state, and show the last outcome and the next run time.
    - [ ] **S339** — Provide `servo automation list|add|remove|enable|disable|run` and `/automation [ls|add|remove|enable|disable|run]`, and record every run as an ordinary session event so it can be reviewed and stopped.
    - [ ] **S340** — Bound execution: an automation cannot widen permissions, cannot exceed the limits the owner configured, including those the budgeting plugin (`F12`) enforces when it is installed, and reports a missed run (host asleep, `servo` not running) instead of skipping silently. Requires an ADR, because waking sessions on a timer borders the excluded always-on service.
  - [ ] **F91 — Headless run contract extensions** (M15) (P4) (after `F18`)
    - [ ] **S290** — `servo run --max-turns <n>` overrides `budgeting.limits.requests` for the run. A headless run is one Servo turn, so the flag counts model requests, the unit the plugin's `requests` limit already counts: the budgeting plugin (`F12`) stops at it through its own hook, records the budget reason, and returns exit code `4` instead of a model error. With the plugin absent the flag is refused rather than becoming a core cap (after `F12`).
    - [ ] **S291** — `servo run --no-session` runs without persisting a session and refuses to combine with `--resume`.
    - [ ] **S292** — Return a structured final result validated against a supplied schema, failing with a distinct exit code when the answer does not satisfy it.
  - [ ] **F86 — Surface entry points** (M17) (P5) (after `F46`)
    - [ ] **S269** — Bare `servo` opens the TUI, `servo app` the desktop app, and `servo web` the web app locally (`S359`); `servo session resume` stays on `tui`. A surface the build does not link, or a plugin the configuration turned off, is reported with that reason and its fix instead of starting a different surface, and an unknown surface is a parse error rather than a runtime refusal.
    - [ ] **S358** — `servo app` launches the desktop app against the current workspace and reuses the session store the CLI uses; a build without the desktop surface or a missing OS runtime dependency is reported with its fix rather than failing obscurely.
- [ ] **E3 — TUI**
  - [x] **F24 — Interactive terminal baseline** (M1) ([TUI](../plugins/tui/src), [PTY tests](../testing/e2e/tests/tui.rs))
    - [x] **S62** — Start a removable ratatui frontend that renders streamed Markdown and highlighted code.
    - [x] **S63** — Persist input history in `~/.servo/history` (or `SERVO_HOME`); Up/Down recall it at the prompt's first/last line and move within multiline input otherwise.
    - [x] **S64** — Show tool description, command, live output preview, exit status, and duration; the summary carries a nonzero exit code. `tui.bash_verbosity` sets how much of a block is drawn (`S384`). A finished command and its output fold to one clipped row each and live blocks clamp to a height cap (`S433`). `Ctrl+O` expands captured output, including output spilled to a file; the capture's path is not drawn (`S406`).
    - [x] **S65** — Show the model on the status row and the working directory and branch on the title row (`S380`); keep scroll position and reflow on resize, freezing rows while scrolled off the bottom (`S433`). The scroll keys are `S405`. The session ID is in the exit hint (`S66`), and usage has no row until the protocol carries a context window.
    - [x] **S66** — Restore the terminal and print a resume hint on exit.
  - [x] **F106 — Surface visual system** (M1) (`sdk/src/palette.rs`, `sdk/src/palette/themes.rs`, `plugins/tui/src/palette_style.rs`, `view.rs`; `spec/DESIGN.md`)
    - [x] **S379** — Draw every terminal surface from one role table: thirteen roles, a 16-colour floor, and detection from `COLORTERM` and `NO_COLOR`, so the prompt, the transcript, the code blocks and `servo run` agree on what a tone means. Which theme supplies the tones is `S75`.
    - [x] **S380** — Fill the title row with the working directory (`$HOME` folded to `~`) and the branch behind a `⤷`, both in the metadata tone so the row carries no accent of its own, and the status row with the model on the left and the keys on the right; a row that does not fit drops a whole group from the front rather than clipping mid-word.
    - [x] **S381** — Draw a turn as the submitted words behind a `◆` in the user's tone on a band (`#26222d` on dark) that covers only its own words: one blank page row above and below, like every other block, and one cell of band before the mark. The band stays distinguishable from the page and from the selected fill.
    - [x] **S382** — Dock turns sent while another runs above the field under a `Queued Messages` heading: the two that run next behind an orange `◆` on the same band, then `+ N more`.
    - [x] **S383** — Draw the composer as a rounded frame in the dim tone, with a `→` on its last row reporting what Enter will do: dim when empty, the steer tone when it starts a turn, the queued tone with `queue` before it while a turn runs.
    - [x] **S384** — Draw a command block at `description`, `command` (the default), or `output`, set by `tui.bash_verbosity` and overridden per run by `--bash-verbosity LEVEL`. A finished block still folds (`S433`), and `Ctrl+O` recovers the whole command and output.
    - [x] **S385** — Open the command-name list as part of the field: the field's own top edge becomes the seam, the rows are one tone, the typed part is bold rather than tinted, and the picked row takes a filled background and a marked left edge.
    - [x] **S386** — Highlight a fenced block in the author's editor scheme: thirteen groups with keyword italic and `storage.type` under keyword, regex left at the scheme's violet, and no hues at all on a frame with no colour.
    - [x] **S387** — Draw `servo run`'s block in the same roles, resolved per stream so a redirected or `NO_COLOR` stream carries no escape, and tint the run's command, failure and hint lines with the tone each already had a word for.
    - [x] **S388** — Show a running command with a four-frame wedge (`◜◝◞◟`) stepping every other 60ms tick in the accent tone, settling in place to `✓` in the mark's green, `✗` in the alert tone or `■`, so the only motion on the surface is what is actually moving. A failed call carries its code in parentheses after the mark (`✗ (exit 101)`).
    - [x] **S392** — Space every block from one place: exactly one blank page row between any two blocks. The band contributes none of that row.
    - [x] **S393** — Open a reply in the turn's `◆` column with a wedge that settles to a filled `●` when the turn ends, and put the turn's thought above the body as one dim italic line with its measured duration (`Thought for 1.5s`). The body fills from the reasoning event (`S396`); a provider that sends none leaves it duration-only. It collapses to the heading when the thought closes and returns on `Ctrl+O` (`S433`).
    - [x] **S398** — Draw no mark and no blank row for a reply with an empty body. The check is on the reply's text, so a turn that only ran commands keeps its command blocks.
    - [x] **S403** — Give each note its own one-cell ASCII mark: `~` in the metadata tone for a remark about the machine's own working, `?` in the accent for a question that blocks the turn, and `!` in the warn tone for a problem the surface carried on past. A turn a plugin stopped is a failure block naming the plugin and its reason.
    - [x] **S402** — Mark the command in any line that names what to type: `Resume with: servo session resume <id>` puts the command and ID in one accent span and leaves the rest plain. One function per side draws it (`plugins/tui/src/notice.rs`, `cli/src/style.rs`), so a pipe, `NO_COLOR`, a `dumb` terminal, or a test binary gets the plain sentence, and the ID is never wrapped or split.
    - [x] **S401** — Colour the marks that name the workspace in the accent: the title row's `⤷`, a command's `$`, and the settled reply's `●`. The spinner's wedge settles into the ink it turned in, and `⤷` stays the only saturated cell on the title row.
    - [x] **S400** — Draw a failure the way `servo run` does: `!` in the alert tone in the mark column with `Error:` and what failed beside it, then `Hint:` and the next step beneath in the metadata tone at the body's column. A note is not a failure. The turn whose line did not run takes the alert tone on its `◆`.
    - [x] **S399** — Put every mark in one column: `$` and `↳` sit in the cell of the turn's `◆` and the reply's `●`, with bodies in the cell after it. `↳` replaces `>` as the command's continuation mark, and every block derives its inset from one constant.
    - [x] **S404** — Show what the surface is doing on a fixed readout row directly above the prompt: the four-frame spinner in the accent tone and one word in the metadata tone (`stopping` and `retrying, attempt N` in the warn tone). The row is reserved blank while idle so the transcript never shifts, and stays above the completion list (`S433`). The words are `S415`.
    - [x] **S409** — Lead the status row with the model and fill its right side from one `control_hints` component: up to three key-and-verb pairs chosen by focus. An open picker or menu shows the keys that move and close it; a bare field shows `Shift+Enter Newline` and `Ctrl+O Expand`, plus `Ctrl+Enter Queue` or `Ctrl+Enter Steer` (the one `Enter` does not do) while a turn runs, naming `Alt+Enter` (`Option+Enter` on a Mac) instead on a terminal that cannot tell Ctrl+Enter from Enter. A line that starts with a typed `!` shows `Enter Run` and `Shift+Enter Newline` instead (`S294`). Each verb starts with a capital, like every word the surface writes about itself. A narrowing row sheds whole hints from the front and keeps the model. The keys named are the keymap's (`S299`): a moved key is the one taught, and an action left with no key shows no hint.
    - [x] **S410** — Settle a reply's mark as a filled `●` (U+25CF) rather than a hollow `∘`, matching the weight of the turn's `◆`. A command's output starts in the body's column, so a command and what it printed share one left edge.
    - [x] **S439** — Write command output the way the conversation is written: capitalised with no full stop (*Model is currently set to `provider/model`*), with the shared labels capitalised on both surfaces (`Error:`, `Hint:`, `Resume with:`). A bare `/model` names the session's model instead of opening the picker, `/q` is a second `/quit` alias, and `/help` is a table with no header row and each alias at the end of its summary. Each row stays on one line: a description that does not fit the terminal is cut with `…` (the alias note last to go), and `/plugin` is spelled `/plugin [command]`.
    - [x] **S461** — Clear the warnings a session opened with when the person sends their first line to the model, so what was news at startup is not clutter once they are working. A slash command is not that line, and a warning raised later stays. What the plugins, the config, and the prompt budget say is about the process, so the first session a surface opens says it and a session started from inside it (`/new`, `/resume`) says only what is about that session. A warning a command gives is drawn as the surface draws every other warning, by `FrontendServices::warn`, and not as the Markdown of the command's output.
    - [x] **S462** — Draw a skill as one dim row, `Loaded 1 skill: <name>`, behind the thought row's `◌` instead of dumping its text into the transcript: the turn a skill's slash command sends (opening with `<skill name="<name>">`, so a stored session reads back the same) and a successful `skill load <name>` the model runs, which also hides the command and its output. A load that failed is drawn as the command it is, `Ctrl+O` opens one back into the command, and a condensed group counts skills apart from commands.
    - [x] **S405** — Scroll the transcript with the wheel (two rows), PageUp and PageDown (a screen), Shift+Arrow (a half), and Ctrl+Shift+Arrow (a row). Scrolling up freezes the view and counts new rows (`S433`); reaching the bottom or `Ctrl+End` resumes following. Capture the mouse on the alternate screen, which has no scrollback, and release it on every exit including the panic hook.
    - [x] **S406** — `Ctrl+O` toggles the newest expandable block in view (a command block or a finished reply thought), one at a time, and Esc collapses it. While frozen, expansion refreshes the snapshot without moving the scroll position or the unseen count (`S433`). No block draws its capture's path; the TUI keeps it only so an expanded block can read it back.
    - [x] **S407** — Grow the field upward and keep five transcript rows: wrapped lines take rows from the transcript down to that floor, then from the field.
    - [x] **S408** — Set the title row's `⤷` one cell off the path instead of two, so the path and its branch read as one group.
  - [x] **F25 — Interactive controls** (M1) ([slash commands](../plugins/tui/src/commands.rs), [frontend](../plugins/tui/src/frontend.rs))
    - [x] **S67** — Enter sends input; Shift-Enter inserts a newline, and Ctrl-Enter or Alt-Enter is the alternate submit (`S298`); Ctrl-J is bound to nothing. A typed line beginning with `/` routes to a frontend command instead of the model; a pasted one is the model's (`S78`).
    - [x] **S390** — Mark a running turn on the turn itself: the reply's first line carries the wedge, which settles to a filled disc (`S410`), so no row is spent and nothing shifts when the turn ends.
    - [x] **S389** — Ask a command's choice in one box drawn over the transcript: keys in the title, one line per row with the label left and a dim trailing column middle-truncated and capped at a third of the row, a `date · model` detail that drops when it does not fit, at most ten rows with a `1–10 of 24` marker, and the selection behind one bright left bar. `j`/`k` and Down/Up move, `Enter` and Space take, Esc dismisses. `/resume` puts the session ID in the trailing column, `/model` uses the same box, and a session with no title reads `untitled session`.
    - [x] **S68** — `/help` lists the slash commands the frontend can actually route, including those installed by enabled plugins; help is not a model turn.
    - [x] **S69** — `/resume [id]` opens a stored session. With no ID, show the workspace session picker; on cancel or a locked session, keep the current session and report the lock inline.
    - [x] **S70** — `/model [provider/model]` chooses a model from a picker or accepts a configured model name. Refuse during an active turn, and keep the current model on resolution failure.
    - [x] **S224** — `/new` opens a fresh workspace session and switches only after it opens successfully. `/clear` is its alias (`S231`).
    - [x] **S225** — `/quit` closes the current session and exits the terminal surface.
    - [x] **S226** — `/exit` is an alias for `/quit`, including the same cleanup and resume hint.
    - [x] **S227** — Match slash names case-insensitively and pass their arguments to the handler. For an unknown name, point to `/help` without sending anything to the model.
    - [x] **S270** — Ctrl-C or Esc interrupts the foreground model reply or command during a turn. At idle, Ctrl-C clears a nonempty prompt and exits only if it is empty.
    - [x] **S271** — Page Up/Down scroll the transcript; Ctrl-Home moves to the start and Ctrl-End returns to following new output.
    - [x] **S272** — Home/Ctrl-A and End move to line edges (`Ctrl-E` opens the editor instead, `S327`); Backspace/Delete and arrows edit or navigate; Ctrl-W deletes a word and Ctrl-U clears the prompt.
  - [x] **F110 — Reasoning stream** (M3) (`sdk/src/protocol/event.rs`, `core/src/provider/chat_completions.rs`, `plugins/tui/src/view.rs`; after `F87`)
    - Reasoning is echoed back on the next request, not only drawn, because a thinking-mode endpoint sent tools rejects a request that drops it.
    - [x] **S394** — Decode `reasoning_content` (or the provider's equivalent field) out of the chat_completions chunk, additively and defaulted, so a provider that sends none is unchanged and no text is invented where the stream is silent.
    - [x] **S395** — Carry the decoded reasoning as its own delta kind and its own event (`S391`), so a reader can tell a thought from an answer without inspecting the text, and the encoder round-trips a turn with no reasoning to the bytes it had.
    - [x] **S396** — Fill the thought line's body from the reasoning event: dim italic while it streams, collapsing to one dim italic line with its measured duration when it ends (`S433`). A provider that sends no reasoning keeps the duration-only form.
  - [x] **F111 — A surface that shows it is working** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/compose.rs`, `plugins/tui/src/view.rs`; after `F110`, `S404`)
    - [x] **S413** — Draw a tool call while the model is still writing it: its name the moment it arrives, its arguments as they land, and the command once its half-written JSON string is whole, with no status word or output row. The started call takes over the same row rather than opening a second.
    - [x] **S414** — Clock the wait: the phase's measured duration beside the readout's word and the turn's total beside the model, both redrawn on the existing tick and absent while idle. `S428` moved both.
    - [x] **S415** — Name what the model is doing: `thinking` while reasoning streams, `working` while an answer is written, and `executing` while a command runs; `writing` and `running` are retired from the readout. A command block keeps its own `running`.
  - [x] **F113 — The clock, the mark and the case** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/view.rs`, `core/src/session.rs`; after `F111`)
    - [x] **S427** — Capitalise every label the surface writes about itself (`Thinking`, `Working`, `Executing`, `Stopping`, `Retrying, attempt N`, a command's `Running`, a reply's `Thinking…`). Copied text (model prose, command output, paths, branches, key caps) keeps its own case. The rule lives in `spec/DESIGN.md` under Typography.
    - [x] **S428** — Put the clock where the wait is: the turn's total at the right end of the readout row, a running command's elapsed time at the right end of its own row, and nothing on the status row. A running command's number is the same field a settled one reports.
    - [x] **S429** — Turn the mark on the row of a call still being written, replacing the still `·`. The started call takes the mark over unchanged, so the row keeps its shape.
    - [x] **S430** — Show `Thinking…` with a live clock while the thought streams and `Thought for` only once it settles, measured from the first reasoning delta to the last. A turn whose reasoning produced no other output falls back to the thought's own elapsed time, and a provider that sends none is unchanged.
  - [x] **F114 — A transcript that holds still** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/view.rs`, `plugins/tui/src/surface.rs`; after `F113`)
    - [x] **S433** — Hold the transcript still under a fast stream. Scrolling off the bottom freezes the rendered rows and counts arrivals in a bottom-edge `↓ N new rows · Ctrl+End to follow` overlay; returning to the bottom or `Ctrl+End` resumes following, and a resize rebuilds the snapshot at the new width. Live thoughts, commands, and output clamp to `max(8, floor(terminal height / 2))` rows including the `…` omission row, newest kept. A finished thought folds to its heading; a finished command and its output fold to one clipped row each with a dim, right-aligned `(+ N lines)` count, keeping ANSI colour and painting failed output in dim `ALERT`. `Ctrl+O` expands the newest expandable block in view, one at a time, and `Esc` closes it. The readout and turn clock sit on a fixed row above the completion list and prompt, blank while idle (`S404`, `S405`, `S406`).
  - [x] **F117 — Compact transcript mode** (M3)
    - [x] **S446** — `tui.transcript_verbosity` is `full` (per-block rendering) or `condensed` (default). Condensed coalesces contiguous pure thoughts, working or succeeded commands, and loaded skills into one summary row (`Thought for <total>, ran <N> commands, loaded <N> skills`, naming only the parts present). The current action shows normally until the next arrives, a closed thought on answering prose folds into the preceding group's summary, and `Ctrl+O` expands one group at a time. Prose, notes, failures, slash output, and user turns stay visible and split groups; closed turns and idle groups fold whole.
  - [ ] **F29 — Ask User Questions (proposed)** (M6) (P2) (after `F37`)
    - [ ] **S81** — Let the model ask the owner an open-ended question and return the answer without treating it as approval.
  - [x] **F92 — Turn delivery control** (M6) (P2) (after `F88`) ([setting](../core/src/config/extract.rs), [keys and docks](../plugins/tui/src/app.rs), [send control](../plugins/tui/src/view.rs), [E2E](../testing/e2e/tests/tui.rs))
    - [x] **S297** — Configure `tui.submit_while_running` (user-only session behavior, not a rendering preference) to steer the running turn or queue the next one; the TUI shows which will happen before submit. The values are `steer` (the default) and `queue`, read from the user's config when a session opens. While a turn runs, the send control names what `Enter` will do (`Steer →` in the steer tone, `Queue →` in the queued tone) on a terminal that reports a held modifier, and shows the other mode while Ctrl or Option is held; any other terminal gets the arrow in `Enter`'s tone with no word. A steered line waits under a `Steering Messages` dock above `Queued Messages` until the turn commits it.
    - [x] **S298** — `Ctrl+Enter`, or `Alt+Enter` (`Option+Enter` on a Mac) on a terminal that cannot send it, submits with the inverse of the configured mode and reports which mode it used; `Shift+Enter` keeps inserting a newline (`S67`), and neither binding changes the other's contract. The report is where the line lands, in the steering dock or the queued dock, and the status row names the verb `Ctrl+Enter` will do before it is pressed. With no turn running both keys start a turn, and a terminal that cannot tell `Ctrl+Enter` from `Enter` reaches only the configured mode.
  - [ ] **F112 — Chat Completions field coverage (proposed)** (M8) (P3) (`core/src/provider/chat_completions.rs`, `sdk/src/protocol/message.rs`; after `F2`, `F110`)
    - The rest of the base `/v1/chat/completions` surface that the encoder and decoders drop. Every slice is additive and defaulted like `S394`: an endpoint that does not send a field behaves as it does today.
    - [ ] **S417** — Decode `usage.completion_tokens_details.reasoning_tokens` into `Usage` and `model.response`, so the status line and the thought line report tokens spent thinking beside the duration. A reply that carries no details leaves the field absent rather than zero.
    - [ ] **S418** — Decode `message.refusal` and `delta.refusal` as their own reply outcome: a refusal ends the turn with the refusal text the endpoint gave, never as an empty reply that stopped.
    - [ ] **S419** — Keep the error envelope's `type`, `code`, and `param` on `Error::Status`; stop retrying a 429 that is permanent (`insufficient_quota`), and surface `context_length_exceeded` as the over-limit signal `S26` reads. Retry stays kind-based; a permanent status gets its own kind.
    - [ ] **S420** — Record the served `model`, `system_fingerprint`, and `service_tier` with `model.response`: a fingerprint change is reported as a cache-prefix change, and a served model that differs from the requested one is named rather than assumed.
    - [ ] **S421** — Read `reasoning` and `reasoning_details` beside `reasoning_content`, and echo reasoning back in the shape the endpoint produced, declared per provider/model `capabilities` rather than sniffed per reply; configured declarations are authoritative and unconfigured endpoint capabilities are sniffed once per endpoint and cached. An endpoint that sent none is sent none.
    - [x] **S422** — Decode the deprecated `function_call` shape and `finish_reason: "function_call"`, so an older vLLM, Ollama, or LM Studio reply executes its call instead of ending the turn with an unexecuted one.
    - [ ] **S423** — End the turn on an unenumerated ending (`content_filter` and any reason servo does not know) with a named warning instead of a silent empty stop, and refuse `n > 1` at encode time rather than dropping every choice but the first.
    - [ ] **S424** — Give `tool_choice`, `parallel_tool_calls`, `response_format`/`json_schema`, `strict` tool schemas, `max_completion_tokens`, and `seed` first-class knobs declared per provider/model `capabilities` (configured declarations win; unconfigured endpoints are sniffed once and cached; `reasoning_effort` is already first-class from `F87`), and refuse a knob the endpoint does not support or whose response servo discards (`logprobs`, `modalities`, `audio`, `web_search_options`) instead of sending it and ignoring the answer.
    - [ ] **S425** — Emit `developer` in place of `system` where a provider/model `capabilities` declaration says so, carry the per-message `name`, and encode audio parts where capabilities declare support (configured declarations authoritative; unconfigured endpoints sniffed once and cached). Image and PDF encoding and the `capabilities.parts` declaration shipped with `F14`.
    - [ ] **S426** — Honor `retry-after-ms` and the HTTP-date form of `Retry-After`, so a paced wait is the endpoint's number rather than backoff.
  - [ ] **F94 — Session preferences** (M8) (P3) (after `S40`, `F87`, `F92`)
    - [ ] **S301** — Set and read delivery mode per session, and show the effective values as read-only in the surface when they come from config, including `providers.<name>.models.<id>.default_reasoning_effort` (reasoning level switching itself ships with `F87`; there is no top-level `reasoning` root; flags and slash commands override per session).
    - [ ] **S302** — Report which session values changed and when they take effect.
  - [ ] **F26 — Interactive inspection and controls** (M10) (P3)
    - [ ] **S71** — Show the rendered prompt and sizes through `/system-prompt` (after `F21`).
    - [ ] **S72** — Show background job state in the surface (after `F33`).
    - [x] **S73** — Show the action and accept or cancel a scoped approval (after `F36`).
    - [ ] **S74** — Expose session cost and limits with `/cost`, including the cache hit rate and the discounted cost of the cache reads and writes `S349` records (after `F12` and `S468`).
    - [x] **S228** — `/reload` rerenders the prompt for this session on demand and reports a refresh failure (after `S131`).
    - [ ] **S229** — Attach an image from the TUI and show what will be submitted with the next turn (after `F14`).
    - [ ] **S330** — `/usage` shows the current session's totals and toggles to the aggregate (`S328`), naming the scope in view (after `F12`).
    - [ ] **S331** — `/inspect` opens a session view listing every committed message at a glance with its role, token size, source event, and the commands it ran. Any message drills down to its raw stored JSON, verbatim and untruncated, and a missing record is reported rather than rendered empty (after `F22`).
    - [ ] **S332** — From `/inspect`, select messages to drop, summarize, or pin through the existing context edits (after `F10`), and preview the resulting prompt size before applying; the view states that pruning changes the model view, not the stored log.
    - [ ] **S333** — Keep originals intact: pruning changes only the model view, survives replay identically, and is refused when it would remove an event the current turn depends on.
  - [x] **F28 — Editing ergonomics** (M10) (P3) ([input](../plugins/tui/src/input.rs), [completion](../plugins/tui/src/menu.rs), [files](../plugins/tui/src/files.rs), [mentions](../plugins/tui/src/mention.rs), [editor](../plugins/tui/src/editor.rs), [clipboard](../plugins/tui/src/clipboard.rs), [`!` in the core](../core/src/session/person_shell.rs), [ADR-0030](adr/0030-person-run-shell-commands.md), [E2E](../testing/e2e/tests/tui.rs))
    - [x] **S77** — Add explicit file mentions that respect workspace access. A typed `@` that begins a word opens the completion list on the session workspace's files (`S295`), and what a sent mention reads is bounded by the same workspace (`S293`). The workspace is read on a background thread when the first mention opens and again when that read is 5 seconds old; it honours `.gitignore`, even outside a git repository, leaves out hidden entries and symlinks, keeps at most 20,000 entries (a sorted walk, so the cut is the same every time), and offers at most 100 rows, ranked by whether the path or the file name begins with, or the name or path contains, the query, shallower first. Command names already complete as they are typed (`S385`).
    - [x] **S78** — Handle paste distinctly from typing. A paste is remembered as pasted bytes: `CR` and `CRLF` become `LF`, a paste over 10 lines or 1,000 characters is held behind one dim `[Pasted N lines]` (or `[Pasted N characters]`) placeholder that moves and deletes as a single character and is expanded where the line is sent, and pasted bytes never make a line a `/` or `!` command, open the completion list, or count as an `@` mention. History recall and completed lines are plain typed text, and a draft walked away from through the history comes back whole. A paste while the approval box is up is dropped. The alternate inline viewport is not adopted (decided in [surfaces](tech/surfaces.md#evaluated-and-not-adopted)): the transcript folds blocks, holds still under a fast stream, expands with `Ctrl+O`, and rewrites rows (the approval box, the readout clock) that an inline viewport would have pushed into the terminal's scrollback and could not take back, and `/copy` and `/resume` cover what scrollback was wanted for; it can be reopened as print-on-exit if it is wanted.
    - [x] **S79** — Evaluate tabs and mouse controls separately; neither is part of the interactive baseline. Tabs are not adopted (decided in [surfaces](tech/surfaces.md#evaluated-and-not-adopted)): one process runs one session ([ADR-0005](adr/0005-process-per-session.md)), and `/new`, `/resume`, `/fork` and the terminal's own tabs cover the need. The mouse keeps the one job it has (the wheel scrolls the transcript, `S405`) and gains no click or drag action: capturing it already costs the terminal's own text selection (Shift-drag or Option-drag restores it in most terminals), and `/copy` covers copying.
    - [x] **S230** — `/copy [n]` copies the last reply of the newest turn that said something to the clipboard, as the Markdown the model wrote, with terminal escapes, control characters other than line breaks and tabs, and bidirectional override characters left out as the screen already leaves them out; `n` counts back, so `/copy 2` is the reply before. Over `ssh` (`SSH_CONNECTION` or `SSH_TTY` set) the terminal is asked with an OSC 52 escape; otherwise it pipes to `pbcopy` on macOS, `wl-copy` when `WAYLAND_DISPLAY` is set, or `xclip -selection clipboard` when `DISPLAY` is set, whichever is installed first, and asks the terminal when none is. A tool that fails is an error reporting its exit status and, when it printed one, the first line of its error output, with a 5 second limit and no fallback to OSC 52; success names the tool and ends with how many control characters were left out when any were, and an OSC 52 copy says the terminal was asked and nothing confirms it. A bad number, no reply yet, or fewer replies than asked for are errors, and an OSC 52 payload over 100,000 base64 bytes is refused.
    - [x] **S231** — `/clear` is an alias of `/new`, so it starts a fresh session in the directory and clears the screen without deleting anything: the session it leaves is kept, and when it committed anything (a command the person ran counts, not only a turn) the new screen says `The previous session is <id>; /resume <id> opens it again.`
    - [x] **S293** — `@path` is read by the surface when the line is sent (not by a hook, so model-written text and `servo run` are never read). The path is resolved against the session's directory, symlinks are followed and the result must stay inside the canonical workspace and outside the sandbox's protected paths, and it must be a regular UTF-8 text file with no NUL in its first 8 KiB, at most 256 KiB, and at most 1 MiB for the whole line; `@"quoted path"` names a path with spaces, a trailing `.,;:!?)]}'"` is dropped when the whole word does not resolve, and each file is read once, in the order first named. The file is opened once without following a link at its end or waiting on a pipe, its type and size are asked of what was opened, and afterwards the path must still lead to the same file inside the workspace, so a process that can write in the workspace cannot swap it for a link to a credential between the check and the read; a name holding `"`, `<`, `>` or a line break is refused. The text sent is the line as typed followed by `\n\n<file path="rel/path">\n…\n</file>` per file, with `</file>` and `<file path=` escaped inside a body in any letter case and the host redaction pass applied like any user message. A mention that cannot be read is sent as the words typed and a warning under that line, kept with it until its turn starts, says why (no such file, outside the workspace, protected by the sandbox, a directory, not a text file, too large, over the line's total, changed while it was read, or a name a mention cannot carry); history, the docks and the transcript turn show the typed words, and the transcript adds one dim `File · <path>, N lines` row per file, live and on resume.
    - [x] **S294** — A typed `!` at the start of a line runs the rest through the session's executor for the person, outside any turn and without a model request, by `SessionHandle::run_shell` ([ADR-0030](adr/0030-person-run-shell-commands.md)). A leading space or a pasted `!` makes the line the model's; a bare `!` is an error with a hint; while a turn runs the line stays in the field with a warning; and a line with a pasted block held behind a placeholder comes back with the block written out in full and runs on the next `Enter`, so what runs is what was read. It is drawn as the command block the model's commands use, headed by the command itself, with its output shown and never folded into a condensed summary, and `Ctrl+C` stops it; the status row teaches `Enter Run` while the line starts with a typed `!`. Its start and end are committed (`shell.started`, `shell.finished`, with the output between them transient) and the model reads it with its next request as a user message.
    - [x] **S295** — Complete file mentions, slash commands and skills from one popup, and state which sources feed it. The list reads the token at the cursor: a line starting with `/` names a command or skill and its top edge says `Commands and skills`, and a typed `@` that begins a word anywhere else names a file and says `Files`. File rows read `@path`, cut from the middle when long, with the typed part bold; Up and Down move, `Tab` or `Enter` take the row, and `Esc` closes it until the line changes. Taking a directory goes on into it, taking a file ends the mention with a space (quoted when the path has whitespace), a file spelled in full closes the list so `Enter` sends, and a line starting with `/` or `!` is never offered files. While the workspace is being read the empty list says `reading the workspace`, and with no match it says `no file matches`.
    - [x] **S327** — Compose or amend a long prompt in `$VISUAL` or `$EDITOR`. `Ctrl+E`, between turns only, writes the draft (placeholders expanded) to a private (`0600`) temporary file, hands the terminal over, runs the editor (`$VISUAL` else `$EDITOR`, empty counts as unset) through `sh`, takes the terminal back and redraws in full, and replaces the line with what the file holds, less one trailing line break. An editor that exits nonzero leaves the line as it was and says so, and no editor is an error with a hint. `Ctrl+E` no longer moves to the end of the line (`End` still does).
  - [x] **F27 — Themes** (M14) (P4) ([ADR-0033](adr/0033-themes.md), [palette](../sdk/src/palette.rs), [built-in themes](../sdk/src/palette/themes.rs), [loader](../core/src/config/theme.rs), [command](../plugins/tui/src/commands.rs))
    - [x] **S75** — Select a built-in theme (`dark`, `light`, `dark-high-contrast`, `light-high-contrast`, `ansi`) that supplies the terminal UI's roles, the page it may paint, and the syntax highlighting's tones, with a fixed 16-slot floor for both.
    - [x] **S76** — Load custom user themes from `~/.servo/themes/<theme_name>.json` (`$SERVO_HOME/themes/` when set), selected by the top-level `theme` stem: each file extends a built-in and replaces only the page, roles, and code tones it names.
    - [x] **S353** — `/theme [name]` switches live and persists the top-level `theme` selector to user config, and refuses an unknown name instead of falling back to a default; with no name it opens a picker that previews each theme as the cursor moves. The selector is the stem of `~/.servo/themes/<theme_name>.json` (`$SERVO_HOME/themes/` when set), never an arbitrary path. `servo config set theme <value>` is the CLI path.
  - [ ] **F116 — Plan mode (proposed)** (M14) (P4) (after `F37`)
    - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
  - [ ] **F115 — Diff review (proposed)** (M14) (P4) (after `F37`)
    - [ ] **S80** — Preview the workspace diff without writing it.
    - [ ] **S296** — Review the pending diff file by file with accept, reject, and an explicit indication of what stays uncommitted; a base phase, not an inline editor.
  - [ ] **F93 — Keybindings** (M14) (P4) ([keymap](../plugins/tui/src/keymap.rs), [loader and writer](../plugins/tui/src/keymap_file.rs), [screen](../plugins/tui/src/keybinds.rs), [docs](../docs/content/latest/reference/keybinds.mdx))
    - [x] **S412** — `/keybinds [filter]` opens a screen between the title and the status row that lists every binding the surface has, in the status row's order: the keys that run each action, the context they work in (`prompt`, `transcript`, `completion`, `picker`, `approval`), the action, and `Fixed` on the ones that cannot move. Typing narrows the list to the rows that hold every word typed in a key (as `Ctrl+B` or `ctrl+b`), the context, the action id, or the label, and the optional argument starts it narrowed. Enter on a row waits for the next key and gives the action that key alone, replacing the keys it had; a key the file loader would refuse is refused with its reason, and a key another action of the same conflict set already runs is named with that action and asked about (Enter moves it, Esc keeps it) instead of being swapped. Ctrl+R puts a row back on its default keys and drops its entry, and refuses while another action holds one of them. Every change is written at once to `~/.servo/keybinds.json` (`$SERVO_HOME/keybinds.json` when set) through a JSONC edit that keeps comments, other entries, their order, and a byte-order mark, leaving an entry only for an action off its defaults; a file that is not valid JSONC is left untouched and the screen says why. The file is read back through the loader, and the keys the surface answers and the status-row hints change on the next keypress with no restart; the file is otherwise still read once at startup. Only the terminal surface has the screen: it intercepts the command by name, and `FrontendServices` is unchanged. ([spec](tech/surfaces.md#tui-keymap))
    - [x] **S299** — Load user keybinding overrides from `~/.servo/keybinds.json` (`$SERVO_HOME/keybinds.json` when set) once at startup, before the startup question, for the actions the surface answers in five contexts: `prompt`, `transcript`, `completion`, `picker`, and `approval`. An entry replaces an action's keys and `[]` leaves it with none; what the file does not name keeps its defaults. The keys that interrupt, cancel, close, choose, and deny are fixed, `Esc` and `Ctrl+C` belong to no other action, and a plain character cannot be bound where a line is typed. A syntax error, an unknown or fixed name, an unusable key, or a conflict is a startup warning naming both sides and never stops the surface. The status-row hints and the picker's key line are read from the live keymap, so they follow a moved key. There is no keybinds config key or project keybind file. ([spec](tech/surfaces.md#tui-keymap))
    - [ ] **S300** — Offer a modal editing mode much later, after keybinding overrides are stable.
  - [ ] **F30 — Read-only terminal viewing (proposed)** (M17) (P5) (after `F70`)
    - [ ] **S83** — View a locked session without opening a second writer or permitting input to its turn loop.
- [ ] **E4 — Execution Engine**
  - [x] **F31 — Local bash execution** (M1) ([shell](../core/src/shell.rs), [executor](../core/src/exec/none.rs))
    - [x] **S84** — Run fresh bash with closed stdin and the requested directory, without persisting its environment or working directory.
    - [x] **S85** — Clamp timeouts, stop the process group on timeout or interrupt, and report the outcome.
    - [x] **S86** — Stream bounded output; preserve head and tail or a binary marker, name the saved output, and report a capture failure.
    - [x] **S87** — Strip configured secrets from the command environment and identify the unsandboxed executor honestly.
    - [x] **S437** — Name a spilled output `bash-<n>.txt` in the session's `outputs/` directory, numbered from one and continuing after the highest number on disk, so a resume adds files instead of overwriting them.
    - [x] **S438** — Export `SESSION` as the session's directory for every command and name a truncated result's spill through it (`$SESSION/outputs/bash-1.txt`). It is injected after the strip list, so `bash.env_strip` cannot remove it.
    - [x] **S431** — Require `command` and `description` in the schema. A call that omits either, or sends a blank `description`, is refused as a tool result before it runs, so the model is asked again and the transcript shows no row. A call still being written is headlined with the model's own description, never the tool's name.
    - [x] **S432** — Give the model a command's output as text: `ESC [ … m` colours, `ESC ] …` strings, cursor moves, and control characters are stripped from the inline result, while `output_bytes`, `output_lines`, and a spilled file keep what the command wrote. The surface still draws the command's own colour inside the block's `DIM`.
  - [x] **F32 — Orphaned process recovery** (M1) ([ADR-0008](adr/0008-reconcile-an-orphaned-command.md), [ADR-0009](adr/0009-record-a-reaped-command-in-the-log.md), [crash scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S88** — Guard the process group on spawn and reconcile it on resume before reading config, task input, or history.
    - [x] **S89** — Stop verified groups, report uncertain outcomes instead of signalling unverified processes, and carry verdicts through a later interrupted resume.
    - [x] **S90** — Record `command.reaped` and tell the resumed model whether the interrupted call should be checked before repeating it.
  - [x] **F35 — macOS containment** (M3) (after `S129`) ([ADR-0015](adr/0015-macos-containment-policy-and-egress.md), [executor](../plugins/sandbox/src/lib.rs))
    - [x] **S98** — Default to a pluggable macOS executor with workspace, temp, and session writes and network off.
    - [x] **S99** — Enforce protected paths and the documented dispatcher socket boundary.
    - [x] **S100** — Verify the command path uses the selected executor. The job path is verified by `S455` and named persistent shells by `S97`, each when its feature ships.
    - [x] **S101** — Make hosted plugin operations' separate trust boundary visible; do not imply they are automatically sandboxed.
    - [x] **S303** — Enforce a per-project network allowlist (hostnames and ports) in the macOS executor and record each denied connection by host and port without logging payloads.
    - [x] **S304** — `servo sandbox status [--json]` reports the selected executor, whether network is off, allowlisted, or open, the allowlist entries, and the protected paths in force.
    - [x] **S354** — `/sandbox` shows the same posture for the running session: live executor, network mode, allowlist, protected paths, and how many escalations were granted this session, whose extent `/permissions` lists (`S370`). It is read-only by design; a change goes through `/config` or the approval prompt (`F36`), so no slash command can widen a sandbox in one keystroke.
  - [x] **F36 — Sandbox escalation and approvals** (M3) (after `F35`) ([ADR-0018](adr/0018-sandbox-escalation-in-the-tool-path.md), [tool path](../core/src/session/escalation.rs), [executor](../plugins/sandbox/src/grant.rs))
    - [x] **S102** — Request a one-command escalation after a detected denial. Record `approval.requested` followed by `approval.resolved` with `allow_once`, `allow_unsandboxed`, or `deny`; refusal and cancellation do not run the command again.
    - [x] **S103** — `servo run --approve never|always` overrides the user-only `permissions.approval.headless` policy for the run. Default to `never`; don't wait on a prompt in a headless run.
    - [x] **S104** — Prove an approved rerun does not change the default executor or authorize subsequent commands.
    - [x] **S370** — `/permissions [ls]` shows the approval policy in force for the session and for headless runs, and every escalation granted this session with its extent. It narrows or inspects only: widening still needs the approval prompt (`S102`) or a config change, so one keystroke cannot grant standing access.
  - [x] **F37 — Project trust** (M3) (after `F17`)
    - [x] **S105** — Require an explicit trust decision before allowing a project to register external plugins or commands.
    - [x] **S106** — Keep trusted projects from overriding user-only credentials or weakening sandbox policy.
  - [ ] **F33 — Background jobs** (M6) (P2) (after `F31`, `F42`, `F45`)
    - [ ] **S91** — `job start [--name NAME] -- <command...>` runs through the selected executor in the caller's directory and returns a job ID immediately.
    - [ ] **S92** — `job list` reports ID, optional name, status, age, log size, and whether output was truncated.
    - [ ] **S93** — `job wait <id> [--timeout SECONDS]` waits for a job or a timeout and reports its resulting status.
    - [ ] **S232** — `job logs <id> [--tail LINES] [--from BYTE]` reads captured log output by tail or incrementally; cap stored output at `jobs.max_log_bytes`.
    - [ ] **S233** — `job kill <id>` stops the job's process group and reports the terminal state.
    - [ ] **S371** — `/jobs [list|logs <id>|kill <id>]` gives the owner the same window the model has, so a running job can be seen and stopped without asking the model; it reads the same records as `S92`/`S232` and never starts a job of its own.
    - [ ] **S234** — The session-end hook stops any still-running session-owned jobs before closing the session.
    - [ ] **S94** — Define and verify what resume does with orphaned jobs using the executor's guard/reconcile contract.
    - [ ] **S455** — Verify jobs run through the selected executor, including under macOS containment (split from `S100`).
  - [ ] **F38 — Broader command permissions (proposed)** (M9) (P3) (after `F36`, `F37`)
    - [ ] **S107** — Define ordered, command-centric `permissions.rules` as `{ command, decision: allow|ask|deny }` with no `tool` field because `bash` is the only model-facing tool; first match wins, provenance is shown, `/permissions` says which first-match entry decided and from which config source, and rules never widen sandbox containment.
    - [ ] **S108** — Define scope, revocation, and headless behavior; keep approvals distinct from containment.
  - [ ] **F34 — Named persistent shells** (M10) (P3) (after `F31`)
    - [ ] **S95** — Retain cwd and environment across calls addressed to a named shell.
    - [ ] **S96** — Enforce the per-session shell limit and make loss of state explicit after a timeout reset.
    - [ ] **S97** — Close named shells with the session and verify their executor and recovery behavior.
    - [ ] **S444** — Record named persistent-shell latency against the documented target.
  - [ ] **F39 — Linux containment** (M16) (P4) (after `F31`, `S129`)
    - [ ] **S109** — Select a supported Linux backend based on kernel support and implement the approved workspace policy.
    - [ ] **S110** — Verify policy, interrupt, and resume on supported Linux systems.
  - [ ] **F40 — Container execution** (M16) (P4) (after `F31`, `S129`)
    - [ ] **S111** — Keep the loop on the host and run bash in a container through the executor contract.
    - [ ] **S112** — Verify workspace/socket boundaries, bounded cancellation, and orphan handling per backend.
  - [ ] **F41 — Native Windows runtime** (M16) (P5)
    - [ ] **S113** — Define platform equivalents for process control, locks, and hosted command transport.
    - [ ] **S114** — Verify fresh sessions, interrupt, and resume without relying on Unix-only primitives.
- [ ] **E5 — Plugin Runtime**
  - [x] **F42 — Compiled plugin registry** (M1) ([host](../core/src/plugins.rs), [composition](../cli/src/plugins.rs))
    - [x] **S115** — Register a static plugin set, validate manifests and plugin IDs, and freeze contributions before sessions start.
    - [x] **S116** — Disable optional plugins through user config while refusing to disable required capabilities.
    - [x] **S117** — Demonstrate a fixture adding a command without core changes; refuse duplicate and reserved names.
    - [x] **S235** — Fixture-only `hello <name>` prints the greeting and echoes piped bytes; expose help through the normal dispatcher.
    - [x] **S236** — Fixture-only `delegate <task>` spawns a child with scoped commands, runs the task, and prints the child's answer.
  - [x] **F43 — Progressive command disclosure** (M1) ([prompt builder](../core/src/prompt.rs), [fixture](../testing/fixture-plugin))
    - [x] **S118** — Build a short base prompt and one summary line per hosted command, with no tool help embedded in the prompt.
    - [x] **S119** — Answer `<command> --help` and `<command> -h` on demand without invoking the command handler; tag, order, and size prompt contributions.
    - [x] **S120** — Warn on oversized summaries or the prompt warn limit without blocking the session.
  - [x] **F44 — Hosted command dispatcher** (M1) ([dispatcher](../core/src/dispatch.rs), [shim](../cli/src/shim.rs))
    - [x] **S121** — A PATH shim calls `command.invoke` on the Unix socket with the session token, command name, arguments, cwd, and allowed environment.
    - [x] **S122** — Bound stdin and output backpressure; emit `command.output` notifications for stdout/stderr and return the invocation exit status.
    - [x] **S123** — Record `command.invoked`/`command.finished`; cancel a disconnected shim and drain commands on shutdown.
  - [x] **F45 — Plugin hooks** (M1) ([hook tests](../testing/testkit/tests/hooks.rs))
    - [x] **S124** — Run ordered hooks at the declared lifecycle points with isolated per-plugin session state.
    - [x] **S125** — Honor allowed rewrite, stop, and veto outcomes and report the reason to the model where relevant.
    - [x] **S126** — Disable a faulting plugin's hooks for the session and report the fault once.
  - [x] **F46 — Frontend and slash registrations** (M1) ([SDK contracts](../sdk/src/frontend.rs), [plugin composition](../cli/src/plugins.rs))
    - [x] **S127** — Register frontends and slash commands without linking the TUI into core.
    - [x] **S128** — Validate frontend IDs, slash names, and aliases and route contributions to the enabled surface.
    - [x] **S237** — Fixture-only `/fixture-thing [args]` prints a marker and any arguments in the TUI, with no model turn, only in the unpublished E2E `servo-fixture` binary.
  - [x] **F47 — Additional registration and reload** (M3) (P1)
    - [x] **S129** — Implement `Registry::provider`, `Registry::executor`, and `Registry::context_policy`; select the registered provider and executor by configuration and define context-policy selection without making the loop swappable. Context-policy selection stays internal with no `context.policy` config key. Executor factory registration and `sandbox.mode` selection landed with `F35`; provider and context-policy registration, post-load validation, and reload selection landed here.
    - [x] **S130** — Register an external executable on the command path and pass additional environment only through its allowlist.
    - [x] **S131** — Provide the explicit prompt refresh used by `/reload`, rebuilding contributions for the session without rebuilding on every turn.
    - [x] **S355** — `servo plugin enable <name>` and `servo plugin disable <name>` write `<id>.disabled` in user config, change enablement, and report the resulting contributions, refusing a name this build does not have. Without them `servo plugin ls` can report a state nothing can change.
    - [x] **S356** — `/plugin [ls|enable|disable]` performs the same operations in the surface, names whether the change applies now, after `/reload`, or to the next session, and refuses to disable a plugin the running session depends on without saying what that costs.
  - [x] **F48 — Context files** (M4) (P2) ([plugin](../plugins/context-files/src/lib.rs), [E2E](../testing/e2e/scenarios/context-files.yaml), [resume](../testing/e2e/scenarios/context-files-resume.yaml), [disabled](../testing/e2e/scenarios/context-files-disabled.yaml), [docs](../docs/content/latest/reference/built-in-plugins/context-files.mdx))
    - [x] **S132** — Provide a removable `context_files` plugin (top-level `context_files` config entry) that loads root context files (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `CONTEXT.md`, and `.github/copilot-instructions.md` by default, configured by `context_files.files`) and indicates that nested context files exist without preloading them. Each file is shown up to `context_files.max_context_read_tokens` (default 1500, estimated as bytes divided by 4) and `context_files.max_context_read_lines` (default 300), whichever is reached first, with a footer naming the file when it is cut. Context files load even when project trust is declined with `no_config`, because trust gates config, not repository content the model can already read.
    - [x] **S441** — When `context_files.read_nested` is enabled, load matching context files from subdirectories only as the bash tool touches those directories, never at startup. Which bash paths a command touches is read from the command text as a shell would read it (quoting, `cd` and subshells, `-C dir` flags, redirections, heredocs, globs, `$PWD`), and which files were already shown is rebuilt from the session transcript each turn, so a resumed session does not attach a file twice and an output dropped from context lets its file attach again.
    - [x] **S442** — Support Copilot-style `*.instructions.md` files with `applyTo:` frontmatter under `context_files.instruction_files` (`enabled`, `directories`), applying matching instructions only in their applicable scope.
    - [x] **S469** — Support Cursor-style `*.mdc` rule files under `context_files.rule_files` (`enabled`, `directories`) in the four modes of the [Grok rules format](https://docs.grok.com/build/agents-window/rules): always (`alwaysApply: true`), glob (`globs`), described (`description`, listed in the prompt index for the model to read on demand), and manual (no applicable frontmatter, listed by path only).
  - [x] **F49 — Skills** (M4) ([plugin](../plugins/skills), [command](../plugins/skills/src/command.rs), [ADR-0024](adr/0024-publish-the-skills-plugin.md))
    - [x] **S133** — `skill load <name>` prints the skill's body (its first 200 lines, and where the rest is when it is cut), then `Full skill path:` and the `Other skill files:` it carries; an unknown name exits 1 pointing at `skill ls`.
    - [x] **S240** — Discover skills by their frontmatter `name` and `description` per the [Agent Skills specification](https://agentskills.io/specification), checked strictly, without embedding the bodies in the prompt: a `skills.index` block of one `- name: description` line each follows the command index, and the `skill` command is installed only when a skill exists.
    - [x] **S305** — Search configurable global (`skills.global_dirs`) and project (`skills.project_dirs`) directories, by default the `skills/` directory under `.servo`, `.agents`, `.claude`, `.pi`, `.codex`, `.gemini`, `.github`, `.copilot`, and `.cursor` in the user's home (Servo's under `SERVO_HOME`) and in the project root. The project wins a name over the user's, then list order; the same directory reached twice is one skill; a shadowed or invalid skill is reported by `skill ls` and a startup warning rather than silently picked. Project directories are read only for a trusted project. Agent definitions move to `S458`.
    - [x] **S463** — `servo skill [ls] [--json]` lists the skills a session in this directory could load and what was left out, and `servo skill load <name>` prints what the model would be given, both over the same catalog as the model's `skill` command.
    - [x] **S460** — Each skill is also `/<name>` in the surface, a `Skill` kind of command that `/help` lists in a table of its own and the command list marks `[Skill]`: it sends what `skill load` prints, then `ARGUMENTS: <args>` when given, as the next turn. It yields to any other plugin's command of that name, and a skill whose name is not a slash spelling stays loadable by the model.
    - [x] **S459** — Honor three optional frontmatter fields Claude Code skills use: `argument-hint` is what `/help` shows after `/<name>` and the only usage a skill has (plain text, however it is written, kept to 80 characters and cut to 30 in `/help`); `disable-model-invocation: true` leaves the skill out of the prompt block, the model's `skill ls`, and its `skill load`, which is refused with a pointer to `/<name>`, while a person still runs it; `user-invocable: false` registers no slash command while the model still loads it. A value that is not true or false skips the skill and names the field, and `servo skill` shows every skill, who may invoke it, and the hint. The `skill` command and the prompt block exist only when the model has a skill to load.
  - [x] **F50 — MCP client** (M4) (P2) (after `F37`) ([plugin](../plugins/mcp/src/lib.rs), [tech spec](tech/mcp.md), [ADR-0025](adr/0025-mcp-client.md), [E2E](../testing/e2e/scenarios/mcp-tools.yaml))
    - [x] **S134** — `mcp-<server>` and `mcp-<server> --help` list tools for that server. Add one command per server, not one model tool per capability.
    - [x] **S135** — `mcp-<server> <tool> --help` prints that tool's description and input schema.
    - [x] **S136** — `mcp-<server> <tool> --json '<object>'`, `--json -` for stdin, and `--<property> <value>` for supported scalar properties invoke the tool.
    - [x] **S241** — Print text results as text, other content blocks as compact JSON with binary payloads elided, and structured results as JSON when no text was printed; report MCP errors with exit code `1` and usage errors with `2`.
    - [x] **S306** — Connect to remote servers over Streamable HTTP and legacy SSE as well as stdio, reconnect with bounded retries, and surface a server that will not start. Servers run on the host, outside the sandbox, so configuration and project trust are the boundary ([ADR-0025](adr/0025-mcp-client.md)).
    - [x] **S307** — `servo mcp [ls|tools|add|rm|login|approve]` configures top-level `mcp` entries per scope (user, and project only after `F37` trust: `add --scope project` writes only a trusted project's `.servo.json`), shows which configuration supplied each server, and stores OAuth credentials in the secrets plugin (`F13`) under the secret `mcp/<server>`. `approve` records an exact-definition approval for one project server (approving is refused outside trusted current content, and definitions cannot reference the reserved `mcp/` secret namespace); strings without that approval are not loaded or started, and any definition change invalidates it. `add`, `rm`, `login`, and `approve` are refused under `SERVO_BASH`.
    - [x] **S308** — Apply a stated precedence when the same server name is defined at more than one scope, report the loser rather than merging, and refuse project-scope server definitions until `F37` trust is granted.
    - [x] **S357** — `/mcp [ls|tools|add|rm|login]` gives the surface the same operations as `servo mcp`: servers with their scope provenance, a server's tools, and login state. A server that would not start, including an unapproved project server (`needs approval`), is reported where it is listed, not only when called; there is no `/mcp approve`, and tools or login on an unapproved server give the terminal-only `servo mcp approve` hint. `add` and `rm` say the change applies after `/reload`.
    - [x] **S465** — Add the four additive SDK seams the `mcp` plugin needs: `Command::help` for help computed when asked, `PluginConfig::layers()` for each config file's own settings, `Registry::secrets()` for the build's secret store once registration ends, and `SessionManager::edit_plugin_setting` with core's `edit_plugin_setting` for writing a plugin's settings to user config or a trusted project's `.servo.json`. See [ADR-0025](adr/0025-mcp-client.md).
    - [x] **S466** — Write-protect every `.servo.json` under the working directory and from the project root down to it in the `macos` executor, so a sandboxed command cannot ordinarily plant an MCP server in a trusted project; a command that renames a tree in from outside the workspace is a documented limit, shared with the `.git` protections. See [ADR-0025](adr/0025-mcp-client.md) and [ADR-0015](adr/0015-macos-containment-policy-and-egress.md).
    - [x] **S467** — Publish `servo-agent-plugin-mcp` after its dependencies in the manifest-derived release order at the next release; it shipped in `0.7.0`. See [ADR-0026](adr/0026-publish-the-mcp-plugin.md).
  - [ ] **F99 — Project instruction bootstrap** (M4) (P3) (after `F48`) — slash only: the draft needs a reviewer, so there is no CLI twin.
    - [ ] **S334** — `/init` scans the workspace for build, test, and lint entrypoints plus existing instruction files, and proposes an `AGENTS.md` draft for review before anything is written.
    - [ ] **S335** — `/init` in a workspace with an existing `AGENTS.md` proposes a merge rather than a replacement, showing each added or changed section before it is written.
    - [ ] **S336** — Report which files each inferred instruction came from, and refuse to clobber a section it did not author.
  - [ ] **F52 — Checkpoints and undo** (M6) (P2) ([ADR-0034](adr/0034-checkpoints-plugin.md), [plugin](../plugins/checkpoints/src/lib.rs), [E2E](../testing/e2e/tests/tui.rs), `undo_restores_the_files_a_turn_changed_and_names_what_it_restored`)
    - [x] **S139** — Use `ToolAfter` to snapshot changed workspaces into a shadow Git repository owned by the session. A bash call that changed the checkout is one restore point, and so is a change made between calls (a `ToolBefore` snapshot before each call) and each undo; at most `checkpoints.max_history` (default 50, 1 to 1000) are kept, the oldest dropped and their content pruned at session end; `checkpoints.exclude` names gitignore-style patterns a checkpoint skips. A checkout is required: anywhere else the plugin warns once and stays off. ([hooks.rs](../plugins/checkpoints/src/hooks.rs), [shadow.rs](../plugins/checkpoints/src/shadow.rs), [settings.rs](../plugins/checkpoints/src/settings.rs))
    - [x] **S140** — Restore a chosen checkpoint through `/undo` and name what was restored. `/undo` is a slash command with no CLI verb, refused while a turn runs. It lists the restore points newest first in a picker and puts the chosen one's before-state back, printing what was changed back, re-created, and removed. An undo is itself a restore point, so it can be undone, and the next message the person sends carries a short note so the model's view matches the disk. ([undo.rs](../plugins/checkpoints/src/undo.rs))
    - [x] **S141** — Keep checkpoints separate from user Git history and define handling of changed or missing files. The shadow repository sits in the session's plugin state directory, runs with no checkout or global git config, and never writes the checkout's refs, index, `HEAD`, or config; ignored files are never captured or touched; a file deleted after a checkpoint is re-created, one created since is removed, and changes made outside any checkpoint are recorded first and named; a restore whose objects are gone, or that fails part way, leaves the checkout as it was. The full table is in the [plugin system spec](tech/plugin-system.md#checkpoints-plugin). ([shadow.rs](../plugins/checkpoints/src/shadow.rs))
    - [x] **S475** — Give plugins a per-session state directory, `<session>/plugins/<plugin id>/`: the `PLUGIN_STATE_DIR` constant, `SessionHandle::dir` and `plugin_dir`, and `SessionCtx::plugin_dir`, set once per session by the host on the hook chain, with a child's handle naming the child's own directory. The `macos` executor write-denies `<session>/plugins/`, so a sandboxed command cannot rewrite what a plugin later trusts. The state is not copied to a fork. Two more additive seams ride with it: `SessionCtx::redact` (and `SessionState::set_redactor`), which scrubs text a hook keeps through the session's redaction boundary, and `SessionHandle::hooks_active`, which says whether every hook a plugin registered is still active (false when the plugin is off or any fail-open hook was switched off by a fault). See [ADR-0034](adr/0034-checkpoints-plugin.md). ([session.rs](../sdk/src/session.rs), [hooks.rs](../sdk/src/hooks.rs), [lib.rs](../plugins/sandbox/src/lib.rs))
    - [ ] **S476** — Publish `servo-agent-plugin-checkpoints` at the next release in the manifest-derived order; no script or skill list is edited because `publish = true` already places it. It is the only open slice of `F52`. See [ADR-0034](adr/0034-checkpoints-plugin.md).
  - [ ] **F54 — Subagent command** (M7) (P2) (after `F5`, `F6`)
    - [ ] **S146** — Provide an `agent` plugin command that delegates a bounded task through the existing in-process child session API with a model, context, and commands no broader than the parent's grant; it adds no new `servo run` path or loop. Review argument spelling before implementation. A child's prompt drops the prompt blocks of a plugin whose commands the child does not host, so a child without `skill` is not told about skills ([ADR-0024](adr/0024-publish-the-skills-plugin.md)).
    - [ ] **S147** — Return the child's answer and account for cancellation and failure.
    - [ ] **S464** — Load agent definitions from both `~/.servo/` and `~/.agents/`, with the same name resolving by a stated precedence and a conflict reported rather than silently picked, as `S305` does for skills.
  - [x] **F55 — Ephemeral side questions** (M7) (after `F5`) ([ADR-0032](adr/0032-btw-plugin-and-ephemeral-forks.md), [plugin](../plugins/btw/src/lib.rs), [fork](../core/src/fork.rs), [box](../plugins/tui/src/aside.rs), [E2E](../testing/e2e/tests/tui.rs), `a_side_question_is_answered_in_a_box_and_leaves_no_trace`)
    - [x] **S148** — Seed `/btw` from committed context through an in-memory fork that keeps the session's tool schema, so the provider's cache covers the transcript, and refuses every call the model makes, so no command runs, with no persistent fork log.
    - [x] **S149** — Show the side reply in a box over the conversation that closes with a key, and discard it: nothing reaches the parent transcript or log, and the turn behind the box keeps running.
    - [x] **S473** — Add the three additive SDK seams side questions need: `SessionHandle::ephemeral_fork` (an in-memory copy of a session that refuses every call, ended when its last handle drops), `FrontendServices::aside` (an answer shown apart from the conversation, the surface owning the future), and `SlashCommand::echoed` (whether the line that ran a command is shown). See [ADR-0032](adr/0032-btw-plugin-and-ephemeral-forks.md).
    - [ ] **S474** — Publish `servo-agent-plugin-btw` at the next release in the manifest-derived order; no script or skill list is edited because `publish = true` already places it. See [ADR-0032](adr/0032-btw-plugin-and-ephemeral-forks.md).
  - [ ] **F98 — Local model provider plugin (proposed)** (M8) (P3)
    - [ ] **S321** — Provide a local OpenAI-compatible provider through the existing provider contract, configured by base URL and model.
    - [ ] **S322** — Report a missing or unloadable model clearly and keep the provider removable.
  - [ ] **F51 — User hooks** (M9) (P3) (after `F37`, `F45`)
    - [ ] **S137** — Supply the documented event to a handler configured under `hooks.handlers` (event, handler type, and bounded `timeout_s`).
    - [ ] **S138** — Honor a permitted veto and report hook failures or timeouts without hiding them.
    - [ ] **S309** — Cover the full event set for `hooks.handlers` entries (event, handler type, bounded `timeout_s`): session start and end, before and after a tool call, turn end, prompt submit, pre-compaction, permission request, and notification; state which events can veto.
    - [ ] **S310** — Support an HTTP handler type alongside the script handler in `hooks.handlers`, with bounded `timeout_s`, no implicit credential forwarding, and a failure that never blocks the turn.
    - [ ] **S311** — Record `hook.completed` with its event and outcome, so a hook that silently did nothing is visible.
  - [ ] **F53 — External subprocess host** (M9) (P3) (after `F37`, `F81`)
    - [ ] **S142** — Send `initialize` with API version and config over JSON-RPC stdio; validate the external manifest and declared commands, prompts, hooks, and slash commands.
    - [ ] **S143** — Route command execution through `command.invoke` and stream `command.output` with bounded I/O.
    - [ ] **S144** — Keep provider, executor, and frontend implementations in-process.
    - [ ] **S145** — Send `shutdown` on teardown, report initialization timeouts and plugin exit, and fail affected invocations without taking down the session.
    - [ ] **S242** — Use `prompt.render` to request an external prompt contribution when composing the session prompt.
    - [ ] **S243** — Use `hook.call` to invoke a registered hook; validate its outcome and reject mutations not allowed at that point.
    - [ ] **S244** — Use `slash.run` to route a registered slash command and `ui.print` to receive its frontend output.
    - [ ] **S214** — Demonstrate a minimal Rust external plugin using the published contracts.
  - [ ] **F56 — Web search and fetch (proposed)** (M9) (P3) (after `F38`)
    - [ ] **S150** — Return a bounded set of search results with source URLs through an opt-in command.
    - [ ] **S151** — Make the network and credential boundary explicit; treat returned content as data, not instructions.
    - [ ] **S152** — Add bounded page retrieval separately from search.
  - [ ] **F96 — Prompt template plugin** (M9) (P3) (after `F45`, `F53`)
    - [ ] **S315** — Ship templates as a plugin; each template is a named prompt body discovered from `~/.servo/prompts/` and `~/.agents/prompts/`.
    - [ ] **S316** — Substitute declared arguments into a template and report a missing or extra argument instead of emitting a half-filled prompt.
    - [ ] **S317** — Make each template reachable as a slash command and a headless equivalent, and report which file supplied it.
  - [ ] **F85 — External plugin session operations** (M9) (P3) (after `F53`)
    - [ ] **S245** — Map `session.spawn_child` to the existing child API with a scoped handle; don't expose unrelated sessions.
    - [ ] **S246** — Add `session.fork` when the referenced fork behavior is available; enforce the invoking session's scope.
    - [ ] **S247** — Restrict `session.send`, `session.wait_idle`, `session.snapshot`, and `session.interrupt` to children the plugin created.
    - [ ] **S248** — Route `session.request_approval` through the normal approval mechanism without granting approval to the plugin (after `F36`).
  - [ ] **F97 — Named agent plugin** (M9) (P3) (after `F45`, `F54`)
    - [ ] **S318** — Read agent definitions that follow the cross-harness agent file standard from the user and project directories, so an existing configuration carries over without being rewritten.
    - [ ] **S319** — Give each agent its own instructions, model selection, and command grant no broader than the invocation's own; an unavailable model or command is refused, not downgraded silently.
    - [ ] **S320** — Select an agent for a run and a subagent delegation, and report which definition file was used.
  - [ ] **F58 — Dynamic workflows** (M13) (P3) (after `F5`, `F6`, `F36`)
    - [ ] **S156** — Run a configured sequence of standard sessions and record which work produced each result.
    - [ ] **S157** — Surface progress, failure, and cancellation without widening session permissions.
    - [ ] **S158** — Prove the workflow is removable and does not introduce a second agent loop.
  - [ ] **F59 — Auto-merge plugin** (M13) (P3) (after `F58`)
    - [ ] **S159** — Ship the PR review and merge workflow as a dedicated removable `auto-merge` plugin; expose review feedback, checks, and conflicts to a PR-scoped run.
    - [ ] **S160** — Let the owner review changes and stop the run.
    - [ ] **S161** — Gate merge on explicit authorization and record the outcome.
  - [ ] **F95 — GitHub issue and PR mentions** (M13) (P3) (after `F45`, `F59`)
    - [ ] **S312** — Make the GitHub integration a removable plugin, and state what the harness does without it.
    - [ ] **S313** — `#<number>` in the composer resolves to a repository issue or PR with its title and a bounded body; an inaccessible or ambiguous reference is reported and never guessed.
    - [ ] **S314** — Treat fetched issue and PR text as untrusted data: quote it into the turn and never let it authorize a command, approval, or merge.
  - [ ] **F57 — Language-server integration (proposed)** (M14) (P4) (after `F37`)
    - [ ] **S153** — Connect one supported language server to a trusted workspace.
    - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
    - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
- [ ] **E6 — Evaluation Harness**
  - [x] **F60 — Offline regression harness** (M1) ([testkit](../testing/testkit), [scenarios](../testing/e2e/scenarios), [task gate](../Taskfile.yml))
    - [x] **S162** — Drive sessions in-process with scripted model responses and fakes instead of a live provider.
    - [x] **S163** — Run the real binary against YAML scenarios and a mock HTTP/SSE endpoint, including kill-and-resume and hosted commands.
    - [x] **S164** — Exercise the terminal behind a PTY; snapshot key rendered views and the composed system prompt.
    - [x] **S165** — Include the offline suite in the local verification gate.
  - [ ] **F62 — Harbor benchmark and baseline (deferred)** (M2) ([harness](../evals/benchmark/README.md), after `F18`)
    - [x] **S169** — Install a musl build in each Harbor container and invoke `servo run --no-stream --json -`, parsing the usage and completion events and recording the exit status.
    - [x] **S170** — Commit the fixed stratified 10-task Terminal-Bench 2.0 subset in `evals/benchmark/tasks.txt` before recording the first baseline.
    - [x] **S171** — Price tokens with fixed rates; report per-task outcomes, tokens, cost, and wall time and their totals.
    - [x] **S172** — Distinguish infrastructure errors from failures and exclude them from the pass rate with a note.
    - [ ] **S173** — Record the first reproducible run with one frontier model. (Deferred until a frontier-model run is scheduled.)
    - [x] **S267** — Make `task evals:run` build Servo and run `task evals:bench`. Implement its scaffolded entry point, `python -m servo_bench run --tasks <file> --servo-bin <path> --model <model> --out <file>`.
  - [ ] **F63 — FreeHand parity (deferred)** (M2) (after `F62`)
    - [ ] **S174** — Compare the same tasks and model; reach at least FreeHand's pass rate at no more than 10% higher cost per task.
  - [ ] **F64 — Performance evidence** (M5) (P2) ([targets](tech/quality.md#performance-targets))
    - [x] **S175** — Record terminal frame timings when `SERVO_TUI_TRACE` names a file. `python3 scripts/tui-bench.py` measures idle startup, keypress-to-render, and RSS ([script](../scripts/tui-bench.py)).
    - [ ] **S176** — Wire the base-prompt budget into verification and check whether provider token calibration is needed to meet the documented estimate.
    - [ ] **S177** — Record fresh-shell and dispatcher latency against their targets as the paths become available.
    - [ ] **S178** — Measure large-session resume and large-store listing against their targets.
    - [ ] **S179** — Measure live delta-to-frame latency; report target results separately from instrumentation.
  - [ ] **F61 — Acceptance and transport coverage** (M15) (P4) (after `F65`)
    - [ ] **S166** — Map non-human acceptance criteria to offline cases as their features land.
    - [ ] **S167** — Add property coverage for tool-call/result pairing at arbitrary log cuts and deterministic encoding, beyond the existing examples.
    - [ ] **S168** — Drive a full session through the session RPC wire types over an in-process transport once the RPC contract is chosen, beyond individual wire round trips.
- [ ] **E7 — Desktop App**
  - [ ] **F65 — Session RPC service (proposed)** (M10) (P3) (after `F4`)
    - [ ] **S180** — Expose session operations to out-of-process clients over a wire-protocol RPC; the transport, framing, and wire format are chosen later, and no client depends on stdio.
    - [ ] **S181** — Negotiate the protocol version and report server version, plugins, and capabilities.
    - [ ] **S249** — Open a session in the requested workspace and return its ID.
    - [ ] **S250** — Open a stored session and return its ID and snapshot or an actionable refusal.
    - [ ] **S251** — Return session summaries filtered by workspace or across workspaces when requested.
    - [ ] **S252** — Queue input for a session and return its turn ID.
    - [ ] **S253** — Interrupt the active turn; an idle session is unchanged.
    - [ ] **S254** — Return the committed session view without altering it.
    - [ ] **S255** — Replay committed events from the requested cursor and emit live event notifications without double delivery.
    - [ ] **S256** — Apply an approval decision only to the named pending approval (after `F36`).
    - [ ] **S257** — Route a registered slash command and deliver its output as events, without sending the command as a model turn.
    - [ ] **S258** — Return the reconstructed body and verification status for the requested event (after `F22`).
    - [ ] **S259** — Return the workspace prompt, tool definitions, and per-contribution sizes.
    - [ ] **S260** — Verify every supported operation over the chosen RPC transport, including writer-lock denial and reattachment to the event stream after reconnect.
  - [ ] **F67 — Visual session inspector** (M14) (P4) (after `F22`, `F65`)
    - [ ] **S184** — View events, prompt/context, and stored requests and their verification status.
    - [ ] **S323** — Inspect a pending diff in depth: per-file hunks, syntax highlighting, and side-by-side or unified layout, with no editing. The rich surface is desktop and web; the TUI keeps the basic review from `S296`.
  - [ ] **F69 — Additional desktop inputs** (M14) (P4)
    - [ ] **S188** — Attach an image and inspect how it reaches the request (after `F14`).
    - [ ] **S189** — Transcribe voice into editable input without silently sending it.
  - [ ] **F66 — Shared desktop sessions** (M17) (P5) (after `F65`)
    - [ ] **S182** — Drive a `servo` process from Tauri without linking the TUI.
    - [ ] **S183** — Open CLI sessions from desktop and vice versa, while enforcing the existing writer lock.
  - [ ] **F68 — Extensions and canvases** (M17) (P5) (after `F66`)
    - [ ] **S185** — Design and document the extension/canvas contribution boundary.
    - [ ] **S186** — Open a canvas through that boundary and manage it independently of the session turn.
    - [ ] **S187** — Deliver a first browser canvas distinct from browser access to Servo itself.
  - [ ] **F70 — Cross-client read-only following (conditional)** (M17) (P5) (after `F65`)
    - [ ] **S190** — Revisit this if a desktop surface needs to watch an active CLI session.
    - [ ] **S191** — If needed, follow committed events without a writer lock and report interrupted or lagged viewing accurately.
- [ ] **E8 — Web Interface**
  - [ ] **F71 — Browser surface** (M17) (P5) (after `F65`, `F36`)
    - [ ] **S192** — Define a local access boundary and expose only authorized sessions, transcripts, and session operations.
    - [ ] **S193** — Verify access outside the boundary cannot start a turn or acquire a writer lock.
    - [ ] **S359** — `servo web` serves the web app on loopback, prints the URL only once it is listening, exits non-zero when the port cannot be bound, and applies the access boundary from `S192` rather than inventing a second one. Binding a non-loopback address requires an explicit flag that names the exposure.
    - [ ] **S194** — Send, stream, interrupt, and resume within the approved session boundary.
    - [ ] **S195** — Reconnect to committed history and report ownership conflicts rather than silently switching sessions.
    - [ ] **S324** — Show the same rich diff inspection as the desktop (`S323`), read-only in the browser boundary.
- [ ] **E9 — Editor Interface**
  - [ ] **F73 — Agent Client Protocol adapter** (M17) (P5) (after `F4`)
    - [ ] **S196** — Drive the shared session API from an ACP frontend.
    - [ ] **S197** — Verify an editor can send a task, stream its result, interrupt, and resume where supported.
- [ ] **E10 — Release Tooling**
  - [x] **F74 — Local build and verification** (M1) ([tasks](../Taskfile.yml), [setup guide](../AGENTS.md#commands))
    - [x] **S198** — `task` and `task --list` expose the contributor task index. `task setup` installs the pinned toolchain, Cargo tools, and eval dependencies.
    - [x] **S199** — `task verify` is the local pre-commit check for formatting, lint, tests, license/advisory checks, and the plugin dependency rule.
    - [x] **S200** — `task build:musl` cross-builds the configured Linux musl targets for eval containers and release artifacts when Zig and the targets are installed.
    - [x] **S261** — `task check`, `task build`, and `task build:release` type-check or build the workspace in the selected profile.
    - [x] **S262** — `task fmt`, `task fmt:check`, and `task lint` format, check formatting without writing, or run Clippy with warnings denied.
    - [x] **S263** — `task test`, `task test:doctests`, and `task test:e2e` run their Rust suites; `task snap` reviews snapshots and `task bench` invokes workspace benchmarks.
    - [x] **S264** — `task deny` audits licenses and advisories; `task deps:rule` verifies the plugin dependency boundary.
    - [x] **S265** — `task run -- ...` runs the local Servo binary with the supplied CLI arguments.
    - [x] **S266** — `task evals:sync`, `task evals:lint`, `task evals:fmt`, and `task evals:test` manage the eval dependencies, lint/format, and Python checks. They do not run a Harbor baseline.
  - [x] **F78 — Hosted verification** (M2) ([CI workflow](../.github/workflows/ci.yml), [gate policy](tech/quality.md))
    - [x] **S206** — The offline gate runs on every PR without live provider credentials: the `Format`, `Lint`, `Dependency audit`, `Test`, and `End-to-end` jobs. No job reads a provider key, so a fork PR runs the same checks as a branch.
  - [x] **F107 — Coverage reporting and per-crate floors** (M2) ([CI workflow](../.github/workflows/ci.yml), [checker](../scripts/check-coverage.py), [gate policy](tech/quality.md))
    - [x] **S445** — Measure line coverage with `cargo llvm-cov nextest` over the suite `task test:unit` runs, excluding `servo-agent-e2e` by package (`--exclude servo-agent-e2e`) so its `servo-fixture` binary is neither built nor reported uncovered.
    - [x] **S434** — Gate each crate, not the workspace total: `servo-agent-core` holds 95% and every other crate 85%, compared as integers so 84.995% fails an 85% floor, and a crate with no executable lines is skipped. `servo-agent-fixture-plugin` is reported without a floor because it is test-only.
    - [x] **S435** — Keep the numbers in the repository: the job appends the per-crate table to the run summary and uploads the lcov and HTML report as an artifact. A crate under its floor fails with the covered lines it still needs.
    - [x] **S436** — Reproduce the gate locally with `task coverage`, which runs `task coverage:collect` and then the checker, and needs the `cargo-llvm-cov` pin and the `llvm-tools-preview` component that `task setup` installs.
  - [ ] **F75 — Distribution and first run** (M5) (P2)
    - [ ] **S201** — Produce and verify macOS and Linux musl release artifacts and the documented install paths.
  - [x] **F119 — Public documentation site** (M5) ([docs](../docs), [tech spec](tech/docs-site.md))
    - [x] **S448** — Build an Astro site at `getservo.dev` covering concepts, tutorials/cookbook guides, and manual reference for the CLI, configuration, session protocol, and plugin SDK, with Pagefind search and a reading-first visual system.
    - [x] **S449** — Serve the current release at `/docs/...` and frozen older editions at `/v/<version>/...`, driven by `versions.json`, with version-aware link rewriting, a slug-preserving version switcher, and archive/release tooling that refuses unsafe transitions.
    - [x] **S450** — Gate docs changes with type-checking, Node tooling tests, a production build, and static link/artifact verification (`task docs:check`), and run them in the `Docs` job.
    - [x] **S451** — Publish `docs/dist` to GitHub Pages through the `github-pages` environment with the `getservo.dev` custom domain when a GitHub release is published or on manual dispatch.
  - [ ] **F76 — Self-update** (M10) (P3)
    - [ ] **S203** — Define and verify a source and integrity check for updates; retain a working installation on failure.
    - [ ] **S367** — `servo update [--check]` reports the running version against the latest available and installs only on an explicit request; `--check` changes nothing and returns a documented status when an update exists.
  - [ ] **F120 — Native Windows distribution** (M16) (P5) (after `F41`, `F75`)
    - [ ] **S202** — Package and smoke-test native Windows; a build recipe is not a published artifact.
- [ ] **E11 — Plugin SDK**
  - [x] **F79 — Public Rust API and wire crates** (M1) ([SDK](../sdk), [crate names](adr/0010-publishable-crates.md), [license decision](adr/0006-licensing.md))
    - [x] **S207** — Put plugin contracts and serializable wire types in one MIT crate, `servo-agent-sdk`, with the protocol modules under `servo_agent_sdk::protocol` and re-exported at the root so a plugin author needs one import path.
    - [x] **S208** — Keep plugins independent of `servo-agent-core`; enforce the dependency direction in verification.
    - [x] **S209** — Round-trip representative event, message, and prompt types independently of a transport.
  - [x] **F81 — Rust SDK distribution** (M3)
    - [x] **S440** — Choose the crates.io prefix and rename every crate, publishing nothing: `servo` belongs to Mozilla, so the CLI crate is `servo-agent` (its `[[bin]]` still `servo`), the harness `servo-agent-core`, the frontend `servo-agent-tui`, and the MIT crate `servo-agent-sdk`. The TUI is a default-on feature of the CLI, so `cargo install servo-agent` installs everything while a build without it compiles no ratatui. `S452` sets the published crates' manifest publish flags. See [ADR-0010](adr/0010-publishable-crates.md).
    - [x] **S452** — Prepare the published crates for the registry: the shipped crates set their manifest publish flags, `servo-agent` becomes a library plus thin binary with no test-only dependencies, and the fixture-enabled `servo-fixture` binary moves to the unpublished `servo-agent-e2e` crate. The manifests are the sole definition of the published set ([ADR-0035](adr/0035-published-set-from-manifests.md)). See also [ADR-0013](adr/0013-publish-the-secrets-plugin.md), [ADR-0016](adr/0016-publish-the-sandbox-plugin.md), [ADR-0020](adr/0020-publish-the-context-and-compaction-plugins.md), and [ADR-0024](adr/0024-publish-the-skills-plugin.md).
    - [x] **S453** — Release through the repository `release` skill: prepare one `chore: release v<version>` PR from clean synced `main` with the changelog, archived docs, and workspace/lockfile version bump, then after merge publish the crates locally with cargo credentials, push the release tag, and create the GitHub Release that deploys the docs. See [ADR-0014](adr/0014-local-releases-with-the-release-skill.md).
    - [x] **S213** — Publish the manifest-defined crates in dependency order using the release skill's post-merge step and `scripts/publish-crates.sh`; the planner derives the order from `cargo metadata`.
  - [ ] **F80 — Version compatibility** (M16) (P5)
    - [ ] **S210** — Verify version negotiation and explicit refusal of incompatible external clients (after `F53`).
    - [ ] **S211** — Preserve additive public API and protocol changes within the supported major version.
    - [x] **S212** — Define and test supported older event logs and what readers report for unsupported versions.
  - [ ] **F82 — Python SDK** (M16) (P4) (after `F81`, `F53`, `F80`)
    - [ ] **S215** — Demonstrate a subprocess command from a typed, decorated Python function with discoverable help.
  - [ ] **F83 — TypeScript SDK** (M16) (P4) (after `F82`)
    - [ ] **S216** — Demonstrate a TypeScript external plugin through the same host protocol.
  - [ ] **F122 — SDK contract pass** (M9) (after `F79`, before `F53`, `F65`, `F80`, `F82`, `F83`)
    - [ ] **S503** — Make the protocol and plugin contracts additive and wire-safe before external plugins and RPC build on them: `#[non_exhaustive]` across wire types, unknown events preserved, `API_VERSION` bumped with compatibility checks, schema derivation and a CI snapshot, owned serde-able hook and session contracts, a split `SessionHandle` and `SessionManager`, an SDK `testing` feature, and error/priority/phase cleanups. See `spec/CODE_REVIEW.md` §6.
- [ ] **E12 — Code review remediation**
  - [ ] **F121 — Code review remediation** (P1) ([review](CODE_REVIEW.md))
    - [ ] **S477** — Re-verify every finding at current HEAD, close fixed findings with evidence, and record the BLD-1 owner decision that `Dependency audit`, `macOS`, and `Docs` stay advisory.
    - [ ] **S478** — Add nextest containment, invariant checks in blocking CI and an `Invariants` job, supply-chain hardening, resolved-edge plugin dependency checks, an `otlp` feature, an e2e library harness without the unused testkit dependency, and CI job-duration review.
    - [x] **S479** — Make the manifests define the published set, derive and pre-flight publishing, add the `dist` profile, mark shipped ADRs Accepted, scope the Docs archive rebuild, and pin tool versions and deny targets.
    - [ ] **S480** — Triage every unverified lead in §12 with a reproducing test or an ADR-recorded residual risk.
    - [ ] **S481** — Make the immediate independent fixes: `extra_body` project trust, broker refusal before DNS, `/dev/tty` write denial, git option injection and timeout, MCP plain-HTTP opt-in, the `bash` tool-name check, the `session` config arm, broken-pipe-safe CLI output, and complete context-file tag matching.
    - [x] **S482** — Bind trust to content hashes, narrow plugin-declared config keys and comparators, and stop projects raising command limits or unpriced cost caps.
    - [x] **S483** — Harden sandbox defaults: read denies, environment allowlist, specific mach lookups, the full approval view, workspace-equivalent denies, scoped `--approve always`, servo-home write denies, and private temp/socket directories.
    - [ ] **S484** — Harden the broker and redaction: block private addresses and unbounded ports, cap and authenticate the dispatcher, redact spill files through one engine and pattern set, and unify credential definitions and URL errors.
    - [x] **S485** — Neutralize MCP working-directory and secret-prefix abuse, validate project MCP definitions, centralize display-safety escaping, declare verb access and fail closed before parsing, and escape skill tags.
    - [ ] **S486** — Put a bounded output cap and cancellation through shell execution, give child sessions an unwind boundary, commit hook mutations from a scratch copy with fail-closed gating, handle SIGTERM/SIGHUP, and unify process supervision and turn titles.
    - [ ] **S487** — Make storage crash-durable at turn boundaries, gate newer schema versions, unify metadata projection and lock recovery, version replay encoders with a golden corpus, and make concurrent blob writes atomic.
    - [ ] **S488** — Bound provider connect, first-byte, idle and stream times, fix tool-call indexing and in-band errors, repair dotted config edits, redact child output through the sink, detect shims, restore 16-color fallback, and version JSON output.
    - [ ] **S489** — Fix compaction backoff, context-file parsing and walk budgets, worktree ignored files, budgeting seed timestamps, and plugin process/cwd/path seams.
    - [ ] **S490** — Tag MCP connections by generation, coordinate OAuth refresh, bound failure backoff and timeouts, and cover the 2026-07-28 MCP response shapes.
    - [ ] **S491** — Make protocol types `#[non_exhaustive]`, preserve unknown events, move `API_VERSION` with compatibility checks, add schema derivation and snapshots, and clean up wire shapes.
    - [ ] **S492** — Introduce per-point typed hooks, host-only APIs, explicit priority phases, split error taxonomy, and remove plugin-specific seams.
    - [ ] **S493** — Split `SessionHandle` and `SessionManager` by role, add the SDK `testing` feature, feature-gate the SDK contract crate, and move the canonical message model to ordered content blocks.
    - [ ] **S494** — Add torn-tail property tests, encoding determinism, criterion benchmarks, fuzz targets, and eval harness CI with a committed baseline.
    - [ ] **S495** — Move blocking I/O off the runtime, share HTTP clients, cut serialization copies, make transcript growth linear, cache the snapshot, bound listings and startup work, start MCP lazily, and bound MCP listings.
    - [ ] **S496** — Preserve the bench evidence while optimizing TUI parsing, caching, virtualization, mouse coalescing, idle frame skipping, and tool-call folding.
    - [ ] **S497** — Extract a pure transcript reducer for live and resumed sessions, separate committed and transient payloads, decompose `Session`, and split store concerns.
    - [ ] **S498** — Give the store layout an SDK reader, unify session assembly and one driver, route `servo run` through the manager, and delete the dead headless path.
    - [ ] **S499** — Consolidate the verb table with access and needs descriptors, add the plugin verb seam and structured stop kinds, unify plugin loading, palette rendering, slash commands, overlays, typed input, config schema/loading, telemetry, provider assumptions, and sandbox policy types.
    - [ ] **S500** — Share plugin facilities through the SDK: store log reader, durable plugin state, public budgeting tally, frontmatter/filesystem/argv helpers, structural plugin cleanups, and the MCP HTTP adapter decision.
    - [ ] **S501** — Split inline tests into `tests.rs` files across the workspace.
    - [ ] **S502** — Close out the spec and docs: one-line roadmap slices, a CI spec lint, all §9.1 decisions applied, updated roadmap blockers and readiness, shipped-only docs, updated AGENTS files, and full validation.

### Configuration ownership notes

Persistent-shell limits (`S96`/`S444`), provider and executor selection (`S129`),
the local provider (`F98`), agent-definition discovery (`S464`), and plugin registration
(`F47`) introduce no additional config keys. Skill discovery (`F49`/`S305`) adds only the
`skills` plugin entry's `global_dirs` and `project_dirs`. Model-managed context (`F10`) adds
the user-only `providers.<name>.models.<id>.context_window`; compaction (`F11`) adds `compaction.auto` and `compaction.auto_threshold_percent` and reads `SERVO_MODELS_DEV_URL` (empty turns the catalog fetch off). Budgets (`F12`) add the user-only `providers.<name>.pricing` and `providers.<name>.models.<id>.pricing`, and the `budgeting` entry's `limits` and `predictive_stopping`, which its manifest declares narrowable so a trusted project may only keep or tighten them. Automatic pricing (`F118`) adds the user-only `providers.<name>.caching.read_per_mtok` and `write_per_mtok`, on a provider and under a model, and makes `SERVO_MODELS_DEV_URL` the source of prices as well as windows. `F37` stores trust decisions bound to each project's content digest in
`$SERVO_HOME/trust.json`, not in config; config adds only the user-only
`trust.deny_behavior` (`quit` default or `no_config`) that selects what the TUI
does after the TUI's startup trust question is declined, and project layers reject it.

## Deferred

Recorded here so these do not get re-proposed as new scope. Each needs an owner
decision before it becomes a feature.

- **First Harbor benchmark baseline and FreeHand parity.** Recording the first live baseline (`S173`) and reaching FreeHand parity (`F63`) are deferred until a frontier-model run is scheduled; the harness and fixed task subset (`F62`) are in place, and the closed M2 gate does not wait on the run.
- **Spend limits and automatic compaction.** Deferred out of the daily-driver gate
  into the `budgeting` and compaction plugins (`F12` in `M15`, `F11` in `M4`). Core
  keeps no default cap and never compacts on its own; re-propose only as a plugin
  change.
- **Plan and execute mode.** A no-write planning phase before execution is not
  committed. `S82` keeps the evaluation open; nothing may be built on it first.
- **Model-managed task tracking.** A todo/task list the model updates is not
  committed. Long sessions show models stop maintaining such a list, so a design
  is needed before it is specced.
- **Notebook (`.ipynb`) input.** `S276` covers PDF only; notebooks wait for a
  concrete use case.
- **Interactive provider login.** `F13` stores credentials and redacts secrets
  instead. A browser OAuth flow for a provider may be added later; MCP OAuth
  (`S307`) is the exception because the server requires it.
- **Vim and modal editing.** `S300` holds it behind stable keybinding overrides.
- **Provider model variants.** A `#variant` model suffix is not adopted. One
  reasoning level per turn (`F87`) carries this intent; a provider-specific
  preset list is not planned.
- **Shell completions and feedback upload.** Not scheduled. `F90` covers
  diagnostics only.
- **Standing goals.** A `/goal`-style objective that keeps working across turns
  is deferred. It needs the same execution model as self-waking loops, and a
  long-lived objective is not yet distinguishable from an automation (`F100`).
- **Self-waking loops.** A `/loop`-style command that re-runs a prompt on a timer
  from inside a turn is deferred. `F100` is the current answer for scheduled
  work; revisit only after its ADR settles the execution model.
- **Sibling-agent messaging.** Agents talking to each other outside a
  parent/child edge is deferred. `F54` deliberately stays one-directional.
- **Telling the model its remaining budget.** A reminder in the transcript or on a
  tool result is not wanted, by owner decision on 2026-12-18: budgets are the
  user's concern, not the model's. The `budgeting` plugin never writes to what the
  model reads; re-propose only with a new owner decision.

## Boundaries

The [product exclusions and revisit triggers](PRD.md#out-of-scope)
still apply. This plan does not promise a swappable loop, a daemon, interactive
programs inside bash, weaker-model tuning, a marketplace, Homebrew distribution,
or WASM plugins. Unassigned items are real deliverables or explicit proposals,
not gates for unrelated milestones.
