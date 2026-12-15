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
[architecture](ARCHITECTURE.md) and topic specs under [`tech/`](tech/index.md)
own contracts, the [feature requirements](product/requirements.md) own
acceptance criteria, and the [ADRs](adr/index.md) record the decisions behind
them.

Milestones bundle features across components. A milestone closes when all of
its required features are complete **and** its exit gate has evidence.
Deliverables are organized as **Epic → Feature → Slice**. A checked slice has
evidence in the checkout; a feature or epic is checked when all its required
children are checked. An unchecked item is not necessarily planned for the
next milestone. **Proposed** means its scope or design is not committed.

`M`, `E`, `F`, and `S` IDs are unique within their type, not per parent. Keep
an ID when an item moves; do not recycle retired IDs. `S345` is retired, folded
into `S331`; the number is left unused rather than reused. Dependencies use these
IDs. Milestone numbers inside historical ADRs refer to the plan as it stood when
they were written, not to a live placement; [`adr/index.md`](adr/index.md) records
how they were mapped onto this plan.
[Deferred](#deferred) records owner decisions not to build something yet; it is
not a backlog.

Shipping an operation twice — a CLI verb and a registered slash command — is a
pattern applied where it pays, not a rule. It pays when the operation manages
something that outlives the session and that a frontend must reach without a
shell: plugins, MCP servers, automations, providers. There the pair is the
delivery, and the desktop and web surfaces reach the slash half through
`slash.run` (`S257`) instead of reimplementing it, so registration is the
contract and a TUI-only handler is not.

Most operations ship once. `run`, `serve`, `doctor`, and `update` are CLI verbs
with no slash counterpart; `/clear`, `/compact`, `/undo`, `/copy`, and `/btw`
are surface commands with no verb, because they act on the open conversation
rather than on stored state. `/theme` is a slash convenience over
`/config set theme <value>`: it lists the built-in palettes, switches live, and
persists the choice to user config, while `servo config set theme <value>` is
its CLI path. There is deliberately no `theme` verb, so the pair stays one
command wide. Duplicating everything at scale
would mean maintaining two inventories that drift, and most of the second one
nobody would type.

Every command on either surface carries its conventional aliases: `ls`/`list`,
`rm`/`remove`/`delete`, `exit`/`quit`. An alias is another spelling of the same
operation, listed in help rather than hidden, and required whenever the long form
is not the one people type.

Slices name the command, key, protocol method, event, or visible action
being delivered. Commands include their supported aliases, arguments that
change behavior, and exit or refusal conditions. Proposed work describes the
operation without committing to a command spelling or wire format that has
not been agreed.

## Milestones

M1 is the agreed MVP boundary. M2–M10 are proposed outcomes, not a strict
sequence. The milestone ID after each feature shows its primary home; only
features named under **Requires** are gate requirements. Other features can
land independently when their dependencies are ready.

- [x] **M1 — Terminal MVP.** Run a real coding task through the minimal harness. **Requires:** `F1`, `F2`, `F3`, `F4`, `F17`, `F18`, `F19`, `F21`, `F24`, `F25`, `F31`, `F32`, `F42`, `F43`, `F44`, `F45`, `F46`, `F60`, `F79`. **Exit gate:** record the session log and merge a real multi-file Servo change made entirely in the TUI; demonstrate offline that a plugin adds a command without core edits, a killed run resumes with its history intact, and headless runs work with the TUI disabled. Execution is local and unsandboxed at this gate. Jobs, request replay, and the benchmark baseline are not MVP requirements.
- [ ] **M2 — Measurable runs (proposed).** Explain a run and reproduce a benchmark. **Requires:** `F15`, `F22`, `F62`. **Exit gate:** replay a stored request byte-for-byte with a matching hash and record a fixed 10-task run with a frontier model, including outcomes, tokens, cost, and wall time. FreeHand parity (`F63`) is a separate target.
- [ ] **M3 — Trusted daily driver (proposed).** Run routine macOS coding tasks with containment and recoverable work. **Requires:** `F13`, `F33`, `F35`, `F36`, `F37`, `F52`. **Exit gate:** demonstrate a workspace task with a running job, an escalation that does not run until approved, and an undo that restores a checkpoint. Record the [habitual-use target](PRD.md#success-metrics) separately.
- [ ] **M4 — Extensible coding workflows (proposed).** Bring repository instructions, skills, external tools, and context controls to a session. **Requires:** `F10`, `F48`, `F49`, `F50`, `F53`. **Exit gate:** use those capabilities in a session without changing the agent loop. Web search and LSP are separate proposals (`F56`, `F57`).
- [ ] **M5 — Delegation and branching (proposed).** Start side work without losing parent context or widening permissions. **Requires:** `F5`, `F6`, `F7`, `F54`, `F55`. **Exit gate:** delegate and cancel work, ask a tool-free side question without mutating the parent transcript, and resume a durable fork independently. Worktree isolation (`F8`) and automatic worktrees (`F101`) are not required.
- [ ] **M6 — Shared desktop workspace (proposed).** Use the same stored sessions from desktop and CLI. **Requires:** `F65`, `F66`, `F67`, `F68`. **Exit gate:** start a session in one surface, resume it in the other, inspect its context and request history, and open a browser canvas without allowing two writers.
- [ ] **M7 — Portable execution (proposed).** Run with supported Linux and container executors. **Requires:** `F39`, `F40`. **Exit gate:** on each backend, demonstrate a run with workspace containment, interrupt, and resume. Native Windows (`F41`) follows separately.
- [ ] **M8 — Web and editor access (proposed).** Drive the harness from a browser and an ACP editor client. **Requires:** `F71`, `F72`, `F73`. **Exit gate:** send a turn, inspect the result, and interrupt a turn from each client. This is separate from the desktop browser canvas.
- [ ] **M9 — Reviewable automation (proposed).** Run repeatable workflows through standard sessions. **Requires:** `F36`, `F58`, `F59`. **Exit gate:** show a recorded workflow outcome and a PR run that the owner can review and stop, with no merge without explicit authorization. Local automations (`F100`) follow separately and need their own ADR first.
- [ ] **M10 — Deferred capability plugins (proposed).** Revisit spend limits and automatic compaction once the daily driver is in use. **Requires:** `F10`, `F11`, `F12`. **Exit gate:** enable context compaction and spending limits as plugins and show the loop, transcript, and replay unchanged with both absent. Core keeps no default cap and no automatic compaction.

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
    - [x] **S411** — Create a session's directory and identity at its first message rather than at `open`, and remove the
      directory on a clean close if nothing was recorded: a surface that was opened and left, a `/new` that was
      abandoned, and a headless run that said nothing all leave no session behind, while a run killed before it says
      anything leaves one the next `open` removes (`S410`)
  - [x] **F4 — Session control** (M1) ([actor](../core/src/actor.rs), [handle tests](../testing/testkit/tests/actor.rs))
    - [x] **S10** — Expose `SessionHandle::send`, `interrupt`, `wait_idle`, `snapshot`, and `subscribe`; queue turns, replay committed events after the requested sequence, and report dropped transient items.
    - [x] **S11** — Stop queued work on close, release subscribers, and report failed turns without treating partial output as success.
    - [x] **S12** — Apply `SessionHandle::set_model` between turns. Commit `model.changed` only after model resolution, and resume on the last model unless explicitly overridden.
    - [x] **S268** — Share `SessionManager::{create,resume,list,models,close}` across frontends, including open-time warnings and workspace-filtered listing.
  - [x] **F5 — Child session API** (M5) ([assembly](../cli/src/child.rs), [child scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S13** — Return a `Spawned` handle and first reply from `SessionHandle::spawn(ChildSpec)`; use `ask` for follow-ups and refuse reentrant calls into the waiting parent.
    - [x] **S14** — Record `child.spawned` and give the child a separate log and token, resolved model and workspace, and a hosted command grant no wider than its parent's.
    - [x] **S15** — Preserve depth and effective grants through resume; refuse a resume whose lineage cannot establish the grant.
  - [ ] **F6 — Nested cancellation and recovery** (M5) (after `F5`, `F32`)
    - [ ] **S16** — Propagate interruption to a child turn the parent is waiting on.
    - [ ] **S17** — Decide and verify which session reconciles descendants' orphaned work after a crash; never silently report it stopped.
  - [ ] **F7 — Durable user forks (proposed)** (M5) (after `F3`, `F5`, `F37`)
    - [ ] **S18** — Start an independent, resumable session from a completed turn without changing the source log.
    - [ ] **S19** — Show lineage and use the fork's own lock; verify resumed forks do not acquire broader grants.
    - [ ] **S20** — Define refusals for unsupported branch points and missing source records.
    - [ ] **S365** — `servo session fork <id> [--at <turn>]` starts the fork from a completed turn, defaulting to the latest, and ships with `/fork [turn]`; both name the source session and turn, refuse a turn the log does not have, and print the new session ID and how to reach it.
  - [ ] **F8 — Forked workspace isolation (proposed)** (M5) (after `F7`)
    - [ ] **S21** — Keep documentable boundaries between transcript forks and optional Git worktrees.
    - [ ] **S22** — Demonstrate isolated file changes without modifying or automatically deleting the source workspace.
  - [ ] **F101 — Automatic worktrees** (M5) (after `F8`)
    - [ ] **S341** — Detect a Git workspace or an existing worktree, and report the main checkout, the current branch, and whether another session already holds that branch, without writing outside the worktree.
    - [ ] **S342** — `servo run --worktree` creates a per-session worktree on its own branch under a configurable root, opens the session there, and records the path so resume reattaches instead of creating a second one.
    - [ ] **S368** — `/worktree [new|list|remove]` covers the same three operations from the TUI, showing the current worktree, its branch, and any unmerged commits or dirty files before a removal is offered.
    - [ ] **S369** — `/branch [name]` reports, creates, or switches the session's Git branch in place, refusing a switch that would strand uncommitted work and naming the worktree and upstream it settled on. Switching a branch never changes the transcript, and a session started with `--worktree` gets its own branch rather than the main checkout's.
    - [ ] **S343** — Remove a session worktree only on explicit request: report unmerged commits and dirty files first, and never force-remove.
    - [ ] **S344** — Show the worktree and branch in the session view and `servo session ls`, so it is always clear which checkout a session edits.
  - [ ] **F9 — Alternate providers** (M4) (after `S129`)
    - [ ] **S23** — Run a session through an Anthropic Messages provider plugin.
    - [ ] **S24** — Run a session through an OpenAI Responses provider plugin.
    - [ ] **S25** — Verify each provider is a deterministic encoder and does not replace the canonical transcript.
  - [ ] **F10 — Model-managed context** (M4) (after `S129`)
    - [ ] **S26** — Report use and model limit with `context usage`; include a bounded meter in tool results.
    - [ ] **S27** — Use `context drop <ids>` to exclude selected messages through a `context.edit` event, not by deleting their log records.
    - [ ] **S238** — Use `context summarize <ids> --text` to replace selected messages in the model's view while preserving the original events.
    - [ ] **S239** — Use `context pin <ids>` to protect context and support reversing a pin through an `unpin` edit; the unpin command spelling is open.
    - [ ] **S28** — Apply edits through `ContextPolicy` both live and on replay; the same committed edits produce the same model view after resume.
  - [ ] **F11 — Compaction plugin (proposed)** (M10) (after `F10`)
    - [ ] **S29** — Wrap the edit-applying policy with a summarizing child session inside a removable plugin; automatic compaction is off by default and a build without the plugin never compacts.
    - [ ] **S366** — `/compact` summarizes the current session on demand through the same policy as `S29`, reports what it replaced and roughly what it saved, and refuses instead of discarding turns when the summarizer fails.
    - [ ] **S30** — Preserve pinned context and expose the resulting edits for inspection.
  - [ ] **F102 — Prompt caching** (M3) (after `F10`)
    - [ ] **S346** — Keep the cached prefix byte-identical across turns: the system prompt, command index, and tool schema come first, and volatile values (clock, cwd, session and request ids, per-request nonces) never enter it. Prove stability by hashing the prefix across two consecutive turns.
    - [ ] **S347** — Place explicit cache markers where a provider requires them, within that provider's limit, advancing them as the transcript grows and retiring the oldest without disturbing the ones after it.
    - [ ] **S348** — Declare caching per endpoint and model profile in `providers.<name>`, never guess per request: a prefix-caching provider sends nothing extra, a marker-requiring one gets markers, one without caching sends neither and records the cost it actually pays.
    - [ ] **S349** — Read cache-read and cache-write tokens from the reply onto the usage event, and report hit rate and discounted cost through `/cost`, `/usage` (`S328`/`S330`), and headless JSON (`S292`).
    - [ ] **S350** — A miss changes cost and latency only, never what the model reads: no turn's content, ordering, or tool behavior depends on whether the cache hit.
    - [ ] **S351** — State the cache consequence of anything that rewrites the prefix. Compaction (`F11`), when that plugin is installed, summarizes where it invalidates the smallest suffix, `/reload` says it is a full invalidation, and an `encoder_version` bump is reported rather than silently repricing the session.
  - [ ] **F12 — Budgeting plugin (proposed)** (M10) (after `F10`, `F15`)
    - [ ] **S31** — Price input and output tokens with `providers.<name>.pricing` and report totals per session.
    - [ ] **S32** — Stop further turns or requests at the limits the owner configures. The plugin supplies no cap of its own, so an install that configures none is unbounded.
    - [ ] **S33** — Stop via `TurnStart` or `ModelRequest`, record `turn.finished` with the budget reason, and return reserved headless exit code `4` instead of model-error exit `1`.
    - [ ] **S373** — When the owner turns it on, restate the remaining budget to the model periodically (every turn or every N turns, as configured) so it can adapt, delivered as an ordinary message in the transcript rather than out-of-band state, and never by rewriting earlier turns.
    - [ ] **S328** — `servo usage [--session <id>] [--since <date>] [--json]` reports turns, requests, tokens, and cost from stored records; with no session selected it aggregates every stored session by model and day. It never contacts a provider.
    - [ ] **S329** — Make the scope of the report explicit in its first line: inside a session the default is that session, outside one the default is the whole local history.
  - [ ] **F13 — Secrets plugin** (M3)
    - [ ] **S34** — Resolve provider credentials from the OS keychain without exposing secrets to commands or diagnostics.
    - [ ] **S273** — Store and retrieve named secrets, including provider API keys and MCP OAuth tokens, in the OS keychain; never write a secret value to config, a session log, or diagnostics.
    - [ ] **S274** — Detect common secret formats in command output, tool results, and attached content and redact them before the model sees them, reporting that a redaction happened without printing the value.
    - [ ] **S275** — Keep storage and redaction in a removable plugin and document what is not covered when it is disabled.
  - [ ] **F14 — Image and document inputs** (M6)
    - [ ] **S35** — Accept `ContentPart::Image`, store its media type and blob reference with the session, and restore it on resume.
    - [ ] **S36** — Deliver images through an encoder that supports them; report unsupported inputs explicitly.
    - [ ] **S276** — Accept PDF documents as input, store the media type and blob, and deliver them through an encoder that supports them or report the unsupported case explicitly. Notebook (`.ipynb`) input stays deferred.
  - [x] **F15 — Request and response records** (M2) ([session](../core/src/session.rs), [blob tests](../testing/testkit/tests/loop.rs))
    - [x] **S37** — Record encoder version, message IDs, prompt hash, parameters, and body fingerprint in `model.request`, including hook changes but excluding authorization headers.
    - [x] **S38** — Write the parsed reply blob before `model.response` cites it, without claiming it is the raw provider wire response.
  - [x] **F16 — Opt-in operational tracing** (M2) ([telemetry](../core/src/telemetry.rs), [telemetry tests](../core/src/telemetry.rs))
    - [x] **S39** — Export `servo.session`, `servo.turn`, `gen_ai.chat`, `servo.tool.bash`, `servo.command`, and `servo.hook` spans to `telemetry.otlp.endpoint`.
    - [x] **S40** — Export nothing without a configured collector; omit message content unless `telemetry.otlp.include_content` is enabled, and exclude credentials even then.
    - [x] **S41** — Continue the session with a bounded warning if the exporter fails.
  - [ ] **F104 — Local diagnostic log** (M2) (after `F16`; the `servo doctor` status surface is deferred to `F90`)
    - [x] **S374** — Write `~/.servo/logs/servo.log` at the configured level, applying the same redaction rules as OTLP export: no credentials, and no message content unless content logging is explicitly enabled. ([logging](../core/src/logging.rs), [logging tests](../core/src/logging.rs))
    - [x] **S375** — Rotate the log daily, keep 7 files, and delete the oldest. A log that cannot be written degrades to no file with one warning and never fails a turn.
    - [ ] **S376** — `servo doctor` reports the log path, its current size, and when it next rotates, so a failed run has one place to look.
  - [ ] **F87 — Reasoning effort control** (M4) (after `F2`, `S12`)
    - [ ] **S277** — Keep one reasoning level per turn in the canonical transcript and encode it in the provider's own field (`reasoning_effort` or a thinking budget), omitting it when the model has no such control. Selecting a level never changes the transcript.
    - [ ] **S278** — Use `servo run --effort <level>` and `servo run --thinking <level>` for a new or resumed run; both spellings set the same stored level, and a level the resolved model does not support is refused with the supported set.
    - [ ] **S279** — Carry the level across resume, apply a mid-session change only between turns, and commit it after the encoder accepts it.
    - [ ] **S280** — `/effort [level]` and `/thinking [level]` show or change the session level from the TUI, refuse during an active turn, and report the effective level in the status line.
    - [x] **S391** — Carry reasoning as its own event rather than as text, so a surface can say the model is thinking instead of inferring it from silence; the decoder reads the provider's reasoning field (`S394`), so a stream that carries one surfaces it and a provider that sends none emits none, and the encoder proves the kind is not folded into `model.delta`. The surface fills its thought line separately (`S396`).
  - [ ] **F88 — Turn steering** (M3) (after `S10`)
    - [ ] **S281** — Add a core operation that delivers input to the running turn as steering, distinct from queueing the next turn, and record it so a resumed session reproduces the same model view.
    - [ ] **S282** — Reject steering once the reply is committed and report whether a given input was steered or queued.
- [ ] **E2 — CLI**
  - [x] **F17 — Setup, configuration, and help** (M1) ([args](../cli/src/args.rs), [config](../core/src/config/mod.rs))
    - [x] **S42** — Load user config from `~/.servo/config.json` (`SERVO_HOME` changes the directory; `SERVO_CONFIG` changes the file). Apply workspace `.servo.json` layers, `SERVO_MODEL`/`SERVO_BASE_URL`/`SERVO_API_KEY_ENV`, then CLI model flags. Use the stored workspace on resume.
    - [x] **S43** — Refuse project overrides of provider endpoint, API, header, and key-source settings, sandbox and telemetry settings, `bash.env_strip`, and `plugin.<id>.disabled`. Report the file, key, and remedy.
    - [x] **S44** — Resolve a model and its endpoint before starting a task; fail early on missing configuration or credentials.
    - [x] **S45** — Show the short command index with `servo --help`, `servo -h`, or `servo help`.
    - [x] **S217** — Give topic help through `servo help <command> [subcommand...]` or that command's `--help`/`-h`; cover `run`, `session`, `session ls`, `session resume`, `session inspect`, `session inspect request`, `plugin`, and `plugin ls`.
  - [x] **F18 — Headless execution** (M1) ([runner](../cli/src/run.rs), [entry point](../cli/src/main.rs))
    - [x] **S46** — Run `servo run <task|->` headlessly; `-` reads the task from stdin. Print the final answer to stdout, diagnostics to stderr, and return `0` on completion, `1` on runtime failure, `2` on usage/config error, or `3` on interruption.
    - [x] **S47** — With `servo run --json <task|->`, reserve stdout for JSON lines and leave diagnostics on stderr.
    - [x] **S48** — Use `servo run [-r|--resume[=ID]] <task|->` to continue an explicit or latest workspace session; preserve the stored model unless overridden.
    - [x] **S49** — Run without invoking a TUI frontend, even when that plugin is disabled.
    - [x] **S218** — Use `servo run --no-stream <task|->` to request a complete response instead of SSE deltas.
    - [x] **S397** — Draw the reply as it arrives: each `model.delta` reaches the answer stream as text, so a live run shows the answer growing while the turn is still going, and a round's end closes the line it left open so a two-round turn reads as two. `--no-stream` draws the same text once, when the turn ends. The reply carries no markdown or syntax chrome in either mode, because a line already on the terminal cannot be restyled (`S387` tints the block around it, not the answer). `--json` records the same deltas and the same final reply whichever mode is asked for, and a reply that already streamed is not drawn a second time when the turn's answer lands.
    - [x] **S219** — Use `servo run -q <task|->` or `servo run --quiet <task|->` to suppress progress without suppressing failures.
    - [x] **S220** — Use `servo run -m <model> <task|->` or `servo run --model <model> <task|->` to select a configured model for a new or resumed task.
  - [x] **F19 — Session discovery and interactive entry points** (M1) ([sessions](../cli/src/sessions.rs), [manager](../cli/src/manager.rs))
    - [x] **S50** — `servo session [ls] [--all] [--json]` lists workspace sessions newest first with title, activity, and status. `--all` includes other workspaces and their paths; `--json` emits one complete record per line. Omitting `ls` lists by default.
    - [x] **S51** — `servo session resume [id]` opens the newest local session or a unique ID/prefix in the terminal. Report ambiguity, a writer lock, or a disabled TUI rather than picking another session.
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
  - [ ] **F23 — Session library** (M5) (after `F19`, `F37`)
    - [ ] **S60** — `servo session export <id> [--out FILE]` writes a read-only transcript without changing its source session, and `servo session search <query>` searches within a workspace; both ship as `/session export [--out FILE]` and `/session search <query>` in the TUI.
    - [ ] **S61** — `servo session rename <name>` and `servo session archive|unarchive` ship with `/rename` and `/session archive|unarchive`; archived sessions stay on disk and are hidden from default listings, and both surfaces report where the session went and how to bring it back.
    - [ ] **S283** — `servo session delete <id>` ships with `/session delete <id>`; removal happens only on an explicit request naming the session, shows exactly what is removed, refuses without a typed confirmation of that name, and never runs through an automatic retention policy.
    - [ ] **S284** — `servo session search <query>` covers prompt history across sessions and reports each match with its session, turn, and timestamp when the query reaches beyond prompt text.
  - [ ] **F86 — Surface entry points** (M6) (after `F46`)
    - [ ] **S269** — Each surface is a command, never a flag, config key, or slash command: bare `servo` opens the TUI, `servo app` opens the desktop app, and `servo web` runs the web app locally (`S359`). `servo session resume` stays on `tui`. A surface the build does not link, or a plugin the configuration turned off, is reported with that reason and its fix instead of starting a different surface, and an unknown surface is a parse error rather than a runtime refusal.
    - [ ] **S358** — `servo app` launches the desktop app against the current workspace and reuses the session store the CLI uses; a build without the desktop surface or a missing OS runtime dependency is reported with its fix rather than failing obscurely.
  - [ ] **F105 — Command surface conventions** (M6) (after `F89`)
    - [ ] **S377** — Every CLI verb and slash command carries its conventional aliases — `ls`/`list`, `rm`/`remove`/`delete`, `exit`/`quit` — resolved to the same operation and listed in that surface's help rather than hidden.
    - [ ] **S378** — One inventory test enumerates every CLI verb and slash command with its aliases and help line, so a command added without either fails CI instead of shipping an undocumented spelling.
  - [ ] **F89 — Configuration commands** (M4) (after `F17`)
    - [ ] **S285** — `servo config get <key>`, `servo config set <key> <value>`, `servo config list [--json]`, and `servo config unset <key>` read and write user config. Every key is writable there, including the user-only keys `S43` forbids in a project override; the command never writes a `.servo.json`.
    - [ ] **S286** — Accept `-c <key>=<value>` as a per-invocation override. Unknown or misspelled keys are already rejected unconditionally by the config schema, so this slice adds no strict-mode flag.
    - [ ] **S287** — Report which values changed for this run, which apply to a new session, and which need a new process.
    - [ ] **S325** — `servo config edit` opens the user config in `$VISUAL` or `$EDITOR`, validates the result on save, and reports a nonzero editor exit without overwriting the file.
    - [ ] **S352** — `/config get|set|list|unset` reads and writes the same user-config keys from the TUI, including the user-only keys `S43` forbids in a project override, and names whether a change applies now, to the next session, or after a restart. A value that would alter the running executor or provider mid-turn is deferred to the next turn rather than applied silently.
  - [ ] **F103 — Provider management** (M4) (after `F9`, `F13`, `F89`)
    - [ ] **S360** — `servo provider [ls|show|add|remove|test]` lists the providers the config resolves, shows one provider's API, endpoint, key source, and models without printing a secret, and adds or removes one by writing `providers.<name>`.
    - [ ] **S361** — `/provider [ls|show|add|remove|test]` gives the surface the same operations as `servo provider`, including which provider and model the current session is running and whether a change needs `/reload` or a new session.
    - [ ] **S362** — An added provider's API key goes to the secrets plugin (`S273`) and never to config; the provider reports its key source (keychain, environment, file) and `test` reaches the endpoint once, reporting a bad key, a bad URL, and an unreachable host as distinct results.
    - [ ] **S363** — Refuse a provider the running build has no implementation for, or a name that collides with a configured one, rather than storing a definition nothing can load.
    - [ ] **S364** — `/model` lists models grouped by the configured providers and marks the one in use; a model belonging to a provider added this session is refused with the `/reload` or new-session step that would make it selectable, rather than failing to resolve.
  - [ ] **F90 — Environment diagnostics** (M3)
    - [ ] **S288** — `servo doctor [--json]` checks the install, resolved config and its sources, credential presence (never values), workspace trust, terminal capability, and Git, and returns a nonzero status when a check fails.
    - [ ] **S289** — Print a bounded, credential-free diagnostic bundle suitable for pasting into a bug report.
    - [ ] **S326** — `/changelog` shows the changelog for the running version and reports when the installed changelog is missing rather than showing an empty view.
    - [x] **S372** — `servo --version` (and `-V`) prints `0.1.0 (aarch64-apple-darwin)`: the version first, so a script can compare it, then the build target, without resolving config or credentials. It exists without a subcommand so scripts can probe an install. `/changelog` and `servo doctor` report the same version string.
  - [ ] **F91 — Headless run contract extensions** (M3) (after `F18`)
    - [ ] **S290** — `servo run --max-turns <n>` sets the turn limit the budgeting plugin (`F12`) enforces for that run: the plugin stops at it through its own hook, records the budget reason, and returns reserved exit code `4` instead of a model error. With the plugin absent the flag is refused rather than becoming a core cap (after `F12`).
    - [ ] **S291** — `servo run --no-session` runs without persisting a session and refuses to combine with `--resume`.
    - [ ] **S292** — Return a structured final result validated against a supplied schema, failing with a distinct exit code when the answer does not satisfy it.
  - [ ] **F100 — Local automations (proposed)** (M9)
    - [ ] **S337** — Define an automation as a schedule plus a durable prompt that wakes an existing session with its context, stored as inspectable plain data rather than hidden state.
    - [ ] **S338** — Support recurring and one-time triggers with enabled/disabled state, and show the last outcome and the next run time.
    - [ ] **S339** — Provide `servo automation list|add|remove|enable|disable|run` and `/automation [ls|add|remove|enable|disable|run]`, and record every run as an ordinary session event so it can be reviewed and stopped.
    - [ ] **S340** — Bound execution: an automation cannot widen permissions, cannot exceed the limits the owner configured, including those the budgeting plugin (`F12`) enforces when it is installed, and reports a missed run (host asleep, `servo` not running) instead of skipping silently. Requires an ADR, because waking sessions on a timer borders the excluded always-on service.
- [ ] **E3 — TUI**
  - [x] **F24 — Interactive terminal baseline** (M1) ([TUI](../plugins/tui/src), [PTY tests](../testing/e2e/tests/tui.rs))
    - [x] **S62** — Start a removable ratatui frontend that renders streamed Markdown and highlighted code.
    - [x] **S63** — Persist input history in `~/.servo/history` (or `SERVO_HOME`); Up/Down recall it at the prompt's first/last line and move within multiline input otherwise.
    - [x] **S64** — Show tool description, command, live output preview, exit status, and duration. Ctrl-O expands captured output, including output spilled to a file. How much of a block is drawn is `tui.commands` (`S384`), and the summary carries a nonzero exit code and the duration. A finished command and its output fold to one clipped row each with a dim `(+ N lines)` count, and live blocks clamp to a height cap (`S433`). The capture's path stopped being drawn (`S406`): a keyboard route to the whole output (`S406`) costs the summary nothing, a path in the middle of a row costs it the cells the summary is for.
    - [x] **S65** — Display the model on the status row and the working directory and branch on the title row (`S380`); keep scroll position and reflow on resize, freezing the rows on screen and counting new rows below while scrolled off the bottom (`S433`). The keys that move the view are the wheel, PageUp and PageDown, Shift+Arrow and Ctrl+Shift+Arrow (`S405`), and the mouse is captured because the alternate screen has no scrollback behind it. The session ID moved to the exit hint (`S66`), and usage has no home on a row until the protocol carries a context window.
    - [x] **S66** — Restore the terminal and print a resume hint on exit.
  - [x] **F106 — Surface visual system** (M1) (`sdk/src/palette.rs`, `plugins/tui/src/palette_style.rs`, `view.rs`, `neonchalk.rs`; `spec/DESIGN.md`)
    - [x] **S379** — Draw every terminal surface from one role table: thirteen roles with a dark and a light set, a 16-colour floor, and detection from `COLORTERM`, `SERVO_THEME` and `NO_COLOR`, so the prompt, the transcript, the code blocks and `servo run` agree on what a tone means. Choosing among palettes stays `S75`.
    - [x] **S380** — Fill the title row with the working directory (`$HOME` folded to `~`) and the branch behind a `⤷`, both in the metadata tone so the row carries no accent of its own, and the status row with the model on the left and the keys on the right; a row that does not fit drops a whole group from the front rather than clipping mid-word.
    - [x] **S381** — Draw a turn as the submitted words behind a `◆` in the user's tone on a band that is its own words and no row of pad — one blank page row above and below it, like every other block, with a cell of band between the edge and the mark — so a turn reads as a block rather than as another line; the band is a grouping hint (`#26222d` on dark) rather than a surface, and stays distinguishable from the page and from the selected fill.
    - [x] **S382** — Dock turns sent while another runs above the field under a `Queued Messages` heading: the two that run next behind an orange `◆` on the same band, then `+ N more`.
    - [x] **S383** — Draw the composer as a rounded frame in the dim tone, with a `→` on its last row reporting what Enter will do: dim when empty, the steer tone when it starts a turn, the queued tone with `queue` before it while a turn runs.
    - [x] **S384** — Draw a command block at `description`, `command` (the default) or `output`, set by `tui.commands` and overridden per run by `--commands LEVEL`, because the transcript is for reading rather than for keeping every line of output. A finished block still folds to the compact rows `S433` describes, and `Ctrl+O` recovers the whole command and output.
    - [x] **S385** — Open the command-name list as part of the field: the field's own top edge becomes the seam, the rows are one tone, the typed part is bold rather than tinted, and the picked row takes a filled background and a marked left edge.
    - [x] **S386** — Highlight a fenced block in the author's editor scheme: thirteen groups with keyword italic and `storage.type` under keyword, regex left at the scheme's violet, and no hues at all on a frame with no colour.
    - [x] **S387** — Draw `servo run`'s block in the same roles, resolved per stream so a redirected or `NO_COLOR` stream carries no escape, and tint the run's command, failure and hint lines with the tone each already had a word for.
    - [x] **S388** — Show a running command with a four-frame wedge (`◜◝◞◟`) stepping every other 60ms tick in the accent tone, settling in place to `✓` in the mark's green, `✗` in the alert tone or `■`, so the only motion on the surface is what is actually moving. A failed call carries its code in parentheses after the mark (`✗ (exit 101)`).
    - [x] **S392** — Space every block the same way from one place: exactly one blank page row between any two blocks — a turn, a reply, a command and its result all get the same single row — so the transcript can be skimmed rather than read, and a per-block tweak cannot drift from the rule. The band is the turn's words and contributes none of that row.
    - [x] **S393** — Open a reply on the column the turn's `◆` sits in with a wedge that settles to a filled `●` when the turn ends, and put the turn's thought above the body as one dim italic line naming its measured duration (`Thought for 1.5s`) once it is over. The line's body is filled from the reasoning event (`S396`), and a provider that sends none leaves it duration-only, so the slot is never drawn with words that did not arrive. The body collapses to the heading alone as soon as the thought window closes and comes back on `Ctrl+O` (`S433`).
    - [x] **S398** — Draw no mark for a reply that said nothing: the mark precedes words, so a turn with an empty body draws no row of its own rather than a lone ring that reads as a reply that failed to draw, and a block that drew nothing takes no blank row either. The check is on the reply's text rather than on whether a turn happened, so a turn that only ran commands keeps its command blocks.
    - [x] **S403** — Give every note the mark that names it and keep amber for warnings: `~` is a remark about the machine's own working — a child session started, a leftover command stopped — in the metadata tone, `?` is the surface waiting on an answer in the accent because it blocks the turn, and `!` in the warn tone is a problem the surface carried on past, so one mark reports the problem and the tone reports how bad. All three are ASCII and one cell, which the East Asian Ambiguous `·` they replace was not, and a turn a plugin stopped is a failure block naming the plugin and its reason rather than a debug rendering of the stop.
    - [x] **S402** — Mark the command in a line that names what to type: the parting `Resume with: servo session resume <id>` puts the command and the id in one accent span and leaves the words around it plain, because the one thing a reader has to copy should not be the least marked thing on the line. The shape is the rule rather than the sentence — the thing you type is the accent, wherever the surface says it — and it is drawn by one function on each side (`plugins/tui/src/notice.rs`, `cli/src/style.rs`) from the no-colour decision those two already take, so a pipe, `NO_COLOR`, a `dumb` terminal or a test binary still gets the plain sentence and nothing wraps or splits the id.
    - [x] **S401** — Colour the marks that name the workspace one tone: the title row's `⤷`, a command's `$` and the settled reply's `●` take the accent, so the tone a reader learns from the `$` is the tone the branch and a finished turn wear. The spinner's wedge settles into the same ink it turned in, and the branch's glyph stays the only saturated cell in a row whose path, name and counts are metadata.
    - [x] **S400** — Say a failure the way the run says it: `!` in the alert tone in the mark column, `Error:` and what failed beside it, and `Hint:` with the next step under it in the metadata tone at the body's column, so one reading of the two words serves both surfaces. A note is not a failure. The turn whose line did not run takes the alert tone on its `◆`, set on the turn's own block by the call that prints the failure rather than read from the block beneath it.
    - [x] **S399** — Put every mark on the surface in one column: `$` and `↳` sit in the cell the turn's `◆` and the reply's `●` sit in, with their bodies in the cell after it, so no block hangs off the left edge and the transcript has one edge rather than one per block type. `↳` replaces `>` as the command's continuation mark, because a line that comes down and turns away is the title row's `⤷` one step in, and the column is one constant every block derives its inset from so a further block type cannot drift.
    - [x] **S404** — Say what the surface is doing on a fixed readout row directly above the prompt and keep saying it: the
      four-frame spinner at the accent tone with one word beside it at the metadata tone — `stopping` and `retrying,
      attempt N` in the warn tone — reserved even while idle as a blank row so the transcript never shifts, and sticky
      above the relative completion list so it is there whatever row the reader has scrolled or frozen to (`S433`). A
      word alone is a label that happens to be there; a word that is also turning is a surface at work, and a transcript
      scrolled away from a reply otherwise looks like a surface doing nothing. Which words those are, and what they say,
      is `S415`.
    - [x] **S409** — Lead the status row with the model and make its right side one `control_hints` component: up to three
      key-and-verb pairs chosen from what the surface is currently answering — a picker or a menu open teaches the keys that
      move and close it, a bare field teaches `Shift+Enter newline` and `Ctrl+O expand` and adds `Ctrl+Enter queue` only
      while a turn runs — so the row stops advertising `Enter steer` and `Ctrl+C stop` and instead teaches the keys a reader
      would not otherwise find. The set is a function of focus, not of a keystroke, so a hint cannot describe a surface that
      is no longer on screen, and a narrowing row sheds whole hints from the front rather than dropping the model
    - [x] **S410** — Settle a reply's mark as a filled `●` (U+25CF) rather than a hollow `∘`: the same solid block as the
      turn's `◆`, so the gutter's two marks read as the two ends of one exchange instead of a big mark for you and a small
      one for the model, and a hollow mark no longer reads as an outline of a state a settled reply is not in. A command's
      output starts in the body's column, so what a command printed and what a command was are one block with one left edge
    - [x] **S411** — Say a command's output the way the conversation is written: capitalised and without a full stop (*Model
      is currently set to `provider/model`*), the shared labels capitalised in both surfaces (`Error:`, `Hint:`, `Resume
      with:`), a bare `/model` naming the model the session is set to instead of opening the picker, `/q` as a second
      `/quit` alias, and `/help` drawn as a table with no header row — an empty header is not drawn at all — whose alias sits
      at the end of its summary so the name column stays a clean list of what can be typed
    - [x] **S405** — Move the transcript with the wheel (two rows), PageUp and PageDown (a screen), Shift+Arrow (a half) and
      Ctrl+Shift+Arrow (a row), freezing the rows on screen while scrolled up and counting new rows below (`S433`), and
      restoring the follow when the view reaches the bottom again or `Ctrl+End` is pressed, and capture the mouse on the
      alternate screen and give it back with the screen on every exit including the panic hook: there is no scrollback to
      reach behind the screen, so a wheel the surface does not take moves nothing
    - [x] **S406** — Expand the block the eye is on: `Ctrl+O` toggles the newest expandable block the transcript is showing
      — a command block or a finished reply thought, the newest one at the latest rows and an older one it has been
      scrolled back to — keeping one block expanded at a time, and Esc collapses it. While frozen, expansion refreshes the
      snapshot without moving the scroll position or the unseen count (`S433`). No block draws its capture's path: a path
      in the middle of a row spends the summary's cells on the file's name rather than on being the file, and the TUI
      keeps the path only so an expanded block can read it back
    - [x] **S407** — Grow the field upward and keep five transcript rows: every row a wrapped line needs comes out of the
      transcript down to that floor and out of the field past it, so a long prompt is written where it can be read and the
      context above it never disappears entirely
    - [x] **S408** — Set the title row's `⤷` one cell off the path instead of two: two cells is the gap between two groups,
      and a path and the branch it is on are one answer to one question
  - [x] **F25 — Interactive controls** (M1) ([slash commands](../plugins/tui/src/commands.rs), [frontend](../plugins/tui/src/frontend.rs))
    - [x] **S67** — Enter sends input; Shift-Enter, Alt-Enter, and Ctrl-J insert a newline, and Ctrl-Enter is the alternate submit (`S298`). A line beginning with `/` routes to a frontend command instead of the model.
    - [x] **S390** — Mark whether a turn is running on the turn itself rather than on a row of its own: the reply's first line carries the wedge and it settles to a filled disc (`S410`), so the surface reports the turn without spending a row and nothing shifts when a turn ends. The line the dock used to sit beside is gone (`S393`).
    - [x] **S389** — Ask a command's choice with one box the surface draws and moves, sized to the transcript it covers and drawn over it rather than beside it: the title carries the keys, each row is one line with its label left and a dim trailing column middle-truncated against the right edge and capped at a third of the row, the `date · model` detail sits beside the label and drops rather than dangling when it has no room, at most ten rows show with a `1–10 of 24` marker on the bottom edge, and the selection is one row behind a single bright left bar. `j`/`k` and Down/Up move, `Enter` and Space take, Esc dismisses. `/resume` puts the session id in the trailing column and `/model` is the same box, sharing its row with the completion list. A session with no title of its own reads `untitled session`, because the store has no summary to prefer.
    - [x] **S68** — `/help` lists the slash commands the frontend can actually route, including those installed by enabled plugins; help is not a model turn.
    - [x] **S69** — `/resume [id]` opens a stored session. With no ID, show the workspace session picker; on cancel or a locked session, keep the current session and report the lock inline.
    - [x] **S70** — `/model [provider/model]` chooses a model from a picker or accepts a configured model name. Refuse during an active turn, and keep the current model on resolution failure.
    - [x] **S224** — `/new` opens a fresh workspace session and switches only after it opens successfully.
    - [x] **S225** — `/quit` closes the current session and exits the terminal surface.
    - [x] **S226** — `/exit` is an alias for `/quit`, including the same cleanup and resume hint.
    - [x] **S227** — Match slash names case-insensitively and pass their arguments to the handler. For an unknown name, point to `/help` without sending anything to the model.
    - [x] **S270** — Ctrl-C or Esc interrupts the foreground model reply or command during a turn. At idle, Ctrl-C clears a nonempty prompt and exits only if it is empty.
    - [x] **S271** — Page Up/Down scroll the transcript; Ctrl-Home moves to the start and Ctrl-End returns to following new output.
    - [x] **S272** — Home/Ctrl-A and End/Ctrl-E move to line edges; Backspace/Delete and arrows edit or navigate; Ctrl-W deletes a word and Ctrl-U clears the prompt.
  - [x] **F110 — Reasoning stream** (M3) (`sdk/src/protocol/event.rs`, `core/src/provider/chat_completions.rs`, `plugins/tui/src/view.rs`; after `F87`)
    - This was a data gap rather than a design decision, and it was on this side of the wire: chat-completions streams reasoning beside the answer (`reasoning_content` or the provider's equivalent), and the decoder read only `content` and `tool_calls`, so the tokens were parsed past before any event existed. The decoder, the protocol, and the surface now each carry it (`S394`, `S395`, `S391`, `S396`), so a stream that reasons is drawn reasoning and a stream that does not is drawn a duration and nothing else. The reasoning is echoed back on the next request rather than only drawn, because a thinking-mode endpoint sent tools rejects a request that drops it.
    - [x] **S394** — Decode `reasoning_content` (or the provider's equivalent field) out of the chat-completions chunk, additively and defaulted, so a provider that sends none is unchanged and no text is invented where the stream is silent.
    - [x] **S395** — Carry the decoded reasoning as its own delta kind and its own event (`S391`), so a reader can tell a thought from an answer without inspecting the text, and the encoder round-trips a turn with no reasoning to the bytes it had.
    - [x] **S396** — Fill the thought line's body from the reasoning event: dim italic while it streams, collapsing to the one dim italic line with its measured duration when it ends (`S433` makes the collapse immediate and the body expandable on `Ctrl+O`). A provider that sends no reasoning keeps the duration-only form, and nothing is drawn that was not received.
  - [x] **F111 — A surface that shows it is working** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/compose.rs`, `plugins/tui/src/view.rs`; after `F110`, `S404`)
    - A long turn looked frozen: a model that was thinking, and a model whose command was out, drew the same still frame, because the surface only spoke once something had arrived. Nothing here needed a new event — a tool call already streamed as deltas and the tick loop already redrew every 60 ms — so the fix is what the surface draws from what it already had. It also settles what the words mean, since a readout that said `thinking` over a command a shell was running answered the wrong question.
    - [x] **S413** — Draw a tool call while the model is still writing it: its name the moment it arrives, its arguments as they land, the command parsed out of a half-written JSON string once the value is whole, and no word or output row, because a call that has not arrived may still change. The call the model then starts takes over the row it was written on rather than opening a second one, so a command appears where the reader is already looking.
    - [x] **S414** — Clock the wait instead of asserting that there is one: the phase's measured duration beside the readout's word, and the turn's total beside the model on the status row, both redrawn by the tick the surface already runs and both absent when the surface is idle. A number that advances is what tells a person watching a model that has emitted nothing that nothing is wrong.
    - [x] **S415** — Say what the model is doing rather than who is waiting: `thinking` while reasoning streams, `working` while an answer is written, `executing` while a command runs, with `writing` and `running` retired from the readout — a readout that said `thinking` over a command a shell was executing named the wrong participant. A command block keeps its own `running`, because that is one call reporting on itself.
  - [ ] **F112 — Chat Completions field coverage (proposed)** (M3) (`core/src/provider/chat_completions.rs`, `sdk/src/protocol/message.rs`; after `F2`, `F110`)
    - The rest of the base `/v1/chat/completions` surface that the encoder and decoders drop or parse past. Every slice is additive and defaulted the way `S394` is: an endpoint that does not send a field encodes and decodes exactly as it does today. Response identity (`S420`) serves `M2` measurement; the rest corrects what a real endpoint returns.
    - [ ] **S417** — Decode `usage.completion_tokens_details.reasoning_tokens` into `Usage` and `model.response`, so the status line and the thought line report tokens spent thinking beside the duration. A reply that carries no details leaves the field absent rather than zero.
    - [ ] **S418** — Decode `message.refusal` and `delta.refusal` as their own reply outcome: a refusal ends the turn with the refusal text the endpoint gave, never as an empty reply that stopped.
    - [ ] **S419** — Keep the error envelope's `type`, `code`, and `param` on `Error::Status`; stop retrying a 429 that is permanent (`insufficient_quota`), and surface `context_length_exceeded` as the over-limit signal `S26` reads. Retry stays kind-based; a permanent status gets its own kind.
    - [ ] **S420** — Record the served `model`, `system_fingerprint`, and `service_tier` with `model.response`: a fingerprint change is reported as a cache-prefix change, and a served model that differs from the requested one is named rather than assumed.
    - [ ] **S421** — Read `reasoning` and `reasoning_details` beside `reasoning_content`, and echo reasoning back in the shape the endpoint produced, declared per endpoint rather than sniffed per reply; an endpoint that sent none is sent none.
    - [x] **S422** — Decode the deprecated `function_call` shape and `finish_reason: "function_call"`, so an older vLLM, Ollama, or LM Studio reply executes its call instead of ending the turn with an unexecuted one.
    - [ ] **S423** — End the turn on an unenumerated ending (`content_filter` and any reason servo does not know) with a named warning instead of a silent empty stop, and refuse `n > 1` at encode time rather than dropping every choice but the first.
    - [ ] **S424** — Give `tool_choice`, `parallel_tool_calls`, `response_format`/`json_schema`, `strict` tool schemas, `max_completion_tokens`, `reasoning_effort`, and `seed` first-class knobs declared per endpoint, and refuse a knob the endpoint does not support or whose response servo discards (`logprobs`, `modalities`, `audio`, `web_search_options`) instead of sending it and ignoring the answer.
    - [ ] **S425** — Emit `developer` in place of `system` where an endpoint declares it, carry the per-message `name`, and encode image, audio, and file parts where the endpoint declares support — today an image part fails the whole turn at encode rather than degrading.
    - [ ] **S426** — Honor `retry-after-ms` and the HTTP-date form of `Retry-After`, so a paced wait is the endpoint's number rather than backoff.
  - [x] **F113 — The clock, the mark and the case** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/view.rs`, `core/src/session.rs`; after `F111`)
    - `F111` put a clock on the surface and then put it in the wrong two places: a phase clock beside the readout's word, which restarted every time the work changed, and the turn's total in the corner of the status row, where nobody looks while waiting — so a turn four minutes in showed `12s`, the number naming the current step rather than the wait. It also drew a still `·` on the row of a call the model was still writing, which is the row on screen for the longest silence in a turn, and `Thought for 1.5s` above thought rows that were still arriving. The thought's own number was measured from the submit to the first output rather than across the reasoning, so it named the wait before the work instead of the work.
    - [x] **S427** — Capitalise every word the surface writes about itself — `Thinking`, `Working`, `Executing`, `Stopping`, `Retrying, attempt N`, a command's `Running`, and a reply's `Thinking…` — as a general rule rather than per label, while what was copied rather than written (the model's prose, a command's output, a path, a branch, a key cap) keeps its own case. The rule lives in `spec/DESIGN.md` under Typography, because the next label will not be added by whoever wrote this one.
    - [x] **S428** — Put the clock where the wait is: the turn's total against the right end of the readout row, the running command's own elapsed time against the right end of its own row, and nothing at all on the status row. A running command's number is the same field a settled one reports, so the row reads one number before the answer comes and after it.
    - [x] **S429** — Turn the mark on the row of a call that is still being written, and drop the still `·` from it: the row is on screen for the whole wait, and a mark that stood still through the longest silence in a turn said nothing was happening in it. The started call takes the mark over unchanged, so the row does not change shape when the call arrives.
    - [x] **S430** — Show `Thinking…` with a live clock while the thought streams and `Thought for` only once it has settled, and measure the settled number across the reasoning itself (first reasoning delta to last) rather than from the submit to the first output. A turn whose reasoning produced no other output falls back to the thought's own elapsed time, and a provider that sends none is unchanged. The heading is the surface's own promise: it may not say a thought has finished while its rows are still arriving.
  - [x] **F114 — A transcript that holds still** (M3) (`plugins/tui/src/app.rs`, `plugins/tui/src/view.rs`, `plugins/tui/src/surface.rs`; after `F113`)
    - A fast stream reflows the transcript every time a block arrives: live thoughts and command output grow without bound, finished blocks keep rows they are not being read for, and the viewport follows the live end so the sentence a reader is on moves out from under them. The features stay; what changes is how much of it is on screen at once and when the view moves.
    - [x] **S433** — Make a fast-streaming transcript readable: scrolling off the bottom freezes the rendered rows and counts new rows in a bottom-edge `↓ N new rows · Ctrl+End to follow` overlay that never shifts the view, returning to bottom or `Ctrl+End` resumes following, and a resize rebuilds the frozen snapshot at the new width. Live thoughts, commands and command output clamp to `max(8, floor(terminal height / 2))` rows including the `…` omission row, keeping the newest rows. A finished thought folds immediately to its heading and `Ctrl+O` expands the whole reasoning; a finished command and its output each fold to one clipped row with a dim, right-aligned `(+ N lines)` count, keeping ANSI colour in the preview and painting a failed command's output in dim `ALERT` red. `Ctrl+O` targets the newest expandable block the visible window holds — command or reply thought — one at a time, `Esc` closes it, and the hint reads `Ctrl+O expand`. The readout and turn clock move from the transcript's last row to a fixed sticky row directly above the completion list and prompt, reserved blank while idle so transcript height stays constant (`S404`, `S405`, `S406`).
  - [ ] **F26 — Interactive inspection and controls** (M3)
    - [ ] **S71** — Show the rendered prompt and sizes through `/system-prompt` (after `F21`).
    - [ ] **S72** — Show background job state in the surface (after `F33`).
    - [ ] **S73** — Show the action and accept or cancel a scoped approval (after `F36`).
    - [ ] **S74** — Expose session cost and limits with `/cost` (after `F12`).
    - [ ] **S228** — `/reload` rerenders the prompt for this session on demand and reports a refresh failure (after `S131`).
    - [ ] **S229** — Attach an image from the TUI and show what will be submitted with the next turn (after `F14`).
    - [ ] **S330** — `/usage` shows the current session's totals and toggles to the aggregate (`S328`), naming the scope in view (after `F12`).
    - [ ] **S331** — `/inspect` opens a session view listing every committed message at a glance with its role, token size, source event, and the commands it ran. Any message drills down to its raw stored JSON, verbatim and untruncated, and a missing record is reported rather than rendered empty (after `F22`).
    - [ ] **S332** — From `/inspect`, select messages to drop, summarize, or pin through the existing context edits (after `F10`), and preview the resulting prompt size before applying; the view states that pruning changes the model view, not the stored log.
    - [ ] **S333** — Keep originals intact: pruning changes only the model view, survives replay identically, and is refused when it would remove an event the current turn depends on.
  - [ ] **F27 — Themes** (M3)
    - [ ] **S75** — Select a built-in palette that applies to terminal UI and syntax highlighting.
    - [ ] **S76** — Consider custom themes after selection, defaults, and terminal compatibility are proven.
    - [ ] **S353** — `/theme [name]` lists the built-in palettes, switches live, persists the choice to user config, and refuses an unknown name instead of falling back to a default. It is a convenience over `/config set theme <value>` and deliberately has no CLI verb: `servo config set theme <value>` is the CLI path, so the pairs stay one command wide.
  - [ ] **F28 — Editing ergonomics (proposed)** (M3)
    - [ ] **S77** — Add explicit file mentions that respect workspace access. Command names already complete as they are typed (`S385`).
    - [ ] **S78** — Handle paste distinctly from typing and evaluate an alternate inline viewport.
    - [ ] **S79** — Evaluate tabs and mouse controls separately; neither is part of the interactive baseline.
    - [ ] **S230** — Evaluate `/copy` as a way to copy a response; agree on which text is copied and how clipboard errors appear.
    - [ ] **S231** — Evaluate `/clear` separately; decide whether it clears the view or starts a fresh context, without silently deleting stored history.
    - [ ] **S293** — `@path` inserts a file mention into the composer and expands to that file's contents under workspace access; a path outside the workspace or a missing file is reported instead of expanded.
    - [ ] **S294** — `!command` runs a shell command from the composer through the selected executor, shows its output in the transcript, and does not spend a model turn.
    - [ ] **S295** — Complete file mentions, slash commands and skills from one popup, and state which sources feed it.
    - [ ] **S327** — Compose or amend a long prompt in `$VISUAL` or `$EDITOR` and insert the result on save, discarding it and saying so if the editor exits nonzero.
  - [ ] **F29 — Review and steering (proposed)** (M3) (after `F37`)
    - [ ] **S80** — Preview the workspace diff without writing it.
    - [ ] **S81** — Show a structured clarification and return the owner's answer without treating it as approval.
    - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
    - [ ] **S296** — Review the pending diff file by file with accept, reject, and an explicit indication of what stays uncommitted; a base phase, not an inline editor.
  - [ ] **F92 — Turn delivery control** (M3) (after `F88`)
    - [ ] **S297** — Configure whether submitted input while a turn is running steers the turn or queues the next one; the TUI shows which will happen before submit.
    - [ ] **S298** — `Ctrl+Enter` submits with the inverse of the configured mode and reports which mode it used; `Shift+Enter` keeps inserting a newline (`S67`), and neither binding changes the other's contract.
  - [ ] **F93 — Keybindings (proposed)** (M6)
    - [ ] **S412** — `/keybinds` opens a full-screen, searchable list of every binding the surface has: the keys, the context they work in (prompt, transcript, completion list, box, ask), and the action each one runs, in the status row's order rather than in the order the code branches. Typing narrows the list to the keys or actions that match, and a row can be opened to set the action on a new key, which is the override store `S299` loads written from the surface that reads it rather than from a file by hand. A conflict is named with the action that already holds the key instead of being silently swapped.
    - [ ] **S299** — Load user keybinding overrides for the composer and navigation actions, and warn on conflicts rather than silently ignoring them.
    - [ ] **S300** — Offer a modal editing mode much later, after keybinding overrides are stable.
  - [ ] **F94 — Session preferences** (M4) (after `S40`, `F87`, `F92`)
    - [ ] **S301** — Set and read reasoning level and delivery mode per session, and show the effective values as read-only in the surface when they come from config.
    - [ ] **S302** — Report which session values changed and when they take effect.
  - [ ] **F30 — Read-only terminal viewing (proposed)** (M6) (after `F70`)
    - [ ] **S83** — View a locked session without opening a second writer or permitting input to its turn loop.
- [ ] **E4 — Execution Engine**
  - [x] **F31 — Local bash execution** (M1) ([shell](../core/src/shell.rs), [executor](../core/src/exec/none.rs))
    - [x] **S84** — Run fresh bash with closed stdin and the requested directory, without persisting its environment or working directory.
    - [x] **S85** — Clamp timeouts, stop the process group on timeout or interrupt, and report the outcome.
    - [x] **S86** — Stream bounded output; preserve head and tail or a binary marker, name the saved output, and report a capture failure.
    - [x] **S87** — Strip configured secrets from the command environment and identify the unsandboxed executor honestly.
    - [x] **S409** — Name a spilled output `bash-<n>.txt` in the session's `outputs/` directory, numbered from one and
      continuing after the highest number on disk, so a resume adds files instead of overwriting them and the name the
      model reads is short enough to act on rather than an identifier it never uses
    - [x] **S410** — Export `SESSION` as the session's directory for every command, and name a truncated result's spill
      through it (`$SESSION/outputs/bash-1.txt`): the variable is both the shortest true name for the file and already
      the argument that reads it back, and it is injected after the strip list so `bash.env_strip` cannot remove it
    - [x] **S431** — Require the call to say what it does. `command` and `description` are both required by the schema, and serde refuses a call that omits either; a `description` of blanks is refused the same way, before the call runs, so a command block is never headlined with nothing. The refusal is a tool result rather than a started call: the model is asked again, and the transcript shows no row for a command that never ran. A surface draws a call still being written with the model's own sentence from the first fragment that carries it, and never with the tool's name, because `bash` names the plumbing rather than the work.
    - [x] **S432** — Read a command's output as text rather than as terminal input. The model is shown the words a command wrote and none of the sequences it wrote them with: `ESC [ … m` colours, `ESC ] …` strings, cursor moves, and the control characters that stand in for drawing one are stripped from the inline result, while `output_bytes` and `output_lines` keep describing what the command wrote and a spilled file keeps the bytes it received. The surface is the terminal those sequences were written for and draws the colour: a command's own emphasis inside the block's `DIM`, rather than the six glyphs of its own spelling on a row that meant `ok`.
  - [x] **F32 — Orphaned process recovery** (M1) ([ADR-0008](adr/0008-reconcile-an-orphaned-command.md), [ADR-0009](adr/0009-record-a-reaped-command-in-the-log.md), [crash scenarios](../testing/e2e/tests/scenarios.rs))
    - [x] **S88** — Guard the process group on spawn and reconcile it on resume before reading config, task input, or history.
    - [x] **S89** — Stop verified groups, report uncertain outcomes instead of signalling unverified processes, and carry verdicts through a later interrupted resume.
    - [x] **S90** — Record `command.reaped` and tell the resumed model whether the interrupted call should be checked before repeating it.
  - [ ] **F33 — Background jobs** (M3) (after `F31`, `F42`, `F45`)
    - [ ] **S91** — `job start [--name NAME] -- <command...>` runs through the selected executor in the caller's directory and returns a job ID immediately.
    - [ ] **S92** — `job list` reports ID, optional name, status, age, log size, and whether output was truncated.
    - [ ] **S93** — `job wait <id> [--timeout SECONDS]` waits for a job or a timeout and reports its resulting status.
    - [ ] **S232** — `job logs <id> [--tail LINES] [--from BYTE]` reads captured log output by tail or incrementally; cap stored output at `plugin.jobs.max_log_bytes`.
    - [ ] **S233** — `job kill <id>` stops the job's process group and reports the terminal state.
    - [ ] **S371** — `/jobs [list|logs <id>|kill <id>]` gives the owner the same window the model has, so a running job can be seen and stopped without asking the model; it reads the same records as `S92`/`S232` and never starts a job of its own.
    - [ ] **S234** — The session-end hook stops any still-running session-owned jobs before closing the session.
    - [ ] **S94** — Define and verify what resume does with orphaned jobs using the executor's guard/reconcile contract.
  - [ ] **F34 — Named persistent shells** (M3) (after `F31`)
    - [ ] **S95** — Retain cwd and environment across calls addressed to a named shell.
    - [ ] **S96** — Enforce the per-session shell limit and make loss of state explicit after a timeout reset.
    - [ ] **S97** — Close named shells with the session and verify their executor and recovery behavior.
  - [ ] **F35 — macOS containment** (M3) (after `S129`)
    - [ ] **S98** — Default to a pluggable macOS executor with workspace, temp, and session writes and network off.
    - [ ] **S99** — Enforce protected paths and the documented dispatcher socket boundary.
    - [ ] **S100** — Verify command, job, and persistent-shell paths use the selected executor as each ships.
    - [ ] **S101** — Make hosted plugin operations' separate trust boundary visible; do not imply they are automatically sandboxed.
    - [ ] **S303** — Enforce a per-project network allowlist (hostnames and ports) in the macOS executor and record each denied connection by host and port without logging payloads.
    - [ ] **S304** — `servo sandbox status [--json]` reports the selected executor, whether network is off, allowlisted, or open, the allowlist entries, and the protected paths in force.
    - [ ] **S354** — `/sandbox` shows the same posture for the running session: live executor, network mode, allowlist, protected paths, and any escalation granted this session with its extent. It is read-only by design; a change goes through `/config` or the approval prompt (`F36`), so no slash command can widen a sandbox in one keystroke.
  - [ ] **F36 — Sandbox escalation and approvals** (M3) (after `F35`)
    - [ ] **S102** — Request a one-command escalation after a detected denial. Record `approval.requested` followed by `approval.resolved` with `allow_once` or `deny`; refusal and cancellation do not run the command.
    - [ ] **S103** — `servo run --approve never|always` selects the documented headless escalation policy. Default to `never`; don't wait on a prompt in a headless run.
    - [ ] **S104** — Prove an approved rerun does not change the default executor or authorize subsequent commands.
    - [ ] **S370** — `/permissions [ls]` shows the approval policy in force for the session and for headless runs, every escalation granted this session with its extent, and which rule decided when the `F38` rule set exists. It narrows or inspects only: widening still needs the approval prompt (`S102`) or a config change, so one keystroke cannot grant standing access.
  - [ ] **F37 — Project trust** (M3) (after `F17`)
    - [ ] **S105** — Require an explicit trust decision before allowing a project to register external plugins or commands.
    - [ ] **S106** — Keep trusted projects from overriding user-only credentials or weakening sandbox policy.
  - [ ] **F38 — Broader command permissions (proposed)** (M3) (after `F36`, `F37`)
    - [ ] **S107** — Define a small allow/ask/deny rule set and show which rule made a decision.
    - [ ] **S108** — Define scope, revocation, and headless behavior; keep approvals distinct from containment.
  - [ ] **F39 — Linux containment** (M7) (after `F31`, `S129`)
    - [ ] **S109** — Select a supported Linux backend based on kernel support and implement the approved workspace policy.
    - [ ] **S110** — Verify policy, interrupt, and resume on supported Linux systems.
  - [ ] **F40 — Container execution** (M7) (after `F31`, `S129`)
    - [ ] **S111** — Keep the loop on the host and run bash in a container through the executor contract.
    - [ ] **S112** — Verify workspace/socket boundaries, bounded cancellation, and orphan handling per backend.
  - [ ] **F41 — Native Windows runtime** (M7)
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
    - [x] **S120** — Warn on oversized summaries or the soft budget without blocking the session.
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
    - [x] **S237** — Fixture-only `/fixture-thing [args]` prints a marker and any arguments in the TUI, with no model turn, only in builds with `fixtures`.
  - [ ] **F47 — Additional registration and reload** (M4)
    - [ ] **S129** — Implement `Registry::provider`, `Registry::executor`, and `Registry::context_policy`; select the registered provider and executor by configuration and define context-policy selection without making the loop swappable.
    - [ ] **S130** — Register an external executable on the command path and pass additional environment only through its allowlist.
    - [ ] **S131** — Provide the explicit prompt refresh used by `/reload`, rebuilding contributions for the session without rebuilding on every turn.
    - [ ] **S355** — `servo plugin enable <name>` and `servo plugin disable <name>` change enablement and report the resulting contributions, refusing a name this build does not have. Without them `servo plugin ls` can report a state nothing can change.
    - [ ] **S356** — `/plugin [ls|enable|disable]` performs the same operations in the surface, names whether the change applies now, after `/reload`, or to the next session, and refuses to disable a plugin the running session depends on without saying what that costs.
  - [ ] **F48 — Repository instructions** (M4)
    - [ ] **S132** — Include bounded root `AGENTS.md` guidance and indicate that nested instructions exist without preloading all of them.
  - [ ] **F99 — Project instruction bootstrap** (M4) (after `F48`) — slash only: the draft needs a reviewer, so there is no CLI twin.
    - [ ] **S334** — `/init` scans the workspace for build, test, and lint entrypoints plus existing instruction files, and proposes an `AGENTS.md` draft for review before anything is written.
    - [ ] **S335** — `/init` in a workspace with an existing `AGENTS.md` proposes a merge rather than a replacement, showing each added or changed section before it is written.
    - [ ] **S336** — Report which files each inferred instruction came from, and refuse to clobber a section it did not author.
  - [ ] **F49 — Skills** (M4)
    - [ ] **S133** — `skill show <name>` prints the requested skill body and lists bundled files.
    - [ ] **S240** — Discover skills from their frontmatter name and description without embedding the full bodies in the prompt.
    - [ ] **S305** — Load skills and agent definitions from both `~/.servo/` and `~/.agents/`, with the same name resolving by a stated precedence and a conflict reported rather than silently picked.
  - [ ] **F50 — MCP client** (M4) (after `F37`)
    - [ ] **S134** — `mcp-<server>` and `mcp-<server> --help` list tools for that server. Add one command per server, not one model tool per capability.
    - [ ] **S135** — `mcp-<server> <tool> --help` prints that tool's input schema.
    - [ ] **S136** — `mcp-<server> <tool> --json '<object>'`, `--json -` for stdin, and `--<property> <value>` for supported scalar properties invoke the tool.
    - [ ] **S241** — Print text results as text and structured results as JSON; report MCP errors with exit code `1`.
    - [ ] **S306** — Connect to remote servers over HTTP and SSE as well as stdio, reconnect with bounded retries, and surface a server that will not start.
    - [ ] **S307** — `servo mcp [ls|tools|add|remove|login]` configures servers per scope (user, project), shows which configuration supplied each server, and keeps OAuth tokens in the secrets plugin (`F13`).
    - [ ] **S308** — Apply a stated precedence when the same server name is defined at more than one scope, and report the loser rather than merging.
    - [ ] **S357** — `/mcp [ls|tools|add|remove|login]` gives the surface the same operations as `servo mcp`: servers with their scope provenance, a server's tools, and login state. A server that would not start is reported where it is listed, not only when called.
  - [ ] **F51 — User hooks** (M4) (after `F37`, `F45`)
    - [ ] **S137** — Supply the documented event to a configured script.
    - [ ] **S138** — Honor a permitted veto and report hook failures or timeouts without hiding them.
    - [ ] **S309** — Cover the full event set: session start and end, before and after a tool call, turn end, prompt submit, pre-compaction, permission request, and notification; state which events can veto.
    - [ ] **S310** — Support an HTTP handler type alongside the script handler, with bounded timeouts, no implicit credential forwarding, and a failure that never blocks the turn.
    - [ ] **S311** — Record `hook.completed` with its event and outcome, so a hook that silently did nothing is visible.
  - [ ] **F52 — Checkpoints and undo** (M3)
    - [ ] **S139** — Use `ToolAfter` to snapshot changed workspaces into a shadow Git repository owned by the session.
    - [ ] **S140** — Restore a chosen checkpoint through `/undo` and name what was restored.
    - [ ] **S141** — Keep checkpoints separate from user Git history and define handling of changed or missing files.
  - [ ] **F53 — External subprocess host** (M4) (after `F37`)
    - [ ] **S142** — Send `initialize` with API version and config over JSON-RPC stdio; validate the external manifest and declared commands, prompts, hooks, and slash commands.
    - [ ] **S143** — Route command execution through `command.invoke` and stream `command.output` with bounded I/O.
    - [ ] **S144** — Keep provider, executor, and frontend implementations in-process.
    - [ ] **S145** — Send `shutdown` on teardown, report initialization timeouts and plugin exit, and fail affected invocations without taking down the session.
    - [ ] **S242** — Use `prompt.render` to request an external prompt contribution when composing the session prompt.
    - [ ] **S243** — Use `hook.call` to invoke a registered hook; validate its outcome and reject mutations not allowed at that point.
    - [ ] **S244** — Use `slash.run` to route a registered slash command and `ui.print` to receive its frontend output.
  - [ ] **F85 — External plugin session operations** (M5) (after `F53`)
    - [ ] **S245** — Map `session.spawn_child` to the existing child API with a scoped handle; don't expose unrelated sessions.
    - [ ] **S246** — Add `session.fork` when the referenced fork behavior is available; enforce the invoking session's scope.
    - [ ] **S247** — Restrict `session.send`, `session.wait_idle`, `session.snapshot`, and `session.interrupt` to children the plugin created.
    - [ ] **S248** — Route `session.request_approval` through the normal approval mechanism without granting approval to the plugin (after `F36`).
  - [ ] **F54 — Subagent command** (M5) (after `F5`, `F6`)
    - [ ] **S146** — Provide an `agent` command that delegates a bounded task with a model, context, and commands no broader than the parent's grant. Review argument spelling before implementation.
    - [ ] **S147** — Return the child's answer and account for cancellation and failure.
  - [ ] **F55 — Ephemeral side questions** (M5) (after `F5`)
    - [ ] **S148** — Seed `/btw` from committed context, with no tools and no persistent fork log.
    - [ ] **S149** — Display and discard the side reply without mutating the parent transcript.
  - [ ] **F56 — Web search and fetch (proposed)** (M4) (after `F38`)
    - [ ] **S150** — Return a bounded set of search results with source URLs through an opt-in command.
    - [ ] **S151** — Make the network and credential boundary explicit; treat returned content as data, not instructions.
    - [ ] **S152** — Add bounded page retrieval separately from search.
  - [ ] **F57 — Language-server integration (proposed)** (M4) (after `F37`)
    - [ ] **S153** — Connect one supported language server to a trusted workspace.
    - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
    - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
  - [ ] **F58 — Dynamic workflows** (M9) (after `F5`, `F6`, `F36`)
    - [ ] **S156** — Run a configured sequence of standard sessions and record which work produced each result.
    - [ ] **S157** — Surface progress, failure, and cancellation without widening session permissions.
    - [ ] **S158** — Prove the workflow is removable and does not introduce a second agent loop.
  - [ ] **F59 — PR agent-merge workflow** (M9) (after `F58`)
    - [ ] **S159** — Expose review feedback, checks, and conflicts to a PR-scoped run.
    - [ ] **S160** — Let the owner review changes and stop the run.
    - [ ] **S161** — Gate merge on explicit authorization and record the outcome.
  - [ ] **F95 — GitHub issue and PR mentions** (M9) (after `F45`, `F59`)
    - [ ] **S312** — Make the GitHub integration a removable plugin, and state what the harness does without it.
    - [ ] **S313** — `#<number>` in the composer resolves to a repository issue or PR with its title and a bounded body; an inaccessible or ambiguous reference is reported and never guessed.
    - [ ] **S314** — Treat fetched issue and PR text as untrusted data: quote it into the turn and never let it authorize a command, approval, or merge.
  - [ ] **F96 — Prompt template plugin** (M4) (after `F45`, `F53`)
    - [ ] **S315** — Ship templates as a plugin; each template is a named prompt body discovered from `~/.servo/prompts/` and `~/.agents/prompts/`.
    - [ ] **S316** — Substitute declared arguments into a template and report a missing or extra argument instead of emitting a half-filled prompt.
    - [ ] **S317** — Make each template reachable as a slash command and a headless equivalent, and report which file supplied it.
  - [ ] **F97 — Named agent plugin** (M5) (after `F45`, `F54`)
    - [ ] **S318** — Read agent definitions that follow the cross-harness agent file standard from the user and project directories, so an existing configuration carries over without being rewritten.
    - [ ] **S319** — Give each agent its own instructions, model selection, and command grant no broader than the invocation's own; an unavailable model or command is refused, not downgraded silently.
    - [ ] **S320** — Select an agent for a run and a subagent delegation, and report which definition file was used.
  - [ ] **F98 — Local model provider plugin (proposed)** (M7)
    - [ ] **S321** — Provide a local OpenAI-compatible provider through the existing provider contract, configured by base URL and model.
    - [ ] **S322** — Report a missing or unloadable model clearly and keep the provider removable.
- [ ] **E6 — Evaluation Harness**
  - [x] **F60 — Offline regression harness** (M1) ([testkit](../testing/testkit), [scenarios](../testing/e2e/scenarios), [task gate](../Taskfile.yml))
    - [x] **S162** — Drive sessions in-process with scripted model responses and fakes instead of a live provider.
    - [x] **S163** — Run the real binary against YAML scenarios and a mock HTTP/SSE endpoint, including kill-and-resume and hosted commands.
    - [x] **S164** — Exercise the terminal behind a PTY; snapshot key rendered views and the composed system prompt.
    - [x] **S165** — Include the offline suite in the local verification gate.
  - [ ] **F61 — Acceptance and transport coverage** (M2)
    - [ ] **S166** — Map non-human acceptance criteria to offline cases as their features land.
    - [ ] **S167** — Add property coverage for tool-call/result pairing at arbitrary log cuts and deterministic encoding, beyond the existing examples.
    - [ ] **S168** — Drive a full session through the stdio protocol types over an in-process transport, beyond individual wire round trips.
  - [ ] **F62 — Harbor benchmark and baseline** (M2) ([harness](../evals/benchmark/README.md), after `F18`)
    - [x] **S169** — Install a musl build in each Harbor container and invoke `servo run --no-stream --json -`, parsing the usage and completion events and recording the exit status.
    - [x] **S170** — Commit the fixed stratified 10-task Terminal-Bench 2.0 subset in `evals/benchmark/tasks.txt` before recording the first baseline.
    - [x] **S171** — Price tokens with fixed rates; report per-task outcomes, tokens, cost, and wall time and their totals.
    - [x] **S172** — Distinguish infrastructure errors from failures and exclude them from the pass rate with a note.
    - [ ] **S173** — Record the first reproducible run with one frontier model.
    - [x] **S267** — Make `task evals:run` build Servo and run `task evals:bench`. Implement its scaffolded entry point, `python -m servo_bench run --tasks <file> --servo-bin <path> --model <model> --out <file>`.
  - [ ] **F63 — FreeHand parity** (M2) (after `F62`)
    - [ ] **S174** — Compare the same tasks and model; reach at least FreeHand's pass rate at no more than 10% higher cost per task.
  - [ ] **F64 — Performance evidence** (M2) ([targets](tech/quality.md#performance-targets))
    - [x] **S175** — Record terminal frame timings when `SERVO_TUI_TRACE` names a file. `python3 scripts/tui-bench.py` measures idle startup, keypress-to-render, and RSS ([script](../scripts/tui-bench.py)).
    - [ ] **S176** — Wire the base-prompt budget into verification and check whether provider token calibration is needed to meet the documented estimate.
    - [ ] **S177** — Record fresh shell, persistent shell, and dispatcher latency against their targets as the paths become available.
    - [ ] **S178** — Measure large-session resume and large-store listing against their targets.
    - [ ] **S179** — Measure live delta-to-frame latency; report target results separately from instrumentation.
- [ ] **E7 — Desktop App**
  - [ ] **F65 — Stdio session service** (M6) (after `F4`, `S168`)
    - [ ] **S180** — `servo serve --stdio` hosts JSON-RPC NDJSON on stdin/stdout and keeps diagnostics on stderr.
    - [ ] **S181** — `initialize` negotiates the protocol version and reports server version, plugins, and capabilities.
    - [ ] **S249** — `session.create` opens a session in the requested workspace and returns its ID.
    - [ ] **S250** — `session.resume` opens a stored session and returns its ID and snapshot or an actionable refusal.
    - [ ] **S251** — `session.list` returns summaries filtered by workspace or across workspaces when requested.
    - [ ] **S252** — `session.send` queues an input and returns its turn ID.
    - [ ] **S253** — `session.interrupt` interrupts the active turn; an idle session is unchanged.
    - [ ] **S254** — `session.snapshot` returns the committed session view without altering it.
    - [ ] **S255** — `session.subscribe` replays committed events from the requested cursor and emits live `event` notifications without double delivery.
    - [ ] **S256** — `approval.resolve` applies a decision only to the named pending approval (after `F36`).
    - [ ] **S257** — `slash.run` routes a registered slash command and delivers its output as events, without sending the command as a model turn.
    - [ ] **S258** — `inspect.request` returns the reconstructed body and verification status for the requested event (after `F22`).
    - [ ] **S259** — `prompt.render` returns the workspace prompt, tool definitions, and per-contribution sizes.
    - [ ] **S260** — Verify the command and all supported methods over real stdio, including writer-lock denial and reattachment to the event stream.
  - [ ] **F66 — Shared desktop sessions** (M6) (after `F65`)
    - [ ] **S182** — Drive a `servo` process from Tauri without linking the TUI.
    - [ ] **S183** — Open CLI sessions from desktop and vice versa, while enforcing the existing writer lock.
  - [ ] **F67 — Visual session inspector** (M6) (after `F22`, `F65`)
    - [ ] **S184** — View events, prompt/context, and stored requests and their verification status.
    - [ ] **S323** — Inspect a pending diff in depth: per-file hunks, syntax highlighting, and side-by-side or unified layout, with no editing. The rich surface is desktop and web; the TUI keeps the basic review from `S296`.
  - [ ] **F68 — Extensions and canvases** (M6) (after `F66`)
    - [ ] **S185** — Design and document the extension/canvas contribution boundary.
    - [ ] **S186** — Open a canvas through that boundary and manage it independently of the session turn.
    - [ ] **S187** — Deliver a first browser canvas distinct from browser access to Servo itself.
  - [ ] **F69 — Additional desktop inputs** (M6)
    - [ ] **S188** — Attach an image and inspect how it reaches the request (after `F14`).
    - [ ] **S189** — Transcribe voice into editable input without silently sending it.
  - [ ] **F70 — Cross-client read-only following (conditional)** (M6) (after `F65`)
    - [ ] **S190** — Revisit this if a desktop surface needs to watch an active CLI session.
    - [ ] **S191** — If needed, follow committed events without a writer lock and report interrupted or lagged viewing accurately.
- [ ] **E8 — Web Interface**
  - [ ] **F71 — Read-only browser access (proposed)** (M8) (after `F65`, `F37`)
    - [ ] **S192** — Define a local access boundary and expose only authorized session listings and transcripts.
    - [ ] **S193** — Verify read-only access cannot start a turn or acquire a writer lock.
    - [ ] **S359** — `servo web` serves the web app on loopback, prints the URL only once it is listening, exits non-zero when the port cannot be bound, and applies the access boundary from `S192` rather than inventing a second one. Binding a non-loopback address requires an explicit flag that names the exposure.
  - [ ] **F72 — Interactive browser sessions** (M8) (after `F71`, `F36`)
    - [ ] **S194** — Send, stream, interrupt, and resume within the approved session boundary.
    - [ ] **S195** — Reconnect to committed history and report ownership conflicts rather than silently switching sessions.
    - [ ] **S324** — Show the same rich diff inspection as the desktop (`S323`), read-only in the browser boundary.
- [ ] **E9 — Editor Interface**
  - [ ] **F73 — Agent Client Protocol adapter** (M8) (after `F4`)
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
  - [ ] **F75 — Distribution and first run** (M7)
    - [ ] **S201** — Produce and verify macOS and Linux musl release artifacts and the documented install paths.
    - [ ] **S202** — Package and smoke-test native Windows after `F41`; a build recipe is not a published artifact.
  - [ ] **F76 — Self-update** (M7)
    - [ ] **S203** — Define and verify a source and integrity check for updates; retain a working installation on failure.
    - [ ] **S367** — `servo update [--check]` reports the running version against the latest available and installs only on an explicit request; `--check` changes nothing and returns a documented status when an update exists.
  - [ ] **F77 — Opt-in product telemetry** (M7)
    - [ ] **S204** — Define what is collected separately from user-configured OTLP tracing (`F16`).
    - [ ] **S205** — Verify collection is off by default and can be disabled without changing local operation.
  - [x] **F78 — Hosted verification** (M2) ([CI workflow](../.github/workflows/ci.yml), [gate policy](tech/quality.md))
    - [x] **S206** — The offline gate runs on every PR without live provider credentials: the `Format`, `Lint`, `Dependency audit`, `Test`, and `End-to-end` jobs, with the `Verification gate` job requiring all of them. No job reads a provider key, so a fork PR runs the same checks as a branch.
  - [x] **F107 — Coverage reporting and per-crate floors** (M2) ([CI workflow](../.github/workflows/ci.yml), [checker](../scripts/check-coverage.py), [gate policy](tech/quality.md))
    - [x] **S404** — Measure line coverage with `cargo llvm-cov nextest` under the same package selector as `task test:unit` (`-E 'not package(servo-agent-e2e)'`), so the percentage describes the suite the gate already runs; the end-to-end suite builds a different binary with a different feature set and is excluded rather than measured at second hand.
    - [x] **S405** — Gate each crate instead of the workspace total, because one number across the repository lets a crate lose half its tests behind another's growth: `servo-agent-core` holds 95% and every other crate 85%, compared as integers so 84.995% fails an 85% floor, and a crate with no executable lines is skipped rather than divided by zero. `servo-agent-fixture-plugin` is reported without a floor: it is a test-only crate, so a floor on it grades the fakes its own tests must declare, and its real behaviour is the end-to-end suite's.
    - [x] **S406** — Keep the numbers in the repository: the job appends the per-crate table to the run summary and uploads the lcov and HTML report as an artifact, so no third party sees the code and no token has to be held; a crate under its floor fails with the covered lines it still needs.
    - [x] **S407** — Reproduce the gate locally with `task coverage`, which runs `task coverage:collect` and then the checker, and needs the `cargo-llvm-cov` pin and the `llvm-tools-preview` component that `task setup` installs.
- [ ] **E11 — Plugin SDK**
  - [x] **F79 — Public Rust API and wire crates** (M1) ([SDK](../sdk), [crate names](adr/0010-publishable-crates.md), [license decision](adr/0006-licensing.md))
    - [x] **S207** — Put plugin contracts and serializable wire types in one MIT crate, `servo-agent-sdk`, with the protocol modules under `servo_agent_sdk::protocol` and re-exported at the root so a plugin author needs one import path.
    - [x] **S208** — Keep plugins independent of `servo-agent-core`; enforce the dependency direction in verification.
    - [x] **S209** — Round-trip representative event, message, and prompt types independently of a transport.
  - [ ] **F80 — Version compatibility** (M4)
    - [ ] **S210** — Verify version negotiation and explicit refusal of incompatible external clients (after `F53`).
    - [ ] **S211** — Preserve additive public API and protocol changes within the supported major version.
    - [ ] **S212** — Define and test supported older event logs and what readers report for unsupported versions.
  - [ ] **F81 — Rust SDK distribution** (M4) (after `F53`, `F80`)
    - [x] **S413** — Choose the crates.io prefix and rename every crate for it, publishing nothing: `servo` belongs to Mozilla, so the CLI crate is `servo-agent` with its `[[bin]]` still named `servo`, the harness is `servo-agent-core`, the frontend is `servo-agent-tui`, and the MIT crate is `servo-agent-sdk`. The TUI becomes a default-on feature of the CLI so `cargo install servo-agent` installs the whole thing while a build without it compiles no ratatui. Versions move to `0.1.0` and stay `publish = false` until the release flips them. See [ADR-0010](adr/0010-publishable-crates.md).
    - [ ] **S213** — Publish `servo-agent-sdk`, then `servo-agent-core`, `servo-agent-tui`, and `servo-agent`, in that order.
    - [ ] **S214** — Demonstrate a minimal Rust external plugin using the published contracts.
  - [ ] **F82 — Python SDK** (M4) (after `F81`)
    - [ ] **S215** — Demonstrate a subprocess command from a typed, decorated Python function with discoverable help.
  - [ ] **F83 — TypeScript SDK** (M4) (after `F82`)
    - [ ] **S216** — Demonstrate a TypeScript external plugin through the same host protocol.

## Deferred

Recorded here so these do not get re-proposed as new scope. Each needs an owner
decision before it becomes a feature.

- **Spend limits and automatic compaction.** Deferred out of the daily-driver gate
  into the `budgeting` and compaction plugins (`F12`, `F11`) in `M10`. Core keeps no
  default cap and never compacts on its own; re-propose only as a plugin change.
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

## Boundaries

The [product exclusions and revisit triggers](PRD.md#out-of-scope)
still apply. This plan does not promise a swappable loop, a daemon, interactive
programs inside bash, weaker-model tuning, a marketplace, Homebrew distribution,
or WASM plugins. Unassigned items are real deliverables or explicit proposals,
not gates for unrelated milestones.
