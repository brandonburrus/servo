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
  `S469`, `S470`, `S471`, and `S472`. `S477` was also issued twice; the
  code-review re-verification slice was renumbered `S504`. `S478`-`S482` and
  `F121` went to lazy credentials and live statuses, so the code-review slices
  first given those IDs are `S505`-`S509` under `F123`. Milestone numbers in
  historical ADRs refer to the plan as it stood then; [`adr/index.md`](adr/index.md)
  maps them onto this one.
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
  - [x] Demonstrate a running job. ([E2E](../testing/e2e/scenarios/background-jobs.yaml) and [crash-resume](../testing/e2e/scenarios/background-jobs-crash-resume.yaml), [docs](../docs/content/latest/use/background-jobs.mdx))
  - [x] Demonstrate a checkpoint undo. ([E2E](../testing/e2e/tests/tui.rs), `undo_restores_the_files_a_turn_changed_and_names_what_it_restored`; [docs](../docs/content/latest/reference/slash-commands/undo.mdx))
  - [x] Demonstrate turn steering and delivery control. ([E2E](../testing/e2e/tests/tui.rs), `a_line_typed_over_a_running_turn_steers_it_by_default` and `a_line_typed_over_a_running_turn_queues_when_the_config_says_to`)
  - [x] Demonstrate an ask-user round trip. ([E2E](../testing/e2e/tests/tui.rs), `a_model_question_is_answered_on_the_surface_and_returns_to_the_model`; [docs](../docs/content/latest/reference/built-in-plugins/core.mdx))
  - [ ] Demonstrate clean nested cancellation.
- [ ] **M7 — Delegation and fork isolation (proposed).** Delegate to cancelable subagents, ask tool-free side questions, and fork durable isolated workspaces. **Requires:** `F7`, `F8`, `F54`, `F55`, `F101`.
  `F7` is pulled forward because `F8` depends on it, and `F8` gives a fork the worktree `F101` creates.
  **Exit gate:**
  - [ ] Demonstrate a cancelable subagent.
  - [x] Demonstrate a side question answered without running a command. ([E2E](../testing/e2e/tests/tui.rs), `a_side_question_is_answered_in_a_box_and_leaves_no_trace` and `a_side_question_asked_over_a_running_turn_leaves_the_turn_alone`)
  - [ ] Demonstrate a durable fork restored independently with automatic worktree isolation.
- [ ] **M8 — Providers and inputs (proposed).** Run alternate and local providers, manage providers and session preferences, and accept rich media. **Requires:** `F9`, `F14`, `F94`, `F103`.
  Local provider plugin (`F98`) remains a proposal and expanded Chat Completions field coverage (`F112`) has shipped; both are assigned here and neither gates the milestone.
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
  - [x] Write a local diagnostic log.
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
    - [x] **S1** — Offer only `bash`, requiring `command` and `description` with optional `dir` and `timeout`.
    - [x] **S2** — Run calls in order; return malformed calls as tool errors and continue.
  - [x] **F2 — Chat Completions provider** (M1) ([implementation](../core/src/provider/chat_completions.rs), [scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S3** — Accept named OpenAI-compatible endpoints and encode the same canonical request deterministically.
    - [x] **S4** — Stream Chat Completions by default, translating SSE into deltas; `--no-stream` decodes whole JSON.
    - [x] **S5** — Record retries before the first delta; stream breaks commit received text and report an error.
  - [x] **F3 — Durable session storage** (M1) ([store](../core/src/store.rs), [resume tests](../testing/testkit/tests/resume.rs))
    - [x] **S6** — Append and sync `events.jsonl` before broadcasting committed events; keep `model.delta` and `tool.output` transient. Store blobs and output in owner-only locations.
    - [x] **S7** — Use `lock` to enforce one writer and rebuild the atomic `meta.json` cache from `events.jsonl` when it is stale or missing.
    - [x] **S8** — Repair and report a torn tail, reject complete corrupt records without truncating them, and retain all completed messages.
    - [x] **S9** — Restore tool-call/result pairing on interruption or resume; stop with an error if the event log cannot be written.
    - [x] **S411** — Create a session at its first message; delete directories left empty on clean close.
  - [x] **F4 — Session control** (M1) ([actor](../core/src/actor.rs), [handle tests](../testing/testkit/tests/actor.rs))
    - [x] **S10** — Expose `SessionHandle::send`, `interrupt`, `wait_idle`, `snapshot`, and `subscribe` with event replay.
    - [x] **S11** — Stop queued work on close, release subscribers, and report failed turns without treating partial output as success.
    - [x] **S12** — Apply `SessionHandle::set_model` between turns. Commit `model.changed` only after model resolution, and resume on the last model unless explicitly overridden.
    - [x] **S268** — Share `Sessions::{create,resume,list,models,close}` across frontends, including open-time warnings and workspace-filtered listing.
  - [x] **F15 — Request and response records** (M2) ([session](../core/src/session.rs), [blob tests](../testing/testkit/tests/loop.rs))
    - [x] **S37** — Record encoder version, message IDs, prompt hash, parameters, and body fingerprint in `model.request`, including hook changes but excluding authorization headers.
    - [x] **S38** — Record the parsed reply with its `model.response` (inline with its SHA-256 since schema v4), without claiming it is the raw provider wire response.
  - [x] **F16 — Opt-in operational tracing** (M2) ([telemetry](../core/src/telemetry.rs), [telemetry tests](../core/src/telemetry.rs))
    - [x] **S39** — Export `servo.session`, `servo.turn`, `gen_ai.chat`, `servo.tool.bash`, `servo.command`, and `servo.hook` spans to `telemetry.otlp.endpoint`.
    - [x] **S40** — Export nothing without a configured collector; omit message content unless `telemetry.otlp.include_content` is enabled, and exclude credentials even then.
    - [x] **S41** — Continue the session with a bounded warning if the exporter fails.
  - [x] **F13 — Secrets plugin** (M3) ([plugin](../plugins/secrets/src/lib.rs), [store](../plugins/secrets/src/store.rs), [redaction](../plugins/secrets/src/redact.rs), [CLI](../cli/src/secrets.rs))
    - [x] **S34** — Resolve provider credentials from the OS keychain without exposing secrets to commands or diagnostics. ([key resolution](../core/src/provider/mod.rs), [E2E](../testing/e2e/scenarios/secrets-provider.yaml))
    - [x] **S273** — Store provider keys and MCP OAuth tokens in the OS keychain, never config, logs, or diagnostics. ([CLI](../cli/src/secrets.rs), [store](../plugins/secrets/src/store.rs))
    - [x] **S274** — Redact detected secrets from command output, tool results, and attachments before the model sees them. ([redaction](../plugins/secrets/src/redact.rs), [E2E](../testing/e2e/scenarios/secrets-redaction.yaml))
    - [x] **S275** — Keep storage and redaction in a removable plugin and document what disabling it leaves uncovered. ([plugin](../plugins/secrets/src/lib.rs), [disabled E2E](../testing/e2e/scenarios/secrets-disabled.yaml), [README](../README.md), [quality](tech/quality.md))
    - [x] **S454** — Mark tool-spawned commands with `SERVO_BASH=1`; hide and refuse interactive commands when set. ([shell](../core/src/shell.rs), [CLI access](../cli/src/args.rs))
    - [x] **S478** — Read no keychain secret at startup: provider credentials and MCP credentials are resolved only when a request or connection needs them, present environment credential values only seed redaction, and starting Servo never asks the person to unlock the OS keychain unless a session's first operation actually needs a secret. ([lazy startup](adr/0039-lazy-keychain-and-plugin-statuses.md))
    - [x] **S479** — Share the OS keychain wait state process-wide across stores created by reloads and other loaders, so a surface polling the set it started with sees an unlock another set is waiting on. ([wait state](../plugins/secrets/src/store.rs))
    - [x] **S480** — Contribute `Waiting for OS Keychain...` as a `keychain` live status while the store is blocked, and let plugins register live statuses (`F121`). ([status](../plugins/secrets/src/lib.rs))
  - [x] **F87 — Reasoning effort control** (M3) (after `F2`, `S12`) ([config](../core/src/config/types.rs), [session](../core/src/session.rs), [encoder](../core/src/provider/chat_completions.rs), [TUI](../plugins/tui/src/commands.rs))
    - [x] **S277** — Keep one reasoning level per turn and encode it in the provider field without changing the transcript.
    - [x] **S278** — Support `servo run --effort` and `--thinking` to override the stored model reasoning level.
    - [x] **S279** — Carry the level across resume, apply a mid-session change only between turns, and commit it after the encoder accepts it.
    - [x] **S280** — Add `/effort` and `/thinking` to show or change the per-model reasoning level during idle turns.
    - [x] **S391** — Carry reasoning as its own event and delta so surfaces show thinking separately from answer text.
  - [x] **F11 — Compaction plugin** (M4) (after `F10`) ([plugin](../plugins/compaction/src/lib.rs), [E2E](../testing/e2e/tests/tui.rs), [scenarios](../testing/e2e/scenarios/compaction.yaml))
    - [x] **S29** — Ship optional automatic compaction as a removable plugin before `core.edits`, skipping unknown context windows.
    - [x] **S366** — `/compact` summarizes on demand through the `S29` policy, refusing on failure without discarding turns. ([plugin](../plugins/compaction/src/lib.rs), [spec](tech/plugin-system.md))
    - [x] **S30** — Preserve pinned context and expose the resulting edits for inspection through `context usage`.
    - [x] **S456** — Fall back to the cached models.dev catalog for context windows, refreshed daily in the background.
  - [x] **F10 — Model-managed context** (M4) (after `S129`) ([ADR-0019](adr/0019-model-managed-context-by-edits-and-priority-selection.md), [plugin](../plugins/context/src/lib.rs), [policy](../sdk/src/context.rs), [E2E](../testing/e2e/scenarios/context.yaml))
    - [x] **S26** — Report context use and model limit via `context usage` and bounded tool-result meters.
    - [x] **S27** — Use `context drop <ids>` to exclude selected messages through a `context.edit` event, not by deleting their log records.
    - [x] **S238** — Use `context summarize <ids> --text` to replace selected messages in the model's view while preserving the original events.
    - [x] **S239** — Use `context pin <ids>` to protect context and `context unpin <ids>` to reverse a pin through an `unpin` edit.
    - [x] **S28** — Apply edits through `ContextPolicy` both live and on replay; the same committed edits produce the same model view after resume.
  - [x] **F102 — Prompt caching** (M4) (after `F10`) ([providers](tech/providers.md#providers), [config](../core/src/config/types.rs), [encoder](../core/src/provider/chat_completions.rs), [prefix E2E](../testing/e2e/scenarios/prompt-cache-prefix.yaml))
    - [x] **S346** — Keep the cached prompt prefix byte-identical across turns, tool rounds, and resume. ([E2E](../testing/e2e/scenarios/prompt-cache-prefix.yaml), [assertion](../testing/e2e/src/common/mock.rs))
    - [x] **S347** — Place explicit provider cache markers within provider limits, advancing them as the transcript grows. ([encoder](../core/src/provider/chat_completions.rs), [replay](../core/src/replay.rs), [E2E](../testing/e2e/scenarios/cache-modes.yaml))
    - [x] **S348** — Configure caching per endpoint and model profile as `prefix`, `markers`, or `none`. ([config](../core/src/config/types.rs), [E2E](../testing/e2e/scenarios/cache-modes.yaml))
    - [x] **S349** — Record cache-read and cache-write token counts on usage events, with surfaces following the ease rule. ([decode](../core/src/provider/chat_completions.rs), [inspect](../cli/src/inspect.rs), [E2E](../testing/e2e/scenarios/cache-usage.yaml))
    - [x] **S350** — Ensure cache hits affect only cost and latency, never model-visible content or behavior. ([session](../core/src/session.rs))
    - [x] **S351** — Warn when a prefix rewrite or resume invalidates prompt caching, unless caching is `none`. ([session](../core/src/session.rs), [context](../plugins/context/src/command.rs), [compaction](../plugins/compaction/src/compact.rs), [E2E](../testing/e2e/scenarios/cache-resume.yaml))
  - [x] **F88 — Turn steering** (M6) (P2) (after `S10`) ([inbox](../core/src/steer.rs), [loop](../core/src/session.rs), [actor](../core/src/actor.rs), [actor tests](../testing/testkit/tests/actor.rs), [resume test](../testing/testkit/tests/resume.rs))
    - [x] **S281** — Add steering that delivers input to a running turn and persists it as a steered user message.
    - [x] **S282** — Reject steering after a reply commits and answer whether input was steered or queued.
  - [x] **F5 — Child session API** (M6) ([assembly](../cli/src/child.rs), [child scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S13** — Return a `Spawned` handle and first reply from `SessionHandle::spawn`, refusing reentrant parent calls.
    - [x] **S14** — Record `child.spawned`; give children separate logs, tokens, resolved model and workspace, and narrower grants.
    - [x] **S15** — Preserve depth and effective grants through resume; refuse a resume whose lineage cannot establish the grant.
  - [x] **F6 — Nested cancellation and recovery** (M6) (after `F5`, `F32`) ([ADR-0027](adr/0027-settle-descendants-on-resume.md), [interrupt chain](../core/src/dispatch.rs), [crash scenarios](../testing/e2e/scenarios/child-crash.yaml))
    - [x] **S16** — Propagate interruption to a child turn the parent is waiting on. ([dispatcher](../core/src/dispatch.rs), [child](../core/src/child.rs), [TUI E2E](../testing/e2e/tests/tui.rs))
    - [x] **S17** — Settle descendants after a crash through the nearest resumed ancestor rather than reporting them stopped. ([ADR-0027](adr/0027-settle-descendants-on-resume.md), [recovery](../core/src/recover.rs), [assembly](../cli/src/assemble.rs), [crash scenarios](../testing/e2e/scenarios/child-crash.yaml))
  - [x] **F7 — Durable user forks** (M7) (after `F3`, `F5`, `F37`) ([store](../core/src/store.rs), [cut](../core/src/fork.rs), [CLI](../cli/src/sessions.rs), [TUI](../plugins/tui/src/commands.rs), [scenario](../testing/e2e/scenarios/session-fork.yaml), [E2E](../testing/e2e/tests/fork.rs), [rename scenario](../testing/e2e/scenarios/session-rename.yaml), [title E2E](../testing/e2e/tests/title.rs), [titler](../core/src/titler.rs), [spec](tech/sessions.md#forks))
    - [x] **S18** — Fork a finished turn into an independent resumable session, copying records, blobs, and outputs.
    - [x] **S19** — Record fork lineage and show it in listings and the resume picker; forks use their own lock.
    - [x] **S20** — Refuse forks of unfinished, started, incomplete, or missing-file sessions before creating anything.
    - [x] **S365** — Add `servo session fork` and `/fork` to start and switch to a fork at a finished turn.
    - [x] **S470** — Add `/rename` and `servo session rename` to commit a validated session name without changing activity.
    - [x] **S458** — Auto-title new sessions through the summarizer role, best effort and skipped for resumed or child sessions.
  - [ ] **F8 — Forked workspace isolation (proposed)** (M7) (P3) (after `F7`, `F101`)
    - [ ] **S21** — Keep documentable boundaries between transcript forks and optional Git worktrees.
    - [ ] **S22** — Demonstrate isolated file changes without modifying or automatically deleting the source workspace.
  - [x] **F101 — Automatic worktrees** (M7) ([ADR-0028](adr/0028-worktree-plugin.md), [plugin](../plugins/worktree/src/lib.rs), [E2E](../testing/e2e/tests/worktree.rs), [TUI E2E](../testing/e2e/tests/tui.rs), `worktrees_are_made_on_the_first_prompt_and_managed_from_the_surface`)
    - [x] **S341** — Detect Git checkouts and worktrees, reporting main checkout, branch, and branch ownership without writing. ([git.rs](../plugins/worktree/src/git.rs), [commands.rs](../plugins/worktree/src/commands.rs))
    - [x] **S342** — Add `servo run --worktree[=NAME]` to create and resume a per-session worktree and branch. ([ADR-0028](adr/0028-worktree-plugin.md), [run.rs](../cli/src/run.rs), [worktree.rs](../cli/src/worktree.rs), [E2E](../testing/e2e/tests/worktree.rs))
    - [x] **S368** — Add `/worktree [new|ls|rm]` showing the current worktree, branch, and removal risks. ([commands.rs](../plugins/worktree/src/commands.rs))
    - [x] **S369** — Add `/branch [name]` to report, create, or switch branches without stranding uncommitted work. ([commands.rs](../plugins/worktree/src/commands.rs))
    - [x] **S343** — Remove worktrees only on request, never force-removing, deleting branches only when safely merged. ([worktree.rs](../cli/src/worktree.rs))
    - [x] **S344** — Show the session worktree and branch in the TUI and `servo session ls`. ([sessions.rs](../cli/src/sessions.rs), [frontend.rs](../plugins/tui/src/frontend.rs))
    - [x] **S457** — With `worktree.auto`, lazily create worktrees for new top-level sessions, leaving non-git directories in place. ([manager.rs](../cli/src/manager.rs))
  - [x] **F14 — Image and document inputs** (M8) (P3) ([attachments](../core/src/attachment.rs), [session](../core/src/session.rs), [encoder](../core/src/provider/chat_completions.rs), [CLI](../cli/src/run.rs), [TUI](../plugins/tui/src/view.rs), [E2E](../testing/e2e/tests/attach.rs))
    - [x] **S35** — Accept image attachments, store their media type and blob, and restore them on resume. ([attachments](../core/src/attachment.rs), [session](../core/src/session.rs), [fork](../core/src/fork.rs), [replay](../core/src/replay.rs), [spec](tech/sessions.md))
    - [x] **S36** — Send images through supporting encoders and report unsupported inputs explicitly with one warning. ([encoder](../core/src/provider/chat_completions.rs), [spec](tech/providers.md))
    - [x] **S276** — Accept PDF documents, storing and delivering them or reporting the unsupported case.
    - [x] **S471** — Add repeatable `servo run --attach <path>` validating images, PDFs, and WAV or MP3 recordings before session creation. ([args](../cli/src/args.rs), [run](../cli/src/run.rs), [E2E](../testing/e2e/tests/attach.rs), [spec](tech/surfaces.md))
    - [x] **S472** — Draw attachment rows in user turns so live and resumed sessions show submitted files. ([row](../plugins/tui/src/view.rs), [fold](../plugins/tui/src/app.rs), [design](DESIGN.md))
  - [ ] **F9 — Alternate providers** (M8) (P3) (after `S129`)
    - [ ] **S23** — Run a session through an Anthropic Messages provider plugin.
    - [ ] **S24** — Run a session through an OpenAI Responses provider plugin.
    - [ ] **S25** — Verify each provider is a deterministic encoder and does not replace the canonical transcript.
  - [x] **F104 — Local diagnostic log** (M15) (P4) (after `F16`, `F90`)
    - [x] **S374** — Write redacted local logs to `~/.servo/logs/servo.log` at the configured level. ([logging](../core/src/logging.rs), [logging tests](../core/src/logging.rs))
    - [x] **S375** — Rotate the log daily, retaining seven files and degrading to no file with one warning.
    - [x] **S376** — Report the log path, size, and next rotation in `servo doctor`.
  - [x] **F12 — Budgeting plugin** (M15) (after `F10`, `F15`) ([ADR-0029](adr/0029-publish-the-budgeting-plugin.md), [plugin](../plugins/budgeting/src/lib.rs), [pricing](../sdk/src/pricing.rs), [narrowing](../core/src/plugins.rs), [exit code](../cli/src/run.rs), [usage](../cli/src/usage.rs), [E2E](../testing/e2e/tests/usage.rs), [scenarios](../testing/e2e/scenarios/budget-cost.yaml))
    - [x] **S31** — Price tokens from explicit provider and model pricing, user-only, and stop cost limits before unpriced requests. ([pricing](../sdk/src/pricing.rs), [config](../core/src/config/types.rs), [E2E](../testing/e2e/scenarios/budget-cost.yaml), [unpriced](../testing/e2e/scenarios/budget-unpriced.yaml))
    - [x] **S32** — Enforce configured session turn, request, token, and cost limits with predictive stopping and narrowed project overrides. ([plugin](../plugins/budgeting/src/lib.rs), [narrowing](../core/src/config/mod.rs), [requests](../testing/e2e/scenarios/budget-requests.yaml), [resume](../testing/e2e/scenarios/budget-resume.yaml), [cost](../testing/e2e/scenarios/budget-cost.yaml), [project](../testing/e2e/scenarios/budget-project.yaml), [fail closed](../testing/e2e/scenarios/budget-failclosed.yaml))
    - [x] **S33** — Stop through hooks, record the budget reason, and return headless exit code `4` for budgeting stops. ([exit code](../cli/src/run.rs), [E2E](../testing/e2e/scenarios/budget-requests.yaml))
    - [x] **S328** — Have `servo usage` report daily and per-model turns, requests, tokens, and cost from stored logs. ([command](../cli/src/usage.rs), [report](../plugins/budgeting/src/usage.rs), [E2E](../testing/e2e/tests/usage.rs))
    - [x] **S329** — Make usage report scope explicit: current session inside one, local history outside, with `--session` override. ([command](../cli/src/usage.rs), [E2E](../testing/e2e/tests/usage.rs))
  - [x] **F118 — Automatic model pricing** (M15) (after `F12`, `F102`) ([prices](../sdk/src/pricing.rs), [catalog](../core/src/config/models_dev.rs), [cost](../plugins/budgeting/src/cost.rs), [report](../plugins/budgeting/src/usage.rs))
    - [x] **S447** — Infer model prices, cache rates, and context tiers from the cached models.dev catalog when unstated. ([prices](../sdk/src/pricing.rs), [catalog](../core/src/config/models_dev.rs), [cost](../plugins/budgeting/src/cost.rs), [E2E](../testing/e2e/scenarios/budget-catalog.yaml))
    - [x] **S468** — Configure cache rates and include cache pricing in budgets and owner-visible usage reports. ([ADR-0029](adr/0029-publish-the-budgeting-plugin.md), [cost](../plugins/budgeting/src/cost.rs), [report](../plugins/budgeting/src/usage.rs), [config](../core/src/config/types.rs), [prices](../sdk/src/pricing.rs), [E2E](../testing/e2e/tests/usage.rs))
- [ ] **E2 — CLI**
  - [x] **F17 — Setup, configuration, and help** (M1) ([args](../cli/src/args.rs), [config](../core/src/config/mod.rs))
    - [x] **S42** — Load JSONC config, layer environment and CLI values, resolve roles, and resume using the stored workspace.
    - [x] **S43** — Refuse project overrides of security, telemetry, session-behavior, and plugin settings; report file and remedy.
    - [x] **S44** — Resolve model roles and endpoints before starting, failing early on missing configuration or credentials.
    - [x] **S45** — Show the short command index with `servo --help`, `servo -h`, or `servo help`.
    - [x] **S217** — Provide topic help through `servo help <command> [subcommand...]` and `--help`.
  - [x] **F18 — Headless execution** (M1) ([runner](../cli/src/run.rs), [entry point](../cli/src/main.rs))
    - [x] **S46** — Run `servo run <task|->` headlessly with documented exit codes `0` through `3`.
    - [x] **S47** — With `servo run --json <task|->`, reserve stdout for JSON lines and leave diagnostics on stderr.
    - [x] **S48** — Support `servo run -r|--resume[=ID]` continuing an explicit or newest workspace session.
    - [x] **S49** — Run without invoking a TUI frontend, even when that plugin is disabled.
    - [x] **S218** — Use `servo run --no-stream <task|->` to request a complete response instead of SSE deltas.
    - [x] **S397** — Draw streaming reply deltas as they arrive while `--no-stream` and `--json` preserve equivalent output.
    - [x] **S219** — Use `servo run -q <task|->` or `servo run --quiet <task|->` to suppress progress without suppressing failures.
    - [x] **S220** — Add `servo run -m|--model <model>` to select a configured model for new or resumed tasks.
  - [x] **F19 — Session discovery and interactive entry points** (M1) ([sessions](../cli/src/sessions.rs), [manager](../cli/src/manager.rs))
    - [x] **S50** — List workspace sessions newest first with `servo session [ls]`, supporting `--all` and `--json`.
    - [x] **S51** — Restore a unique session by ID or prefix in `servo session resume`, reporting ambiguity or lock errors.
    - [x] **S52** — Skip unreadable entries with diagnostics and preserve the newest-session ordering when cached metadata is stale.
    - [x] **S221** — Open a fresh interactive session from bare `servo`, pointing to `servo run` when TUI is disabled.
  - [x] **F20 — Plugin diagnostics** (M1) ([plugin listing and routing](../cli/src/plugins.rs), [scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S53** — List installed plugins, enablement, and contributions with `servo plugin [ls] [--json]`.
  - [x] **F21 — Prompt inspection** (M1) ([CLI report](../cli/src/inspect.rs))
    - [x] **S55** — `servo session inspect --system-prompt [--json]` renders the prompt, command index, and tool schema without a configured model.
    - [x] **S56** — Report per-contribution sizes, budget estimates, and warnings in text and JSON.
  - [x] **F22 — Stored-request replay** (M2) (after `F15`)
    - [x] **S57** — Add `servo session inspect request` to replay and verify a recorded request against its body hash.
    - [x] **S58** — Inspect a committed request from a session another process owns without taking its writer lock.
    - [x] **S59** — Report a missing blob, incompatible encoder, non-request event, or hash mismatch rather than presenting an unverified body as exact.
  - [x] **F84 — Full response inspection** (M2) (after `F15`)
    - [x] **S222** — Settle original-wire versus parsed-reply fidelity with the [inspectability requirements](product/requirements.md#inspectability) without weakening credential redaction.
    - [x] **S223** — Expose the full response locally for inspection while distinguishing parsed blobs from raw wire bytes.
  - [x] **F89 — Configuration commands** (M5) (after `F17`) ([CLI](../cli/src/config.rs), [writes](../core/src/config/write.rs), [keys](../core/src/config/keys.rs), [timing](../core/src/config/apply.rs), [ADR-0023](adr/0023-config-commands-and-overrides.md))
    - [x] **S285** — Add `servo config get|set|ls|unset` preserving JSONC, comments, order, and validating complete files. ([E2E](../testing/e2e/scenarios/config-admin.yaml))
    - [x] **S286** — Add repeatable `-c <key>=<value>` overrides below dedicated flags and refuse them under `SERVO_BASH`. ([E2E](../testing/e2e/scenarios/config-override.yaml))
    - [x] **S287** — Report whether each changed config key applies after `/reload`, next session, or restart. ([table](../core/src/config/schema.rs))
    - [x] **S325** — Add `servo config edit` opening an editor, validating JSONC, preserving failed drafts, and reporting apply timing. ([E2E](../testing/e2e/scenarios/config-edit.yaml))
    - [x] **S352** — Add `/config get|set|list|unset` over the same user file without applying changes to the running session. ([slash command](../plugins/tui/src/commands.rs), [E2E](../testing/e2e/tests/tui.rs))
  - [x] **F105 — Command surface conventions** (M5) (P2) (after `F89`) ([verb table and inventory test](../cli/src/verbs.rs), [E2E](../testing/e2e/scenarios/command-aliases.yaml), [TUI E2E](../testing/e2e/tests/tui.rs), `list_is_ls_on_the_slash_commands_that_list`)
    - [x] **S377** — Resolve conventional command aliases everywhere and list them in each surface’s help.
    - [x] **S378** — Test one command inventory covering every CLI verb and slash command, its aliases, and help line.
  - [ ] **F103 — Provider management** (M8) (P3) (after `F9`, `F13`, `F89`)
    - [ ] **S360** — Add `servo provider [ls|show|add|remove|test]` over resolved provider configuration without printing secrets.
    - [ ] **S361** — Add `/provider [ls|show|add|remove|test]` with current session provider context and apply timing.
    - [ ] **S362** — Store added provider keys in the secrets plugin, report key source, and distinguish connection test failures.
    - [ ] **S363** — Refuse provider definitions lacking a build implementation or colliding with configured names.
    - [ ] **S364** — Group `/model` choices by provider, marking the active model and refusing unloaded new providers with a remedy.
  - [x] **F90 — Environment diagnostics** (M10) (P3)
    - [x] **S288** — Add `servo doctor [--json]` checking install, configuration, credentials, trust, terminal, and Git.
    - [x] **S289** — Print a bounded, credential-free diagnostic bundle suitable for pasting into a bug report.
    - [x] **S326** — Add `/changelog` showing the running version’s changelog or reporting a missing file.
    - [x] **S372** — Print version and build target from `servo --version` and `-V` without resolving config.
  - [ ] **F23 — Session library** (M10) (P3) (after `F19`, `F37`)
    - [ ] **S60** — Add session export and search through `servo session` and `/session` without changing the source.
    - [ ] **S61** — Add session archive and unarchive through both surfaces, hiding archived sessions while retaining files.
    - [ ] **S283** — Add explicit session deletion with inspection and typed-confirmation refusal through both surfaces.
    - [ ] **S284** — Search prompt history across sessions, reporting matches with session, turn, and timestamp.
    - [ ] **S443** — Enforce `session.storage_limit` by pruning oldest inactive sessions while reporting removed data and savings.
  - [ ] **F100 — Local automations (proposed)** (M13) (P3)
    - [ ] **S337** — Define automations as inspectable schedule-plus-prompt data that wakes an existing session.
    - [ ] **S338** — Support recurring and one-time triggers with enabled/disabled state, and show the last outcome and the next run time.
    - [ ] **S339** — Add `servo automation` and `/automation` lifecycle commands, recording every run as session events.
    - [ ] **S340** — Bound automation permissions, limits, and missed-run reporting, requiring an ADR for timer-driven wakes.
  - [ ] **F91 — Headless run contract extensions** (M15) (P4) (after `F18`)
    - [ ] **S290** — Add `servo run --max-turns` delegating its request cap to the budgeting plugin with exit code `4`.
    - [ ] **S291** — `servo run --no-session` runs without persisting a session and refuses to combine with `--resume`.
    - [ ] **S292** — Return a schema-validated structured final result with a distinct exit code on validation failure.
  - [ ] **F86 — Surface entry points** (M17) (P5) (after `F46`)
    - [ ] **S269** — Route bare `servo`, `servo app`, and `servo web` to their surfaces, reporting unavailable surfaces with fixes.
    - [ ] **S358** — Launch the desktop app from `servo app`, reusing the CLI session store and reporting missing dependencies.
- [ ] **E3 — TUI**
  - [x] **F24 — Interactive terminal baseline** (M1) ([TUI](../plugins/tui/src), [PTY tests](../testing/e2e/tests/tui.rs))
    - [x] **S62** — Start a removable ratatui frontend that renders streamed Markdown and highlighted code.
    - [x] **S63** — Persist input history in `~/.servo/history` (or `SERVO_HOME`); Up/Down recall it at the prompt's first/last line and move within multiline input otherwise.
    - [x] **S64** — Show command description, command, live output, exit status, and duration with expandable captured output.
    - [x] **S65** — Show model on the status row, directory and branch on the title row, with stable scroll and resize behavior.
    - [x] **S66** — Restore the terminal and print a resume hint on exit.
  - [x] **F106 — Surface visual system** (M1) (`sdk/src/palette.rs`, `sdk/src/theme/themes.rs`, `plugins/tui/src/palette_style.rs`, `view.rs`; `spec/DESIGN.md`)
    - [x] **S379** — Draw every terminal surface from one sixteen-role table with a 16-colour floor and capability detection.
    - [x] **S380** — Fill title and status rows from workspace, branch, model, and keys, dropping whole groups when narrow.
    - [x] **S381** — Draw user turns with a `◆` on a band covering only the submitted words.
    - [x] **S382** — Dock queued turns above the field with headings, previews, and a remaining count.
    - [x] **S383** — Draw the composer as a rounded dim frame whose `→` reports what Enter will do.
    - [x] **S384** — Draw command blocks at `description`, `command`, or `output` verbosity, overridable by `--bash-verbosity`.
    - [x] **S385** — Draw command and file completion as part of the prompt field with a seam, bold match, and marked pick.
    - [x] **S386** — Highlight fenced code using the editor scheme’s groups, with keyword italics and no colour fallback.
    - [x] **S387** — Draw `servo run` blocks in matching roles, emitting no escapes on redirected or `NO_COLOR` streams.
    - [x] **S388** — Show running commands with a four-frame accent spinner settling to success, failure, or stop marks.
    - [x] **S392** — Space every transcript block with exactly one blank page row, excluding band padding.
    - [x] **S393** — Open replies in the turn mark column, showing thought above body with duration and `Ctrl+O` expansion.
    - [x] **S398** — Draw no mark or blank row for an empty reply body while retaining any command blocks.
    - [x] **S403** — Give notes distinct `~`, `?`, and `!` marks, with stopped turns drawn as failure blocks.
    - [x] **S402** — Mark commands in actionable lines as one accent span while keeping piped and no-colour output plain.
    - [x] **S401** — Colour workspace marks `⤷`, `$`, and `●` in the accent tone, settling the spinner into that ink.
    - [x] **S400** — Draw failures with `!`, `Error:`, and `Hint:` matching `servo run`; mark skipped turns alert.
    - [x] **S399** — Align every mark in one column, using `↳` for command continuation and a shared body inset.
    - [x] **S404** — Draw activity, spinner, and timing on a fixed readout row above the prompt, reserved while idle.
    - [x] **S409** — Fill the status row with focus-aware key hints chosen from the active keymap.
    - [x] **S410** — Settle replies with a filled `●` and align command output with the body column.
    - [x] **S439** — Use consistent capitalized messages and labels; refine `/help`, `/model`, `/q`, and `/plugin` output.
    - [x] **S461** — Clear startup warnings on the first message; scope process warnings to the first session and render via `warn`.
    - [x] **S462** — Draw loaded skills as one dim row, with `Ctrl+O` showing the underlying command.
    - [x] **S405** — Support wheel, PageUp/Down, Shift+Arrow, and Ctrl+Shift+Arrow scrolling, with mouse capture and clean release.
    - [x] **S406** — Toggle the newest expandable block with `Ctrl+O` and collapse with `Esc` without moving scroll.
    - [x] **S407** — Grow the prompt upward while keeping five transcript rows visible.
    - [x] **S408** — Set the title row’s branch glyph one cell from the path.
  - [x] **F25 — Interactive controls** (M1) ([slash commands](../plugins/tui/src/commands.rs), [frontend](../plugins/tui/src/frontend.rs))
    - [x] **S67** — Use Enter to send, Shift-Enter for newline, and alternate submit for inverse mode; paste bypasses slash routing.
    - [x] **S390** — Show running turns with the reply’s leading wedge settling into its filled disc.
    - [x] **S389** — Draw selection boxes with keys in the title, truncated metadata, numbered overflow, and shared navigation.
    - [x] **S68** — Make `/help` list routable slash commands, including plugin commands, without starting a model turn.
    - [x] **S69** — Make `/resume [id]` open a session or workspace picker while preserving the current session on cancel or lock.
    - [x] **S70** — Make `/model [provider/model]` choose a configured model, refusing during turns and preserving it on failure.
    - [x] **S224** — `/new` opens a fresh workspace session and switches only after it opens successfully. `/clear` is its alias (`S231`).
    - [x] **S225** — `/quit` closes the current session and exits the terminal surface.
    - [x] **S226** — `/exit` is an alias for `/quit`, including the same cleanup and resume hint.
    - [x] **S227** — Match slash names case-insensitively, pass arguments, and point unknown commands to `/help`.
    - [x] **S270** — Interrupt running work with Ctrl-C or Esc; at idle clear a nonempty prompt before Ctrl-C exits.
    - [x] **S271** — Page Up/Down scroll the transcript; Ctrl-Home moves to the start and Ctrl-End returns to following new output.
    - [x] **S272** — Bind Home, End, editing keys, Ctrl-W, and Ctrl-U to prompt navigation and deletion.
  - [x] **F110 — Reasoning stream** (M3) (`sdk/src/protocol/event.rs`, `core/src/provider/chat_completions.rs`, `plugins/tui/src/view.rs`; after `F87`)
    - Reasoning is echoed back on the next request, not only drawn, because a thinking-mode endpoint sent tools rejects a request that drops it.
    - [x] **S394** — Decode reasoning fields from provider chunks additively without inventing content.
    - [x] **S395** — Carry reasoning as distinct delta and event kinds that round-trip without reasoning.
    - [x] **S396** — Fill the thought line from reasoning events, collapsing to a timed line when finished.
  - [x] **F111 — A surface that shows it is working** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/compose.rs`, `plugins/tui/src/view.rs`; after `F110`, `S404`)
    - [x] **S413** — Draw a tool call while arguments stream, taking over its row once execution starts.
    - [x] **S414** — Clock the active phase and turn duration on the readout tick, both absent while idle.
    - [x] **S415** — Name activity as `thinking`, `working`, or `executing`, retiring older readout verbs.
  - [x] **F113 — The clock, the mark and the case** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/view.rs`, `core/src/session.rs`; after `F111`)
    - [x] **S427** — Capitalize surface-authored labels while preserving copied text, with the rule documented in design.
    - [x] **S428** — Show turn and command timing on the readout and command rows, not the status row.
    - [x] **S429** — Turn the mark of a still-writing call and let execution take over the same row.
    - [x] **S430** — Show `Thinking…` while reasoning streams, settling to measured `Thought for` once complete.
  - [x] **F114 — A transcript that holds still** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/view.rs`, `plugins/tui/src/surface.rs`; after `F113`)
    - [x] **S433** — Keep transcript scroll stable, freeze new rows while viewing, clamp live blocks, and fold completed blocks.
  - [x] **F117 — Compact transcript mode** (M3)
    - [x] **S446** — Add condensed transcript rollup grouping contiguous thoughts, commands, jobs, questions, and skills.
  - [x] **F29 — Ask User Questions** (M6) (P2) (after `F37`) ([ADR-0035](adr/0035-owner-questions.md), [command](../core/src/ask_user.rs), [registry](../core/src/session/owner.rs), [TUI](../plugins/tui/src/app.rs), [E2E](../testing/e2e/tests/tui.rs), `a_model_question_is_answered_on_the_surface_and_returns_to_the_model`)
    - [x] **S81** — Let the model ask the owner an open-ended question and return the answer without treating it as approval.
  - [x] **F92 — Turn delivery control** (M6) (P2) (after `F88`) ([setting](../core/src/config/extract.rs), [keys and docks](../plugins/tui/src/app.rs), [send control](../plugins/tui/src/view.rs), [E2E](../testing/e2e/tests/tui.rs))
    - [x] **S297** — Configure `tui.submit_while_running` as `steer` or `queue` and show the pending outcome before submit.
    - [x] **S298** — Bind Ctrl-Enter, or Alt-Enter fallback, to inverse submit mode and report where the line goes.
  - [x] **F112 — Chat Completions field coverage** (M8) (P3) (`core/src/provider/chat_completions.rs`, `sdk/src/protocol/message.rs`; after `F2`, `F110`) ([ADR-0041](adr/0041-capabilities-are-declared-or-read-from-the-catalog.md))
    - The rest of the base `/v1/chat/completions` surface that the encoder and decoders drop. Every slice is additive and defaulted like `S394`: an endpoint that does not send a field behaves as it does today.
    - [x] **S417** — Decode `usage.completion_tokens_details.reasoning_tokens` into `Usage` and `model.response`, so the surface reports tokens spent thinking beside the duration. A reply that carries no details leaves the field absent rather than zero, and the count is part of `output_tokens`, never added to it. The thought line reads `Thought for 1.5s, 420 tokens` and the title row's token counts append `420 reasoning` after the output count; a reply that reports none leaves both lines as they are, and a folded group's summary row never carries the count.
    - [x] **S418** — Decode `message.refusal` and `delta.refusal` as their own reply outcome: a refusal ends the turn with the refusal text the endpoint gave, never as an empty reply that stopped.
    - [x] **S419** — Keep the error envelope's `type`, `code`, and `param` on `Error::Status`; stop retrying a 429 that is permanent (`insufficient_quota`), and surface `context_length_exceeded` as the over-limit signal `S26` reads: a `context_length` error kind plus a `ContextInfo` flag, set on the failure and cleared by the next reply, which `context usage` and the meter report (no new hook point). Retry stays kind-based; a permanent status gets its own `quota` kind, and a `context_length` failure keeps its own kind and arrives as a 400, which is never retried.
    - [x] **S420** — Record the served `model`, `system_fingerprint`, and `service_tier` with `model.response`: a fingerprint change is reported as a cache-prefix change (warning `prompt_cache`, once per distinct new fingerprint per session and not when caching mode is `none`; the previous fingerprint is held in memory only, is forgotten by a model switch or a reload, and does not survive a resume), and a served model that is not the requested one is named rather than assumed (warning `served_model`, once per distinct value per session): it is the same model when the two ids are equal, or one extends the other with `@...` or `:...` (a tag), or with `-` and a segment of at least three digits (a dated build such as `-2025-08-07`, `-0613`, or `-001`).
    - [x] **S421** — Read `reasoning` and `reasoning_details` beside `reasoning_content`, and echo reasoning back in the shape declared per provider/model (`capabilities.reasoning.echo`: `reasoning_content`, `reasoning`, `reasoning_details` kept verbatim, or `none`) rather than guessed per reply. Declared config wins; an undeclared echo is read per model from the models.dev catalog cache (`S456`), never from the endpoint. A declared or cataloged echo sends every thought under the field it names; with neither, only a thought that arrived as `reasoning_content` is sent back, and one that arrived as `reasoning` is recorded (`reasoning_field`) and not sent. An endpoint that sent none is sent none.
    - [x] **S422** — Decode deprecated `function_call` replies and finish reasons so older local models execute calls.
    - [x] **S423** — End the turn on an unenumerated ending (`content_filter` and any reason servo does not know) with a named warning instead of a silent empty stop: a refusal commits `refusal`, `content_filter` commits `content_filter`, and any other unknown ending commits `finish_reason`, while calls in such a reply still run. Refuse `n > 1` and the answer-discarding knobs rather than dropping every choice but the first: where the provider is configured (session start and model switch, before any credential is read) for `extra_body`, and at encode time for the merged body.
    - [x] **S424** — Give `tool_choice`, `parallel_tool_calls`, `response_format`/`json_schema`, `strict` tool schemas, `max_completion_tokens`, and `seed` first-class knobs, set through the typed, user-only `request` object on the model profile (`tool_choice`, `parallel_tool_calls`, `response_format`, `strict_tools`, `max_completion_tokens`, `seed`; keys and values in [config](tech/config.md)). A knob is checked at config load against the declared `capabilities.request_params` and the models.dev catalog facts (declared wins; unknown means sent; `reasoning_effort` is already first-class from `F87`), and refused when either says the model lacks it. A knob whose response servo discards (`logprobs`, `top_logprobs`, `modalities`, `audio`, `web_search_options`) is refused instead of sent and ignored.
    - [x] **S425** — Emit `developer` in place of `system` where a provider/model `capabilities.system_role` declaration says so, carry the per-message `name` on user and assistant messages (never tool; a blank name is absent), and encode audio parts as `input_audio` unless `capabilities.parts` is declared without `audio` (an undeclared list sends every kind, as it does for images and PDFs). Audio parts are attachable as wav and mp3. Image and PDF encoding and the `capabilities.parts` declaration shipped with `F14`. With `parts` undeclared at both levels, the models.dev catalog's audio input fact decides: a model it lists with other inputs but not audio refuses a recording, one it lists with audio or says nothing about is sent every kind, and a declaration always wins ([ADR-0041](adr/0041-capabilities-are-declared-or-read-from-the-catalog.md)).
    - [x] **S426** — Honor `retry-after-ms`, then `Retry-After` in seconds, then its HTTP-date form (the IMF-fixdate servers must send), in that order, so a paced wait is the endpoint's number rather than backoff.
  - [ ] **F94 — Session preferences** (M8) (P3) (after `S40`, `F87`, `F92`)
    - [ ] **S301** — Show effective delivery and reasoning values as read-only when sourced from configuration.
    - [ ] **S302** — Report which session values changed and when they take effect.
  - [ ] **F26 — Interactive inspection and controls** (M10) (P3) ([page](../plugins/tui/src/pager.rs), [prompt report](../core/src/session.rs), [inspection](../core/src/inspect.rs), [E2E](../testing/e2e/tests/tui.rs))
    - [x] **S71** — Show the rendered prompt and sizes through `/system-prompt` (after `F21`). It opens a page with the session's own prompt, exactly as the next request carries it, the size of each contribution and tool, and the budget warning when over; a hook's rewrite of one request is not in it.
    - [x] **S72** — Show background job state in a prompt adornment while running and offer force-stop when idle. ([view](../plugins/tui/src/view.rs), [test](../plugins/tui/src/view.rs))
    - [x] **S73** — Show the action and accept or cancel a scoped approval (after `F36`).
    - [ ] **S74** — Add `/cost` showing session cost, limits, cache hits, and discounted cache pricing.
    - [x] **S228** — `/reload` rerenders the prompt for this session on demand and reports a refresh failure (after `S131`).
    - [ ] **S229** — Attach an image from the TUI and show what will be submitted with the next turn (after `F14`).
    - [ ] **S330** — `/usage` shows the current session's totals and toggles to the aggregate (`S328`), naming the scope in view (after `F12`).
    - [x] **S331** — `/inspect` opens a page listing every committed message at a glance with its role, token size, source event, and the commands it ran. Any message drills down to the records about it (its own, each call's start and end, the commands those invoked, their approvals, and the context edits naming it), each as the log's own line, verbatim and untruncated except that a character a terminal would act on, or that draws as nothing, is shown spelled out, and a missing record or a damaged log is reported rather than rendered empty (after `F22`).
    - [ ] **S332** — Allow `/inspect` to drop, summarize, or pin messages through context edits with prompt-size preview.
    - [ ] **S333** — Keep pruning changes to the model view only, replaying identically and refusing required-event removal.
  - [x] **F28 — Editing ergonomics** (M10) (P3) ([input](../plugins/tui/src/input.rs), [completion](../plugins/tui/src/menu.rs), [files](../plugins/tui/src/files.rs), [mentions](../plugins/tui/src/mention.rs), [editor](../plugins/tui/src/editor.rs), [clipboard](../plugins/tui/src/clipboard.rs), [`!` in the core](../core/src/session/person_shell.rs), [ADR-0030](adr/0030-person-run-shell-commands.md), [E2E](../testing/e2e/tests/tui.rs))
    - [x] **S77** — Add `@` file mentions over a bounded, gitignore-aware workspace walk with cached background reads.
    - [x] **S78** — Handle paste as pasted bytes, collapse large pastes behind one purple placeholder, and never treat pasted text as commands. ([surfaces](tech/surfaces.md#evaluated-and-not-adopted))
    - [x] **S79** — Decline tabs in favour of one session per process and limit mouse control to wheel scrolling. ([surfaces](tech/surfaces.md#evaluated-and-not-adopted), [ADR-0005](adr/0005-process-per-session.md))
    - [x] **S230** — `/copy [n]` copies an earlier model reply as Markdown through the platform clipboard or OSC 52, reporting failures. ([spec](tech/surfaces.md))
    - [x] **S231** — Make `/clear` alias `/new`, retaining the previous session and reporting how to resume it.
    - [x] **S293** — Expand `@path` file mentions when the surface sends a line, sandboxed, escaped, redacted, and reported inline. ([spec](tech/surfaces.md))
    - [x] **S294** — Run leading `!` lines through `SessionHandle::run_shell` outside turns and record them for the model. ([ADR-0030](adr/0030-person-run-shell-commands.md))
    - [x] **S295** — Complete file mentions, slash commands, and skills from one popup with stated sources and clear states.
    - [x] **S327** — Add `Ctrl+E` external editor composition with private temporary files and safe failure handling.
  - [x] **F27 — Themes** (M14) (P4) ([ADR-0033](adr/0033-themes.md), [palette](../sdk/src/palette.rs), [built-in themes](../sdk/src/theme/themes.rs), [loader](../core/src/config/theme.rs), [command](../plugins/tui/src/commands.rs))
    - [x] **S75** — Provide selectable built-in themes with a fixed sixteen-slot colour floor.
    - [x] **S76** — Load custom themes from the servo themes directory, extending a built-in selected by stem.
    - [x] **S353** — Add `/theme` live preview and persistence rejecting unknown names, persisted by stem only.
  - [ ] **F116 — Plan mode (proposed)** (M14) (P4) (after `F37`)
    - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
  - [ ] **F115 — Diff review (proposed)** (M14) (P4) (after `F37`)
    - [ ] **S80** — Preview the workspace diff without writing it.
    - [ ] **S296** — Provide a basic file-by-file diff review with accept and reject decisions, not an inline editor.
  - [ ] **F93 — Keybindings** (M14) (P4) ([keymap](../plugins/tui/src/keymap.rs), [loader and writer](../plugins/tui/src/keymap_file.rs), [screen](../plugins/tui/src/keybinds.rs), [docs](../docs/content/latest/reference/configuration/keybinds.mdx))
    - [x] **S412** — `/keybinds [filter]` lists and lets the owner edit user keybinds, persisting changes to `~/.servo/keybinds.json` while keeping fixed keys safe. ([spec](tech/surfaces.md#tui-keymap))
    - [x] **S299** — Load user keybinding overrides once at startup, validating conflicts and refreshing key hints live without stopping on bad files. ([spec](tech/surfaces.md#tui-keymap))
    - [ ] **S300** — Offer a modal editing mode much later, after keybinding overrides are stable.
  - [ ] **F30 — Read-only terminal viewing (proposed)** (M17) (P5) (after `F70`)
    - [ ] **S83** — View a locked session without opening a second writer or permitting input to its turn loop.
- [ ] **E4 — Execution Engine**
  - [x] **F31 — Local bash execution** (M1) ([shell](../core/src/shell.rs), [executor](../core/src/exec/none.rs))
    - [x] **S84** — Run fresh bash with closed stdin and the requested directory, without persisting its environment or working directory.
    - [x] **S85** — Clamp timeouts, stop the process group on timeout or interrupt, and report the outcome.
    - [x] **S86** — Stream bounded output; preserve head and tail or a binary marker, name the saved output, and report a capture failure.
    - [x] **S87** — Strip configured secrets from the command environment and identify the unsandboxed executor honestly.
    - [x] **S437** — Name spilled outputs sequentially in session `outputs/`, continuing after existing files.
    - [x] **S438** — Export `SESSION` for every command and name spills through it after environment stripping.
    - [x] **S431** — Require nonblank `command` and `description`, refusing incomplete calls before execution.
    - [x] **S432** — Strip terminal control sequences from inline results while preserving raw bytes in metadata and spills.
  - [x] **F32 — Orphaned process recovery** (M1) ([ADR-0008](adr/0008-reconcile-an-orphaned-command.md), [ADR-0009](adr/0009-record-a-reaped-command-in-the-log.md), [crash scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S88** — Guard the process group on spawn and reconcile it on resume before reading config, task input, or history.
    - [x] **S89** — Stop verified groups, report uncertain outcomes instead of signalling unverified processes, and carry verdicts through a later interrupted resume.
    - [x] **S90** — Record `command.reaped` and tell the resumed model whether the interrupted call should be checked before repeating it.
  - [x] **F35 — macOS containment** (M3) (after `S129`) ([ADR-0015](adr/0015-macos-containment-policy-and-egress.md), [executor](../plugins/sandbox/src/lib.rs))
    - [x] **S98** — Default to a pluggable macOS executor with workspace, temp, and session writes and network off.
    - [x] **S99** — Enforce protected paths and the documented dispatcher socket boundary.
    - [x] **S100** — Verify model commands use the selected executor, with job and persistent-shell paths covered by their features.
    - [x] **S101** — Make hosted plugin operations' separate trust boundary visible; do not imply they are automatically sandboxed.
    - [x] **S303** — Enforce project network allowlists in the macOS executor and record denied host and port without payloads.
    - [x] **S304** — Add `servo sandbox status [--json]` reporting executor, network mode, allowlist, and protected paths.
    - [x] **S354** — Add read-only `/sandbox` showing running session posture, protected paths, and granted escalations.
  - [x] **F36 — Sandbox escalation and approvals** (M3) (after `F35`) ([ADR-0018](adr/0018-sandbox-escalation-in-the-tool-path.md), [tool path](../core/src/session/escalation.rs), [executor](../plugins/sandbox/src/grant.rs))
    - [x] **S102** — Request one-command escalation after denial and record approval resolution without rerunning denials.
    - [x] **S103** — Add `servo run --approve never|always` overriding headless approval policy, defaulting to never.
    - [x] **S104** — Prove an approved rerun does not change the default executor or authorize subsequent commands.
    - [x] **S370** — Add `/permissions [ls]` showing approval policy and session escalations while preventing standing grants.
  - [x] **F37 — Project trust** (M3) (after `F17`)
    - [x] **S105** — Require an explicit trust decision before allowing a project to register external plugins or commands.
    - [x] **S106** — Keep trusted projects from overriding user-only credentials or weakening sandbox policy.
  - [x] **F33 — Background jobs** (M6) (P2) (after `F31`, `F42`, `F45`) ([ADR-0036](adr/0036-session-owned-background-jobs.md), [background](../core/src/background.rs), [plugin](../plugins/jobs/src/lib.rs), [E2E](../testing/e2e/tests/scenarios.rs), `background_jobs_start_wake_log_list_and_stop_with_the_session`, [docs](../docs/content/latest/use/background-jobs.mdx))
    - [x] **S91** — Add `job start [--name NAME] -- <command...>` executing through the executor and returning an ID. ([background](../core/src/background.rs), [E2E](../testing/e2e/scenarios/background-jobs.yaml))
    - [x] **S92** — `job list` reports ID, optional name, status, age, log size, and whether output was truncated. ([command](../plugins/jobs/src/command.rs), [E2E](../testing/e2e/scenarios/background-jobs.yaml))
    - [x] **S93** — Add nonblocking `job wake` for running jobs, reporting settled status in a developer activation message. ([command](../plugins/jobs/src/command.rs), [actor](../core/src/actor.rs), [E2E](../testing/e2e/scenarios/background-jobs.yaml))
    - [x] **S232** — Add `job logs <id>` with tail and byte offsets, capping stored output at `jobs.max_log_bytes`. ([settings](../plugins/jobs/src/settings.rs), [E2E](../testing/e2e/scenarios/background-jobs.yaml))
    - [x] **S233** — `job kill <id>` stops the job's process group and reports the terminal state. ([background](../core/src/background.rs), [tests](../plugins/jobs/src/command.rs))
    - [x] **S371** — Add `/jobs [list|logs|kill]` sharing job records with the model and never starting jobs. ([slash](../plugins/jobs/src/slash.rs), [docs](../docs/content/latest/reference/slash-commands/jobs.mdx))
    - [x] **S234** — The session-end hook stops any still-running session-owned jobs before closing the session. ([hooks](../plugins/jobs/src/hooks.rs), [core](../core/src/background.rs))
    - [x] **S94** — Define and verify what resume does with orphaned jobs using the executor's guard/reconcile contract. ([E2E](../testing/e2e/tests/scenarios.rs), `a_background_job_left_by_a_killed_session_is_reaped_on_resume_with_the_plugin_off`)
    - [x] **S455** — Verify jobs run through the selected executor, including under macOS containment (split from `S100`). ([background](../core/src/background.rs), [sandbox tests](../plugins/sandbox/src/lib.rs), [E2E](../testing/e2e/scenarios/background-jobs.yaml))
    - [x] **S477** — Publish `servo-agent-plugin-jobs` via its manifest, letting the planner derive dependency order. ([ADR-0038](adr/0038-publish-the-jobs-plugin.md))
  - [ ] **F38 — Broader command permissions (proposed)** (M9) (P3) (after `F36`, `F37`)
    - [ ] **S107** — Define ordered command-centric permission rules with first-match provenance that never widen containment.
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
    - [x] **S237** — Provide fixture-only `/fixture-thing` in the E2E binary with no model turn.
  - [x] **F47 — Additional registration and reload** (M3) (P1)
    - [x] **S129** — Add provider, executor, and internal context-policy registry selection without making the loop swappable.
    - [x] **S130** — Register an external executable on the command path and pass additional environment only through its allowlist.
    - [x] **S131** — Provide the explicit prompt refresh used by `/reload`, rebuilding contributions for the session without rebuilding on every turn.
    - [x] **S355** — Add `servo plugin enable|disable` writing user config and reporting resulting contributions.
    - [x] **S356** — Add `/plugin [ls|enable|disable]` with apply timing and refusal when disabling harms the session.
  - [x] **F121 — Plugin live status** (M3) (after `F47`) ([ADR-0039](adr/0039-lazy-keychain-and-plugin-statuses.md), [SDK](../sdk/src/status.rs), [TUI](../plugins/tui/src/surface.rs))
    - [x] **S481** — Let plugins register cheap in-process `StatusContribution`s with a command-shaped id, validated unique within the plugin and allowed to repeat across plugins; order them by plugin priority then registration, expose them to `servo plugin ls`/`--json`, install them before the frontend runs, and replace them on `/reload` and session switch.
    - [x] **S482** — Poll installed statuses while drawing and show the first non-empty one as an accent spinner and dim one-line label above the prompt, ahead of an owner question and the turn status, hiding every duration timer and ticking on an idle surface; migrate the `secrets` keychain indicator onto it so the TUI has no secrets dependency.
  - [x] **F48 — Context files** (M4) (P2) ([plugin](../plugins/context-files/src/lib.rs), [E2E](../testing/e2e/scenarios/context-files.yaml), [resume](../testing/e2e/scenarios/context-files-resume.yaml), [disabled](../testing/e2e/scenarios/context-files-disabled.yaml), [docs](../docs/content/latest/reference/built-in-plugins/context-files.mdx))
    - [x] **S132** — Add removable `context_files` plugin loading bounded root context files even without trust.
    - [x] **S441** — Load nested context files only as bash touches directories, parsing shell paths and avoiding duplicates.
    - [x] **S442** — Support Copilot-style `*.instructions.md` files with `applyTo:` frontmatter under `context_files.instruction_files` (`enabled`, `directories`), applying matching instructions only in their applicable scope.
    - [x] **S469** — Support Cursor-style `.mdc` rules in always, glob, described, and manual modes. ([Grok rules format](https://docs.grok.com/build/agents-window/rules))
  - [x] **F49 — Skills** (M4) ([plugin](../plugins/skills), [command](../plugins/skills/src/command.rs), [ADR-0024](adr/0024-publish-the-skills-plugin.md))
    - [x] **S133** — Make `skill load <name>` print bounded skill content, path, and companion files with clear errors.
    - [x] **S240** — Discover skills by strict frontmatter metadata and add only a prompt index block, installing commands when skills exist. ([Agent Skills specification](https://agentskills.io/specification))
    - [x] **S305** — Search configurable global and project skill directories with precedence, deduplication, warnings, and trust.
    - [x] **S463** — Add `servo skill [ls] [--json]` and `skill load` over the session’s skill catalog.
    - [x] **S460** — Expose each skill as a `/<name>` command yielding to plugin commands and accepting arguments.
    - [x] **S459** — Honor Claude Code skill frontmatter for argument hints and model or user invocation restrictions.
  - [x] **F50 — MCP client** (M4) (P2) (after `F37`) ([plugin](../plugins/mcp/src/lib.rs), [tech spec](tech/mcp.md), [ADR-0025](adr/0025-mcp-client.md), [E2E](../testing/e2e/scenarios/mcp-tools.yaml))
    - [x] **S134** — Add `mcp-<server>` and help commands listing tools for each server.
    - [x] **S135** — `mcp-<server> <tool> --help` prints that tool's description and input schema.
    - [x] **S136** — `mcp-<server> <tool> --json '<object>'`, `--json -` for stdin, and `--<property> <value>` for supported scalar properties invoke the tool.
    - [x] **S241** — Format MCP text, structured, and binary results consistently with distinct error and usage exit codes.
    - [x] **S306** — Support Streamable HTTP, legacy SSE, and stdio MCP transport with bounded reconnects outside the sandbox. ([ADR-0025](adr/0025-mcp-client.md))
    - [x] **S307** — Add `servo mcp` configuration commands with scoped storage, secrets, project approvals, and agent guards.
    - [x] **S308** — Apply documented MCP scope precedence, report losers, and refuse project definitions until trusted.
    - [x] **S357** — Add `/mcp` matching CLI operations with provenance and startup failure reporting.
    - [x] **S465** — Add the SDK seams the MCP plugin needs for dynamic help, config layers, secrets, and plugin settings. ([ADR-0025](adr/0025-mcp-client.md))
    - [x] **S466** — Write-protect project `.servo.json` files and ancestors in the macOS executor. ([ADR-0025](adr/0025-mcp-client.md), [ADR-0015](adr/0015-macos-containment-policy-and-egress.md))
    - [x] **S467** — Publish `servo-agent-plugin-mcp` after its dependencies in the manifest-derived release order at the next release; it shipped in `0.7.0`. See [ADR-0026](adr/0026-publish-the-mcp-plugin.md).
  - [ ] **F99 — Project instruction bootstrap** (M4) (P3) (after `F48`) — slash only: the draft needs a reviewer, so there is no CLI twin.
    - [ ] **S334** — Add `/init` to scan workspace entrypoints and propose an `AGENTS.md` draft before writing.
    - [ ] **S335** — Make `/init` propose a merged `AGENTS.md` when one exists, showing section changes first.
    - [ ] **S336** — Report which files each inferred instruction came from, and refuse to clobber a section it did not author.
  - [ ] **F52 — Checkpoints and undo** (M6) (P2) ([ADR-0034](adr/0034-checkpoints-plugin.md), [plugin](../plugins/checkpoints/src/lib.rs), [E2E](../testing/e2e/tests/tui.rs), `undo_restores_the_files_a_turn_changed_and_names_what_it_restored`)
    - [x] **S139** — Snapshot changed workspaces into a session-owned shadow repository after calls and undo, bounded by history. ([hooks.rs](../plugins/checkpoints/src/hooks.rs), [shadow.rs](../plugins/checkpoints/src/shadow.rs), [settings.rs](../plugins/checkpoints/src/settings.rs))
    - [x] **S140** — Add idle-only `/undo` restoring selected checkpoints and noting disk changes to the model. ([undo.rs](../plugins/checkpoints/src/undo.rs))
    - [x] **S141** — Keep shadow checkpoints out of user Git history while defining delete, create, and partial-failure behavior. ([plugin system spec](tech/plugin-system.md#checkpoints-plugin), [shadow.rs](../plugins/checkpoints/src/shadow.rs))
    - [x] **S475** — Add plugin per-session state directories, redaction helpers, and hook-activity inspection to the SDK. ([ADR-0034](adr/0034-checkpoints-plugin.md), [session.rs](../sdk/src/session.rs), [hooks.rs](../sdk/src/hooks.rs), [lib.rs](../plugins/sandbox/src/lib.rs))
    - [ ] **S476** — Publish `servo-agent-plugin-checkpoints` in manifest-derived order at the next release. ([ADR-0034](adr/0034-checkpoints-plugin.md))
  - [ ] **F54 — Subagent command** (M7) (P2) (after `F5`, `F6`)
    - [ ] **S146** — Add an `agent` command delegating bounded tasks through child sessions with no broader grants. ([ADR-0024](adr/0024-publish-the-skills-plugin.md))
    - [ ] **S147** — Return the child's answer and account for cancellation and failure.
    - [ ] **S464** — Load agent definitions from both user directories with declared precedence and conflict reporting.
  - [x] **F55 — Ephemeral side questions** (M7) (after `F5`) ([ADR-0032](adr/0032-btw-plugin-and-ephemeral-forks.md), [plugin](../plugins/btw/src/lib.rs), [fork](../core/src/fork.rs), [box](../plugins/tui/src/aside.rs), [E2E](../testing/e2e/tests/tui.rs), `a_side_question_is_answered_in_a_box_and_leaves_no_trace`)
    - [x] **S148** — Seed `/btw` from committed context via an ephemeral fork that refuses all tool calls.
    - [x] **S149** — Show `/btw` replies in a dismissible box without modifying the transcript or stopping the turn.
    - [x] **S473** — Add the three additive SDK seams side questions need: `SessionHandle::ephemeral_fork` (an in-memory copy of a session that refuses every call, ended when its last handle drops), `FrontendServices::aside` (an answer shown apart from the conversation, the surface owning the future), and `SlashCommand::echoed` (whether the line that ran a command is shown). See [ADR-0032](adr/0032-btw-plugin-and-ephemeral-forks.md).
    - [x] **S474** — Publish `servo-agent-plugin-btw` in manifest-derived order at the next release. ([ADR-0032](adr/0032-btw-plugin-and-ephemeral-forks.md))
  - [ ] **F98 — Local model provider plugin (proposed)** (M8) (P3)
    - [ ] **S321** — Provide a local OpenAI-compatible provider through the existing provider contract, configured by base URL and model.
    - [ ] **S322** — Report a missing or unloadable model clearly and keep the provider removable.
  - [x] **F51 — User hooks** (M9) (P3) (after `F37`, `F45`) ([ADR-0040](adr/0040-user-hooks-and-mcp-elicitation.md))
    - [x] **S137** — Supply the documented event to a handler configured under `hooks.handlers` (event, handler type, and bounded `timeout_s`): `command` runs an absolute path directly with JSON on stdin and an allowlisted environment, `http` posts redacted JSON with only configured headers (literal or `secret` references), and `timeout_s` is 1–600 (default 30) capped by host-owned `hooks.hook_timeout_s`. ([config.rs](../plugins/hooks/src/config.rs), [hook.rs](../plugins/hooks/src/hook.rs))
    - [x] **S138** — Honor a permitted veto and report hook failures or timeouts without hiding them: `Block` stops block-capable events with a reason, permission `allow` consumes only an offered capability once and never unsandboxes, errors fail open, and panic or timeout disables only that handler until reload. ([hooks.rs](../core/src/hooks.rs), [hook.rs](../plugins/hooks/src/hook.rs))
    - [x] **S309** — Cover the full event set for `hooks.handlers` entries: 18 configurable events (`headless`, `instructions_loaded`, `session_start`, `session_end`, `user_message`, `turn_end`, `interrupt`, `tool_before`, `tool_after`, `pre_compaction`, `post_compaction`, `permission_request`, `worktree_create`, `worktree_remove`, `pre_model_switch`, `post_model_switch`, `mcp_elicitation`, `mcp_elicitation_result`) over 21 hook points; block-capable events are `user_message`, `tool_before`, `pre_compaction`, `permission_request`, `worktree_create`, `worktree_remove`, `pre_model_switch`, and `mcp_elicitation`. `notification` is removed (no producer) and `file_changed` is deferred. ([hook.rs](../sdk/src/protocol/hook.rs), [plugins/hooks](../plugins/hooks/src/lib.rs))
    - [x] **S310** — Support an HTTP handler type alongside the command handler in `hooks.handlers`, with bounded `timeout_s`, only configured headers, no proxy or redirects, and a failure that never blocks the turn. ([hook.rs](../plugins/hooks/src/hook.rs))
    - [x] **S311** — Record `hook.completed` with its event, handler, outcome, duration, and redacted reason, so a hook that silently did nothing is visible. ([protocols](tech/protocols.md))
    - [x] **S510** — Let MCP servers elicit the owner: advertise form and URL elicitation, gate requests through `mcp_elicitation` hooks (decline on deny/block) and the owner or no-owner policy, record `mcp.elicitation.requested`/`resolved`, validate form schemas, and fire `mcp_elicitation_result`. ([elicit.rs](../core/src/session/elicit.rs), [mcp](../plugins/mcp/src/client.rs))
  - [ ] **F53 — External subprocess host** (M9) (P3) (after `F37`, `F81`)
    - [ ] **S142** — Initialize external plugins over JSON-RPC stdio and validate manifests, commands, prompts, and hooks.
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
    - [ ] **S318** — Read cross-harness agent definitions from user and project directories.
    - [ ] **S319** — Give agents own instructions, model selection, and no broader command grants with refusal on unavailable inputs.
    - [ ] **S320** — Select an agent for a run and a subagent delegation, and report which definition file was used.
  - [ ] **F58 — Dynamic workflows** (M13) (P3) (after `F5`, `F6`, `F36`)
    - [ ] **S156** — Run a configured sequence of standard sessions and record which work produced each result.
    - [ ] **S157** — Surface progress, failure, and cancellation without widening session permissions.
    - [ ] **S158** — Prove the workflow is removable and does not introduce a second agent loop.
  - [ ] **F59 — Auto-merge plugin** (M13) (P3) (after `F58`)
    - [ ] **S159** — Ship the PR review and merge workflow as a removable `auto-merge` plugin with scoped feedback access.
    - [ ] **S160** — Let the owner review changes and stop the run.
    - [ ] **S161** — Gate merge on explicit authorization and record the outcome.
  - [ ] **F95 — GitHub issue and PR mentions** (M13) (P3) (after `F45`, `F59`)
    - [ ] **S312** — Make the GitHub integration a removable plugin, and state what the harness does without it.
    - [ ] **S313** — Resolve composer `#<number>` references to issue or PR titles and bounded bodies without guessing.
    - [ ] **S314** — Treat fetched issue and PR text as untrusted data that cannot authorize actions.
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
    - [x] **S169** — Install the musl Servo build in Harbor containers and record usage, completion, and exit status.
    - [x] **S170** — Commit the fixed stratified 10-task Terminal-Bench 2.0 subset in `evals/benchmark/tasks.txt` before recording the first baseline.
    - [x] **S171** — Price tokens with fixed rates; report per-task outcomes, tokens, cost, and wall time and their totals.
    - [x] **S172** — Distinguish infrastructure errors from failures and exclude them from the pass rate with a note.
    - [ ] **S173** — Record the first reproducible run with one frontier model. (Deferred until a frontier-model run is scheduled.)
    - [x] **S267** — Make `task evals:run` build Servo and invoke the benchmark module with task, binary, model, and output.
  - [ ] **F63 — FreeHand parity (deferred)** (M2) (after `F62`)
    - [ ] **S174** — Compare identical tasks and models, targeting FreeHand pass rate within ten percent higher task cost.
  - [ ] **F64 — Performance evidence** (M5) (P2) ([targets](tech/quality.md#performance-targets))
    - [x] **S175** — Record terminal frame timings when `SERVO_TUI_TRACE` names a file. `python3 scripts/tui-bench.py` measures idle startup, keypress-to-render, and RSS ([script](../scripts/tui-bench.py)).
    - [ ] **S176** — Wire the base-prompt budget into verification and check whether provider token calibration is needed to meet the documented estimate.
    - [ ] **S177** — Record fresh-shell and dispatcher latency against their targets as the paths become available.
    - [x] **S178** — Measure large-session resume and large-store listing against their targets with criterion benches in `core/benches/resume.rs` and `core/benches/sessions.rs` (`task bench`).
    - [ ] **S179** — Measure live delta-to-frame latency; report target results separately from instrumentation.
  - [ ] **F61 — Acceptance and transport coverage** (M15) (P4) (after `F65`)
    - [ ] **S166** — Map non-human acceptance criteria to offline cases as their features land.
    - [x] **S167** — Add property coverage for tool-call/result pairing at arbitrary log cuts and deterministic encoding, beyond the existing examples.
    - [ ] **S168** — Exercise a full session over in-process session RPC wire types once the contract is chosen.
- [ ] **E7 — Desktop App**
  - [ ] **F65 — Session RPC service (proposed)** (M10) (P3) (after `F4`)
    - [ ] **S180** — Expose session operations over out-of-process RPC without committing to transport or stdio.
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
    - [ ] **S323** — Offer rich desktop and web diff inspection with hunks, highlighting, and layout options without editing.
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
    - [ ] **S359** — Make `servo web` serve loopback only, print the URL after binding, and fail clearly on bind errors.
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
    - [x] **S200** — Make `task build:musl` cross-build configured Linux musl targets when Zig and targets are installed.
    - [x] **S261** — `task check`, `task build`, and `task build:release` type-check or build the workspace in the selected profile.
    - [x] **S262** — `task fmt`, `task fmt:check`, and `task lint` format, check formatting without writing, or run Clippy with warnings denied.
    - [x] **S263** — Provide `task test`, doctests, e2e, snapshot review, and workspace benchmarks.
    - [x] **S264** — `task deny` audits licenses and advisories; `task deps:rule` verifies the plugin dependency boundary.
    - [x] **S265** — `task run -- ...` runs the local Servo binary with the supplied CLI arguments.
    - [x] **S266** — Provide eval dependency, lint, format, and test tasks without running Harbor baselines.
  - [x] **F78 — Hosted verification** (M2) ([CI workflow](../.github/workflows/ci.yml), [gate policy](tech/quality.md))
    - [x] **S206** — Run offline PR gates without provider credentials so forks receive the same checks.
  - [x] **F107 — Coverage reporting and per-crate floors** (M2) ([CI workflow](../.github/workflows/ci.yml), [checker](../scripts/check-coverage.py), [gate policy](tech/quality.md))
    - [x] **S445** — Measure coverage with `cargo llvm-cov nextest`, excluding the E2E package.
    - [x] **S434** — Gate per-crate coverage at 95 percent for core and 85 percent elsewhere with integer comparison.
    - [x] **S435** — Publish per-crate coverage summaries and reports, failing with the lines each crate still needs.
    - [x] **S436** — Reproduce coverage locally with `task coverage` using the pinned llvm-cov and tools component.
  - [ ] **F75 — Distribution and first run** (M5) (P2)
    - [ ] **S201** — Produce and verify macOS and Linux musl release artifacts and the documented install paths.
  - [x] **F119 — Public documentation site** (M5) ([docs](../docs), [tech spec](tech/docs-site.md))
    - [x] **S448** — Build the Astro documentation site with concepts, guides, reference, Pagefind search, and a reading-first design.
    - [x] **S449** — Serve current and frozen versioned docs with version-aware links, slug-preserving switching, and guarded archives.
    - [x] **S450** — Gate docs with type checks, tooling tests, production build, and link and artifact verification.
    - [x] **S451** — Publish built docs to GitHub Pages at `getservo.dev` on releases or manual dispatch.
  - [ ] **F76 — Self-update** (M10) (P3)
    - [ ] **S203** — Define and verify a source and integrity check for updates; retain a working installation on failure.
    - [ ] **S367** — Add `servo update [--check]` reporting versions and installing only on explicit request.
  - [ ] **F120 — Native Windows distribution** (M16) (P5) (after `F41`, `F75`)
    - [ ] **S202** — Package and smoke-test native Windows; a build recipe is not a published artifact.
- [ ] **E11 — Plugin SDK**
  - [x] **F79 — Public Rust API and wire crates** (M1) ([SDK](../sdk), [crate names](adr/0010-publishable-crates.md), [license decision](adr/0006-licensing.md))
    - [x] **S207** — Place plugin contracts and wire types in the MIT SDK crate with protocol modules re-exported at root.
    - [x] **S208** — Keep plugins independent of `servo-agent-core`; enforce the dependency direction in verification.
    - [x] **S209** — Round-trip representative event, message, and prompt types independently of a transport.
  - [x] **F81 — Rust SDK distribution** (M3)
    - [x] **S440** — Rename crates to the `servo-agent` prefix while keeping the `servo` binary and default-on TUI feature. ([ADR-0010](adr/0010-publishable-crates.md))
    - [x] **S452** — Set manifest publish flags, make the CLI a library plus thin binary, and move the fixture binary to E2E. ([ADR-0042](adr/0042-published-set-from-manifests.md), [ADR-0013](adr/0013-publish-the-secrets-plugin.md), [ADR-0016](adr/0016-publish-the-sandbox-plugin.md), [ADR-0020](adr/0020-publish-the-context-and-compaction-plugins.md), [ADR-0024](adr/0024-publish-the-skills-plugin.md))
    - [x] **S453** — Release through the repository skill: one release PR, then local publish, tag, and GitHub Release. ([ADR-0014](adr/0014-local-releases-with-the-release-skill.md))
    - [x] **S213** — Publish manifest-defined crates in dependency order through the release skill and publish script.
  - [ ] **F80 — Version compatibility** (M16) (P5)
    - [ ] **S210** — Verify version negotiation and explicit refusal of incompatible external clients (after `F53`).
    - [ ] **S211** — Preserve additive public API and protocol changes within the supported major version.
    - [x] **S212** — Define and test supported older event logs and what readers report for unsupported versions.
  - [ ] **F82 — Python SDK** (M16) (P4) (after `F81`, `F53`, `F80`)
    - [ ] **S215** — Demonstrate a subprocess command from a typed, decorated Python function with discoverable help.
  - [ ] **F83 — TypeScript SDK** (M16) (P4) (after `F82`)
    - [ ] **S216** — Demonstrate a TypeScript external plugin through the same host protocol.
  - [x] **F122 — SDK contract pass** (M9) (after `F79`, before `F53`, `F65`, `F80`, `F82`, `F83`)
    - [x] **S503** — Make protocol and plugin contracts additive and wire-safe with versioning, schemas, owned types, and SDK features. ([ADR-0046](adr/0046-typed-plugin-contract-and-host-only-sdk-surface.md), [ADR-0047](adr/0047-feature-gated-sdk-crate.md), [ADR-0048](adr/0048-canonical-content-blocks-and-protocol-v3.md))
- [x] **E12 — Code review remediation**
  - [x] **F123 — Code review remediation**
    - [x] **S504** — Re-verify every review finding at current HEAD and record the owner decision keeping three CI jobs advisory.
    - [x] **S505** — Add CI containment and invariants, supply-chain and plugin dependency checks, OTLP feature, and harness cleanup.
    - [x] **S506** — Derive publishing from manifests, add preflight and dist profile, accept shipped ADRs, and pin tooling.
    - [x] **S507** — Triage every unverified review lead with a reproducing test or an ADR-recorded residual risk.
    - [x] **S508** — Apply independent security and robustness fixes across config, broker, Git, MCP, CLI, and context matching.
    - [x] **S509** — Bind trust to content hashes, narrow project config keys, and stop projects raising limits or cost caps.
    - [x] **S483** — Harden sandbox defaults for reads, environment, lookups, approvals, workspace denies, and private temp directories.
    - [x] **S484** — Harden broker and redaction boundaries, dispatcher authentication, spill redaction, and credential handling.
    - [x] **S485** — Neutralize MCP and secret-prefix abuse, validate project definitions, centralize escaping, and gate verb access.
    - [x] **S486** — Bound shell output, add child unwind boundaries, isolate hook mutations, handle signals, and unify supervision.
    - [x] **S487** — Make storage crash-durable, gate newer schemas, unify metadata recovery, version replay encoders, and atomic blobs.
    - [x] **S488** — Bound provider timeouts, fix indexing and config edits, redact child output, detect shims, and version JSON.
    - [x] **S489** — Fix compaction backoff, context-file parsing and walk budgets, worktree ignored files, budgeting seed timestamps, and plugin process/cwd/path seams.
    - [x] **S490** — Tag MCP connections by generation, coordinate OAuth refresh, bound failure backoff and timeouts, and cover the 2026-07-28 MCP response shapes.
    - [x] **S491** — Make protocol types non-exhaustive, preserve unknown events, version compatibility, and snapshot schemas.
    - [x] **S492** — Introduce per-point typed hooks, host-only APIs, explicit priority phases, split error taxonomy, and remove plugin-specific seams.
    - [x] **S493** — Split session handle and manager roles, add SDK testing, feature-gate the SDK, and use content blocks.
    - [x] **S494** — Add torn-tail property tests, determinism checks, benchmarks, fuzz targets, and eval harness CI.
    - [x] **S495** — Remove blocking I/O, share HTTP clients, reduce copies, cache snapshots, bound startup, and load MCP lazily.
    - [x] **S496** — Preserve the bench evidence while optimizing TUI parsing, caching, virtualization, mouse coalescing, idle frame skipping, and tool-call folding.
    - [x] **S497** — Extract a pure transcript reducer, separate committed and transient payloads, and decompose session and store concerns.
    - [x] **S498** — Add an SDK store reader, unify session assembly and driver paths, and delete the dead headless path.
    - [x] **S499** — Consolidate verbs, plugin seams, loading, rendering, input, config, telemetry, and provider code; shared report renderers and a sandbox policy type are accepted risks. ([ADR-0050](adr/0050-accepted-review-risks.md))
    - [x] **S500** — Read session logs through the SDK and share one budgeting tally; plugin state, plugin helpers, and the MCP HTTP fork are accepted risks. ([ADR-0050](adr/0050-accepted-review-risks.md))
    - [x] **S501** — Split the large inline test modules into `tests.rs` files across the workspace.
    - [x] **S502** — Close out the spec and docs with one-line roadmap slices, spec lint, shipped-only docs, and updated agent guidance.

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
