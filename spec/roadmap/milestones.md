---
type: Roadmap
title: "Servo milestones"
description: "What each milestone requires, and the exit gates that close it."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Milestones

**Index**: [Roadmap](../ROADMAP.md)

The IDs follow priority: a lower number is worked on first. `M1` to `M6` are delivered,
and `M1` remains the agreed MVP boundary. When the order changes, the milestones are
renumbered, so a document that is not part of the roadmap cites an `F` ID instead.

- [x] **M1 — Terminal MVP.** Run a real coding task through the minimal harness. **Requires:** `F1`, `F2`, `F3`, `F4`, `F17`, `F18`, `F19`, `F21`, `F24`, `F25`, `F31`, `F32`, `F42`, `F43`, `F44`, `F45`, `F46`, `F60`, `F79`.
  Execution is local and unsandboxed at this gate. Jobs, request replay, and the benchmark baseline are not MVP requirements.
  **Exit gate:**
  - [x] Record the session log.
  - [x] Merge a real multi-file Servo change made entirely in the TUI.
  - [x] Demonstrate offline that a plugin adds a command without core edits.
  - [x] Demonstrate a killed run resumes with its history intact.
  - [x] Demonstrate headless runs work with the TUI disabled.
- [x] **M2 — Measurable runs.** Explain a run and reproduce a stored request. **Requires:** `F15`, `F22`.
  The Harbor harness and its fixed tasks (`F62`) are in place, and the first live baseline (`S173`) was recorded for `M13`.
  **Exit gate:**
  - [x] Replay a stored request byte-for-byte with a matching hash.
- [x] **M3 — Trusted core.** Run routine macOS coding tasks with containment, trust decisions, secrets, dynamic registration, and per-turn reasoning, and publish the crates. **Requires:** `F13`, `F35`, `F36`, `F37`, `F47`, `F81`, `F87`.
  **Exit gate:**
  - [x] Demonstrate a workspace task under the default sandbox with an escalation that waits for approval. ([E2E](../../testing/e2e/tests/tui.rs), `a_refused_command_is_answered_at_the_surface`)
  - [x] Demonstrate a project trust decision. ([E2E](../../testing/e2e/tests/trust.rs))
  - [x] Demonstrate secret redaction. ([E2E](../../testing/e2e/scenarios/secrets-redaction.yaml))
  - [x] Demonstrate plugin enable/disable and prompt reload. ([E2E](../../testing/e2e/tests/tui.rs), `reload_and_plugin_work_from_the_surface`; [CLI](../../testing/e2e/scenarios/plugin-admin.yaml))
  - [x] Demonstrate reasoning-effort switching.
  - [x] Publish `servo-agent-sdk`, `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`, `servo-agent-plugin-sandbox`, and `servo-agent`, in that order. All six are on crates.io as of `0.3.0`; `servo-agent-plugin-sandbox` joined the published set at that version ([ADR-0016](../adr/0016-publish-the-sandbox-plugin.md)), and `servo-agent-plugin-context` and `servo-agent-plugin-compaction` join it before `servo-agent` ([ADR-0020](../adr/0020-publish-the-context-and-compaction-plugins.md)), followed by `servo-agent-plugin-context-files` ([ADR-0022](../adr/0022-publish-the-context-files-plugin.md)) and `servo-agent-plugin-skills` ([ADR-0024](../adr/0024-publish-the-skills-plugin.md)).
- [x] **M4 — Context and instructions.** Bring repository instructions, skills, MCP, managed context, compaction, and caching. **Requires:** `F10`, `F11`, `F48`, `F49`, `F50`, `F102`.
  **Exit gate:**
  - [x] Use repository context files, skills, and MCP in a session without changing the loop. ([context files](../../testing/e2e/scenarios/context-files.yaml), [skills](../../testing/e2e/scenarios/skill-load.yaml), [MCP](../../testing/e2e/scenarios/mcp-tools.yaml))
  - [x] Inspect and edit context across resume. ([E2E](../../testing/e2e/scenarios/context.yaml))
  - [x] Keep the cached prefix stable. ([E2E](../../testing/e2e/scenarios/prompt-cache-prefix.yaml))
  - [x] Enable and remove compaction. ([enabled](../../testing/e2e/scenarios/compaction.yaml), [removed](../../testing/e2e/scenarios/compaction-disabled.yaml))
- [x] **M5 — Turn control and recovery.** Run background jobs, steer and control delivery, ask questions, and recover with checkpoints. **Requires:** `F6`, `F29`, `F33`, `F52`, `F88`, `F92`.
  **Exit gate:**
  - [x] Demonstrate a running job. ([E2E](../../testing/e2e/scenarios/background-jobs.yaml) and [crash-resume](../../testing/e2e/scenarios/background-jobs-crash-resume.yaml), [docs](../../docs/content/latest/use/background-jobs.mdx))
  - [x] Demonstrate a checkpoint undo. ([E2E](../../testing/e2e/tests/tui.rs), `undo_restores_the_files_a_turn_changed_and_names_what_it_restored`; [docs](../../docs/content/latest/reference/slash-commands/undo.mdx))
  - [x] Demonstrate turn steering and delivery control. ([E2E](../../testing/e2e/tests/tui.rs), `a_line_typed_over_a_running_turn_steers_it_by_default` and `a_line_typed_over_a_running_turn_queues_when_the_config_says_to`)
  - [x] Demonstrate an ask-user round trip. ([E2E](../../testing/e2e/tests/tui.rs), `a_model_question_is_answered_on_the_surface_and_returns_to_the_model`; [docs](../../docs/content/latest/reference/built-in-plugins/core.mdx))
  - [x] Demonstrate clean nested cancellation. ([E2E](../../testing/e2e/tests/tui.rs), `ctrl_c_stops_the_child_a_delegate_is_waiting_on`; [crash recovery](../../testing/e2e/scenarios/grandchild-crash.yaml))
- [x] **M6 — Budgets and diagnostics.** Limit what a session spends and record what it did. **Requires:** `F12`, `F104`.
  Automatic model pricing (`F118`) shipped here and did not gate the milestone.
  **Exit gate:**
  - [x] Enforce a budget plugin. ([plugin](../../plugins/budgeting/src/lib.rs), [ADR-0029](../adr/0029-publish-the-budgeting-plugin.md), [request limit](../../testing/e2e/scenarios/budget-requests.yaml), [cost limit](../../testing/e2e/scenarios/budget-cost.yaml), [resume](../../testing/e2e/scenarios/budget-resume.yaml))
  - [x] Write a local diagnostic log.
- [x] **M7 — Subagents.** Delegate to subagents that run in parallel, in their own worktrees, inside the parent's limits. **Requires:** `F7`, `F54`, `F55`, `F101`.
  The design is [subagents](../tech/subagents.md). Its end-to-end tests are the acceptance test.
  **Exit gate:**
  - [x] Run several agents at once, redirect one, stop one, and receive every result. ([E2E](../../testing/e2e/tests/agents.rs), `two_started_agents_each_report_back`, `a_message_to_a_running_agent_reaches_its_next_request`, and `stopping_an_agent_stops_what_it_started_and_reports_nothing`; [docs](../../docs/content/latest/use/agents.mdx))
  - [x] Run two agents that each edit files in their own worktree, and take only their work. ([E2E](../../testing/e2e/tests/agents_worktree.rs), `two_agents_at_once_each_get_a_worktree` and `work_from_a_dirty_start_is_taken_without_the_owners_own_changes`)
  - [x] Stop a whole tree at the parent's limit. ([E2E](../../testing/e2e/tests/agents_budget.rs), `a_shared_limit_stops_the_whole_tree_and_says_whose_it_is`)
  - [x] Refuse a write, and a call to an MCP tool that changes things, from a read-only agent. ([E2E](../../testing/e2e/tests/agents_read_only.rs), `a_read_only_agent_writes_to_its_temporary_directory_and_not_to_the_project` and `a_read_only_agent_may_call_only_the_tools_tagged_as_reading`)
  - [x] Run a named agent from its definition file, in a session and headless. ([E2E](../../testing/e2e/tests/agents.rs), `a_definition_is_offered_by_name_and_an_unknown_one_is_refused` and `a_whole_run_follows_a_definition`)
  - [x] Continue an agent after Servo was killed. ([E2E](../../testing/e2e/tests/agents_recovery.rs), `each_agent_a_crash_left_goes_on_when_it_is_sent_a_message`)
  - [x] Demonstrate a side question answered without running a command. ([E2E](../../testing/e2e/tests/tui.rs), `a_side_question_is_answered_in_a_box_and_leaves_no_trace` and `a_side_question_asked_over_a_running_turn_leaves_the_turn_alone`)
- [x] **M8 — Permissions.** Check commands and files before a command runs, by rule or by asking the owner. **Requires:** `F38`.
  The design is [permissions](../tech/permissions.md). Its end-to-end tests are the acceptance test. The model-decided mode (`F124`) follows in `M11`.
  **Exit gate:**
  - [x] Refuse and ask about commands nested in a longer shell line. ([E2E](../../testing/e2e/tests/permissions.rs), `an_entry_holds_for_a_command_wherever_the_line_puts_it`, and [on screen](../../testing/e2e/tests/tui/permissions.rs), `an_answer_for_the_session_outlives_the_process_until_it_is_forgotten`)
  - [x] Stop a script from changing a guarded file. ([E2E](../../testing/e2e/tests/permissions.rs), `a_sandboxed_command_cannot_touch_a_guarded_file_from_a_script`)
  - [x] Approve commands in `manual`, and find a session's answers in force after a resume. ([E2E](../../testing/e2e/tests/tui/permissions.rs), `an_answer_for_the_session_outlives_the_process_until_it_is_forgotten`)
  - [x] Answer a child's question at the parent's surface. ([E2E](../../testing/e2e/tests/tui/permissions.rs), `what_two_agents_ask_waits_for_the_owner_and_one_answer_settles_both` and `an_agent_that_is_stopped_takes_its_question_with_it`)
  - [x] Refuse a project file that loosens a permission. ([E2E](../../testing/e2e/tests/permissions.rs), `a_project_may_add_restrictions_and_nothing_looser`)
- [x] **M9 — Detached sessions.** Leave a session working, and come back to it from any surface. **Requires:** `F65`, `F91`, `F136`, `F139`, `F154`.
  The designs are [detached sessions](../tech/detached-sessions.md) and the [sessions screen](../tech/sessions-screen.md). Their end-to-end tests are the acceptance test. The headless run flags (`F91`), detached sessions (`F136`), the notifications of a terminal (`F154`), and the sessions screen (`F139`) are built. This milestone comes before the screens for visibility and providers, so they are built once, over the session connection.
  **Exit gate:**
  - [x] Close the terminal in the middle of a turn, and attach again to find it finished. ([E2E](../../testing/e2e/tests/hosts/surviving.rs), `a_reply_goes_on_without_a_window_that_was_closed`)
  - [x] Use one session from two terminals. ([E2E](../../testing/e2e/tests/hosts/opening.rs), `two_terminals_show_the_same_messages_waiting`)
  - [x] Start a run with `servo run --detach`, answer its question later, and read its result. ([E2E](../../testing/e2e/tests/hosts/asking.rs), `a_detached_run_asks_whoever_comes_as_long_as_it_was_told_to`)
  - [x] Send a message to a session from a script. ([E2E](../../testing/e2e/tests/hosts/sending.rs), `a_session_that_asks_reads_a_message_after_its_turn_or_in_it`)
  - [x] See which of several running sessions needs an answer, and answer it from the list.
  - [x] Be told outside the terminal that a turn finished or needs an answer.
  - [x] Limit a headless run, get a structured answer from one, and leave nothing behind.
- [x] **M10 — Agent visibility.** Show what running agents cost and changed. **Requires:** `F125`.
  The design is [agent visibility](../tech/visibility.md). Its end-to-end tests are the acceptance test. Its screens are built over the session connection (`F136`). [Usage records](../tech/usage-records.md) (`F188`, `F189`) are assigned here and do not gate the milestone.
  **Exit gate:**
  - [x] See what the last turn changed, comment on it, and send the comments.
  - [x] Read what a session and its agents cost, with no total when a price is unknown.
- [x] **M11 — Providers.** Set up any provider with little typing, over five APIs, and let a model decide permissions. **Requires:** `F9`, `F14`, `F103`, `F124`, `F126`, `F127`, `F179`, `F185`.
  The designs are [provider setup](../tech/provider-setup.md), [provider APIs](../tech/provider-apis.md), and [auto permissions](../tech/auto-permissions.md). Their end-to-end tests are the acceptance test. The provider APIs (`F9`) come first, then discovery (`F126`), then provider management (`F103`), so that every preset works and setup can list models on the day it ships. The APIs are `chat_completions`, `messages`, `responses`, `interactions`, and `generate_content`. Expanded Chat Completions field coverage (`F112`) has shipped and does not gate the milestone. The SDK contract pass (`F122`) has landed. What the new encoders still need from the SDK is in [provider APIs](../tech/provider-apis.md#contract-changes).
  **Exit gate:**
  - [x] Run a session through each of the five APIs.
  - [x] Edit the context and switch APIs in a session that holds thinking, with no request rejected.
  - [x] Add a known provider with only a key, then pick from the models it offers.
  - [x] Set an effort level on a model with no capabilities in config.
  - [x] Continue a session on a backup model when a provider is down.
  - [x] Run in `auto`, with an ordinary model and with a decision model, and see which commands were held back or asked about and why.
  - [x] Accept images and PDFs. ([E2E](../../testing/e2e/tests/attach.rs))
- [x] **M12 — Session management.** Find, inspect, and steer sessions, and write prompts faster. **Requires:** `F8`, `F23`, `F26`, `F34`, `F90`, `F93`, `F128`, `F135`.
  The designs so far are [fork worktrees](../tech/fork-worktrees.md), [named shells](../tech/named-shells.md), [storage and memory limits](../tech/storage.md), the [session library](../tech/session-library.md), [voice input](../tech/voice.md), [terminal attachments](../tech/terminal-attachments.md), and [vim-style editing](../tech/vim-editing.md). Editing ergonomics (`F28`) shipped ahead of the milestone and does not gate it. Configurable [title and status rows](../tech/title-and-status-rows.md) (`F155`), [start and resume options](../tech/starting-sessions.md) (`F169`, `F172`), small administration commands (`F170`), shell completions (`F171`), and [agent mentions](../tech/agent-mentions.md) (`F178`) are assigned here and do not gate it either.
  **Exit gate:**
  - [x] Search past prompts and sessions, and export, archive, and delete a session. ([E2E](../../testing/e2e/tests/session_rm.rs))
  - [x] Paste an image into the prompt field.
  - [x] Dictate a prompt and edit it before sending.
  - [x] Fork an earlier turn into its own worktree with that turn's files, and bring its changes back.
  - [x] Stay under a storage limit with no conversation lost, and see what takes the space.
  - [x] Activate a virtual environment once in a named shell and use it in later commands. ([E2E](../../testing/e2e/tests/named_shells.rs))
- [ ] **M13 — Hardening and release.** Prove performance, security, and coverage, then ship binaries. **Requires:** `F61`, `F62`, `F64`, `F75`, `F76`, `F89`, `F105`, `F119`, `F129`.
  The design for binaries, installing, and updating is [distribution and updates](../tech/distribution.md). Measuring the permission reviewer (`F133`) and `servo uninstall` (`F173`) are assigned here and do not gate the milestone.
  **Exit gate:**
  - [x] Manage configuration through the documented CLI and slash surfaces. ([CLI E2E](../../testing/e2e/scenarios/config-admin.yaml), [override E2E](../../testing/e2e/scenarios/config-override.yaml), [edit E2E](../../testing/e2e/scenarios/config-edit.yaml), [TUI E2E](../../testing/e2e/tests/tui.rs), `config_reads_and_writes_the_user_file_from_the_surface`; [docs](../../docs/content/latest/reference/commands/config.mdx))
  - [x] Publish the versioned documentation site at getservo.dev.
  - [ ] Record performance evidence against the targets.
  - [ ] Close every finding of the security review.
  - [ ] Record the first benchmark baseline.
  - [x] Install a release binary, complete first run, and update it.
- [ ] **M14 — Mac app.** Work in Servo all day from a native Mac app, with GitHub in it and in the terminal. **Requires:** `F27`, `F59`, `F66`, `F67`, `F86`, `F95`, `F157`, `F158`.
  The designs are the [Mac app](../tech/mac-app.md) and [`servo rpc`](../tech/rpc.md), which every later app uses too. Their tests are the acceptance test. The session connection (`F65`) ships earlier, with detached sessions.
  [GitHub sign-in and mentions](../tech/github.md) (`F95`) come before the app, which offers the sign-in. [Auto-merge](../tech/auto-merge.md) (`F59`) builds on them.
  [Obsidian's Markdown in files](../tech/linked-files.md) (`F240`) is assigned here and does not gate the milestone.
  **Exit gate:**
  - [ ] Start, steer, interrupt, and finish a real change in the app, with the same session open in the terminal.
  - [ ] See every session that needs an answer, and answer one from a notification.
  - [ ] Install a signed release, and update it.
  - [ ] Start a session from Shortcuts and from Finder, and see what is working in a widget.
  - [ ] Inspect a session's events and requests.
  - [ ] Resolve GitHub issue and PR mentions.
  - [ ] Show a PR run the owner can review and stop, with no merge without explicit authorization.
  - [x] Apply a theme.
- [x] **M15 — Automations.** Start or wake a session on a schedule or a trigger, inside the owner's limits. **Requires:** `F100`.
  The design is [automations](../tech/automations.md). Its tests are the acceptance test. Attaching over SSH (`F137`) is assigned here and does not gate the milestone.
  **Exit gate:**
  - [x] Run a scheduled automation, review what it did, and stop it.
  - [x] Let the model write a check, approve it, and have it start a run.
  - [x] Answer a run that waits, and reach a day's limit.
- [ ] **M16 — Web interface.** Use Servo from a browser. **Requires:** `F71`.
  The design is the [web interface](../tech/web.md). Its tests are the acceptance test. It is built on `servo rpc` (`F157`), and the Linux and Windows apps share it. Changes and agents (`F163`) and passkeys (`F162`) follow and do not gate the milestone. Diff review with accept and reject (`F115`) is assigned here and does not gate the milestone.
  **Exit gate:**
  - [ ] Send a turn, inspect the result, and interrupt it from the browser.
  - [ ] Answer a question from a phone.
  - [ ] Refuse everyone else who can reach the address.
- [ ] **M17 — Canvases.** Show pages, a browser, and the canvases of plugins beside the conversation. **Requires:** `F68`, `F164`, `F165`, `F166`.
  The designs are [canvases](../tech/canvases.md) and the [browser canvas](../tech/browser.md). Their tests are the acceptance test. Pages come first, then the browser, then panels. Local servers in the sandbox (`F166`) and the prototype for Chromium (`S743`) need no app and can come at any time before.
  **Exit gate:**
  - [ ] Open a page the model made, point at something on it, and have the model change it.
  - [ ] Have the model start a dev server in the sandbox, open it, find an error, and fix it, and take over once.
  - [ ] Use a panel of an MCP server and one of a plugin.
  - [ ] Show that a page that tries to send something away cannot, in the Mac app.
- [ ] **M18 — Linux app.** Put the web interface in an app of its own on Linux. **Requires:** `F160`.
  The design is the [Linux app](../tech/linux-app.md), and its tests are the acceptance test.
  **Exit gate:**
  - [ ] Install the app on Ubuntu and Debian, and work in a session with notifications.
  - [ ] Update it to the next version while a session works.
  - [ ] Show that a page that tries to send something away cannot, in the Linux app.
- [ ] **M19 — Agent Plugins and editors.** Install Agent Plugins, and run inside an editor. **Requires:** `F51`, `F73`, `F80`, `F184`, `F183`.
  Memory (`F131`) and programmatic tool calling (`F132`), which is a proposal, are assigned here, after the rest, and do not gate the milestone.
  **Exit gate:**
  - [x] Invoke a user hook at documented points. ([E2E](../../testing/e2e/tests/hooks.rs))
  - [ ] Install one package in the Agent Plugins format and one in Claude Code's, and use a skill, an MCP server, and a hook of each.
  - [ ] Send a turn, inspect the result, and interrupt it from the ACP editor.
- [x] **M20 — Workflows and web search.** Run reviewable workflows, and search the web. **Requires:** `F56`, `F58`.
  Reflection (`F194`), which also suggests workflows, is assigned here, after them, and does not gate the milestone.
  [Search](../tech/web-search.md) is built, and so is [reading a page](../tech/web-pages.md).
  Goals (`F175`) are built. Loops (`F176`) are parked by the owner and do not gate the milestone.
  **Exit gate:**
  - [x] Show a recorded workflow outcome.
  - [x] Search the web and read a page inside the network policy.
- [ ] **M21 — Platforms.** Run with Linux and container sandboxes, and on more clouds. **Requires:** `F39`, `F40`, `F130`.
  Cloud sessions (`F138`) are a proposal. Native Windows runtime (`F41`), its distribution (`F120`), and an app for it (`F161`) are optional, come last, and do not gate.
  **Exit gate:**
  - [ ] On Linux and container backends, demonstrate workspace containment, interrupt, and resume.
  - [ ] Sign in to Bedrock and Vertex.
- [ ] **M22 — Workspaces.** Hand work to a coordinator that runs many sessions, and answer what needs the owner in one place. **Requires:** `F229`.
  This is a proposal, at the back of the roadmap by the owner's choice. Nothing is designed yet. Setting a session aside (`F230`) is assigned here and does not gate the milestone.
  **Exit gate:**
  - [ ] Ask the coordinator for two pieces of work, answer a question of one from the Inbox, and open an artifact that the other made.
- [ ] **M23 — A project as a graph.** See how the files and the code of a project hang together. **Requires:** `F241`, `F242`.
  This is a proposal, last on the roadmap by the owner's choice. The index of the code (`F242`) comes last in it and is built only if a measurement shows that it helps. If the owner drops it then, it no longer gates.
  **Exit gate:**
  - [ ] Open the graph of a project with 600 Markdown files, find one that nothing links to, and open it.
  - [ ] Show the numbers of the index against `rg` alone, and the owner's decision on them.
