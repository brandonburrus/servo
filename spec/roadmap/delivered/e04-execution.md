---
type: Roadmap
title: "E4 Execution Engine: delivered"
description: "Finished features and slices of the Execution Engine epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E4 — Execution Engine: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e04-execution.md](../open/e04-execution.md)

- [x] **F31 — Local bash execution** (M1) ([shell](../../../core/src/shell.rs), [executor](../../../core/src/exec/none.rs))
  - [x] **S84** — Run fresh bash with closed stdin and the requested directory, without persisting its environment or working directory.
  - [x] **S85** — Clamp timeouts, stop the process group on timeout or interrupt, and report the outcome.
  - [x] **S86** — Stream bounded output; preserve head and tail or a binary marker, name the saved output, and report a capture failure.
  - [x] **S87** — Strip configured secrets from the command environment and identify the unsandboxed executor honestly.
  - [x] **S437** — Name spilled outputs sequentially in session `outputs/`, continuing after existing files.
  - [x] **S438** — Export `SESSION` for every command and name spills through it after environment stripping.
  - [x] **S431** — Require nonblank `command` and `description`, refusing incomplete calls before execution.
  - [x] **S432** — Strip terminal control sequences from inline results while preserving raw bytes in metadata and spills.
- [x] **F32 — Orphaned process recovery** (M1) ([ADR-0008](../../adr/0008-reconcile-an-orphaned-command.md), [ADR-0009](../../adr/0009-record-a-reaped-command-in-the-log.md), [crash scenarios](../../../testing/e2e/tests/scenarios.rs))
  - [x] **S88** — Guard the process group on spawn and reconcile it on resume before reading config, task input, or history.
  - [x] **S89** — Stop verified groups, report uncertain outcomes instead of signalling unverified processes, and carry verdicts through a later interrupted resume.
  - [x] **S90** — Record `command.reaped` and tell the resumed model whether the interrupted call should be checked before repeating it.
- [x] **F35 — macOS containment** (M3) (after `S129`) ([ADR-0015](../../adr/0015-macos-containment-policy-and-egress.md), [executor](../../../plugins/sandbox/src/lib.rs))
  - [x] **S98** — Default to a pluggable macOS executor with workspace, temp, and session writes and network off.
  - [x] **S99** — Enforce protected paths and the documented dispatcher socket boundary.
  - [x] **S100** — Verify model commands use the selected executor, with job and persistent-shell paths covered by their features.
  - [x] **S101** — Make hosted plugin operations' separate trust boundary visible; do not imply they are automatically sandboxed.
  - [x] **S303** — Enforce project network allowlists in the macOS executor and record denied host and port without payloads.
  - [x] **S304** — Add `servo sandbox status [--json]` reporting executor, network mode, allowlist, and protected paths.
  - [x] **S354** — Add read-only `/sandbox` showing running session posture, protected paths, and granted escalations.
- [x] **F36 — Sandbox escalation and approvals** (M3) (after `F35`) ([ADR-0018](../../adr/0018-sandbox-escalation-in-the-tool-path.md), [tool path](../../../core/src/session/escalation.rs), [executor](../../../plugins/sandbox/src/grant.rs))
  - [x] **S102** — Request one-command escalation after denial and record approval resolution without rerunning denials.
  - [x] **S103** — Add `servo run --approve never|always` overriding headless approval policy, defaulting to never.
  - [x] **S104** — Prove an approved rerun does not change the default executor or authorize subsequent commands.
  - [x] **S370** — Add `/permissions [ls]` showing approval policy and session escalations while preventing standing grants.
- [x] **F37 — Project trust** (M3) (after `F17`)
  - [x] **S105** — Require an explicit trust decision before allowing a project to register external plugins or commands.
  - [x] **S106** — Keep trusted projects from overriding user-only credentials or weakening sandbox policy.
- [x] **F33 — Background jobs** (M5) (P2) (after `F31`, `F42`, `F45`) ([ADR-0036](../../adr/0036-session-owned-background-jobs.md), [background](../../../core/src/background.rs), [plugin](../../../plugins/jobs/src/lib.rs), [E2E](../../../testing/e2e/tests/scenarios.rs), `background_jobs_start_wake_log_list_and_stop_with_the_session`, [docs](../../../docs/content/latest/use/background-jobs.mdx))
  - [x] **S91** — Add `job start [--name NAME] -- <command...>` executing through the executor and returning an ID. ([background](../../../core/src/background.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S92** — `job list` reports ID, optional name, status, age, log size, and whether output was truncated. ([command](../../../plugins/jobs/src/command.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S93** — Add nonblocking `job wake` for running jobs, reporting settled status in a developer activation message. ([command](../../../plugins/jobs/src/command.rs), [actor](../../../core/src/actor.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S232** — Add `job logs <id>` with tail and byte offsets, capping stored output at `jobs.max_log_bytes`. ([settings](../../../plugins/jobs/src/settings.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S233** — `job kill <id>` stops the job's process group and reports the terminal state. ([background](../../../core/src/background.rs), [tests](../../../plugins/jobs/src/command.rs))
  - [x] **S371** — Add `/jobs [list|logs|kill]` sharing job records with the model and never starting jobs. ([slash](../../../plugins/jobs/src/slash.rs), [docs](../../../docs/content/latest/reference/slash-commands/jobs.mdx))
  - [x] **S234** — The session-end hook stops any still-running session-owned jobs before closing the session. ([hooks](../../../plugins/jobs/src/hooks.rs), [core](../../../core/src/background.rs))
  - [x] **S94** — Define and verify what resume does with orphaned jobs using the executor's guard/reconcile contract. ([E2E](../../../testing/e2e/tests/scenarios.rs), `a_background_job_left_by_a_killed_session_is_reaped_on_resume_with_the_plugin_off`)
  - [x] **S455** — Verify jobs run through the selected executor, including under macOS containment (split from `S100`). ([background](../../../core/src/background.rs), [sandbox tests](../../../plugins/sandbox/src/lib.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S477** — Publish `servo-agent-plugin-jobs` via its manifest, letting the planner derive dependency order. ([ADR-0038](../../adr/0038-publish-the-jobs-plugin.md))
- [x] **F38 — Command permissions** (M8) (P1) (after `F36`, `F37`) ([ADR-0054](../../adr/0054-command-permissions.md), [spec](../../tech/permissions.md))
  - [x] **S514** — Read each `bash` call into a syntax tree and decide every command in it, wherever it is nested, where a hostile or oversized line is unreadable and never ends the process.
  - [x] **S107** — Apply `permissions.commands`, a map from a command glob to `allow`, `ask`, or `deny`, in every mode and every subagent, where the strictest match wins and `/permissions` says which entry decided and where it came from.
  - [x] **S546** — Apply `permissions.files` to the paths written in a command before it runs, and in the `macos` sandbox while it runs, including renames, links, and moved folders, saying so where no sandbox enforces it.
  - [x] **S515** — Add `permissions.mode` with `all` and `manual`, changed by config, `--permissions`, `/permissions`, or a key, and saved with the session.
  - [x] **S547** — Run a built-in list of read-only commands without asking in `manual`, only when the real tool runs with options it accepts, below any rule and switchable off.
  - [x] **S108** — Ask the owner about a line with no, once, this session, and always, with an editable glob and a reason the model is told.
  - [x] **S548** — Keep a session's answers and mode in its log, so a resume has them, list them, and forget them on request.
  - [x] **S549** — Refuse what needs an answer in a headless run and list it at the end, or end the run with `--on-ask fail`, and give a nested `servo run` no more than its parent has.
  - [x] **S516** — Send a child's question to the surface that owns its top session, labelled, queued, and held until the owner is not typing (after `F54`).
  - [x] **S590** — Let the owner allow an MCP tool that carries no tag for read-only agents, by naming it in `permissions.commands` (after `F54`).
  - [x] **S517** — Let a project add `ask` and `deny` entries or a stricter mode, and refuse anything looser there.
  - [x] **S518** — Check a Servo command again when it is invoked, so a script cannot reach one that the parsed line did not show.
  - [x] **S550** — Let a `permission_request` hook deny or allow a command that would be asked about, never one a rule denies.
- [x] **F124 — Model-decided permissions** (M11) (P2) (after `F38`) ([ADR-0064](../../adr/0064-auto-refuses-first.md), [spec](../../tech/auto-permissions.md))
  - [x] **S519** — Add the `auto` mode, in which a reviewer plugin checks each command that no rule decides, sees the owner's messages and earlier commands but never command output, and asks the owner when a review fails. ([core](../../../core/src/review.rs), [plugin](../../../plugins/reviewer/src/lib.rs), [E2E](../../../testing/e2e/tests/auto/reviewed.rs), [docs](../../../docs/content/latest/use/permissions.mdx))
  - [x] **S560** — Refuse a flagged command with the reason, and ask the owner when it comes again, when its kind is flagged again, or after three in a row or ten in total, counted from the owner's last message. ([E2E](../../../testing/e2e/tests/auto/flagged.rs), [terminal](../../../testing/e2e/tests/tui/auto.rs))
  - [x] **S561** — Run plain project edits without a review when the sandbox is on and checkpoints confirm they can undo them, keeping the restore point from the owner's latest message. ([core](../../../core/src/permissions/plain.rs), [checkpoints](../../../plugins/checkpoints/src/shadow.rs), [E2E](../../../testing/e2e/tests/auto/edits.rs))
  - [x] **S562** — Choose the reviewer with `model.permissions`, then `model.decision`, then `model.default`, from the owner's config only, and take a policy in plain words that a project can only tighten. ([E2E](../../../testing/e2e/tests/auto/choosing.rs), [policy](../../../testing/e2e/tests/auto/policy.rs))
  - [x] **S520** — Let a decision model such as Jev fill `model.permissions` or `model.decision` through the built-in `systemone` API, with a cutoff for each model. ([E2E](../../../testing/e2e/tests/auto/kinds.rs))
- [x] **F209 — A reviewer by default** (M11) (P1) (after `F124`, `F179`) ([ADR-0143](../../adr/0143-auto-is-the-default-mode.md), [spec](../../tech/auto-permissions.md#when-auto-is-only-the-default), [docs](../../../docs/content/latest/use/permissions.mdx))
  - [x] **S990** — Start in `auto` where nobody set a mode, in `manual` with the reason when no model can review, and in `all` without the reviewer's plugin. `servo run` ends with `2` before any cost instead of asking. ([core](../../../core/src/permissions/state.rs), [E2E](../../../testing/e2e/tests/auto/default.rs))
  - [x] **S991** — Have the small model of the owner's provider review where no reviewer was named, with the owner's own model behind it. ([presets](../../../core/src/config/presets.rs), [core](../../../core/src/review.rs))
  - [x] **S992** — Ask in the first setup who checks commands, with what each choice costs and who receives the commands, and name the reviewer once to an owner who updated. ([setup](../../../plugins/tui/src/setup/reviewing.rs))
- [x] **F34 — Named shells** (M12) (P2) (after `F31`) ([ADR-0060](../../adr/0060-named-shells-are-saved-state.md), [spec](../../tech/named-shells.md), [state](../../../core/src/shell/named.rs), [E2E](../../../testing/e2e/tests/named_shells.rs))
  - [x] **S95** — Keep the folder and exported variables between commands that name the same `shell`, each in a fresh process.
  - [x] **S96** — Keep at most eight shells in memory, and say in the result when a command's state was not saved, a shell is new, or one was replaced.
  - [x] **S97** — Hold the sandbox, withheld variables, and permission rules in a named shell, and apply the read-only list only when no changed variable could alter what runs.
  - [x] **S444** — Record named-shell latency against the documented target. ([bench](../../../core/benches/shell.rs), [result](../../tech/named-shells.md#performance-targets))
- [x] **F187 — Wakes** (M12) (P2) (after `F33`, `F54`) ([ADR-0111](../../adr/0111-waiting-is-a-command-of-its-own.md), [spec](../../tech/wakes.md))
  - [x] **S884** — Tell the model once that a job ended, however many `job wake` calls cover it, and start no turn for a wake with nothing new to say.
  - [x] **S885** — Take a job that the model stops with `job kill` out of every wake, and still wake the model when the owner or another job stops one.
  - [x] **S886** — Wait with `wake [all | any | <id>...] [--only agents|commands]` in place of `job wake` and `agent wake`, which exit `2` and name the new line. The help and the prompt say that ending the turn is safe, `job list` shows `wake armed`, and `job kill` and an ended job's status name the job. A session has it when it has `job` or `agent`. This slice and each one after it add their own lines to the help.
  - [x] **S887** — Arm a wake as a job starts with `job start --wake`, and leave one out of `all` and `any` with `--exclude`. The two together exit `2`, and an excluded job that ends by itself is told with the next wake.
  - [x] **S888** — Wake after a time with `wake --within TIME`, naming what still runs and stopping nothing.
  - [x] **S889** — Wake on a line of a job's redacted log with `wake <id> --on-output TEXT`, or when the job ends first.
- [x] **F206 — A wake at a time** (M20) (P2) (after `F187`) ([ADR-0111](../../adr/0111-waiting-is-a-command-of-its-own.md), [spec](../../tech/wakes.md))
  - [x] **S963** — Wake after a time with `wake --in TIME` and nothing else to wait for, one for each session, up to 50 in a row without a message from the owner. ([core](../../../core/src/wake/tests.rs))
  - [x] **S964** — Show the time that is left over the prompt and in `/jobs`, where the owner can stop the wait.
- [x] **F192 — Long commands** (M12) (P2) (after `F33`, `F187`) ([ADR-0120](../../adr/0120-a-long-command-becomes-a-job.md), [spec](../../tech/long-commands.md))
  - [x] **S907** — Turn a `bash` call without a `timeout` into a background job at `bash.default_timeout_s`, in the same process, with its output so far, its permissions, and a wake. A `timeout` that the model sets still kills, and so does the default one without the `job` command. ([core](../../../core/src/shell/tests/handover.rs), [E2E](../../../testing/e2e/scenarios/long-command.yaml))
  - [x] **S908** — List such a job in `job list` and `/jobs` under the call's description, and end its row in the terminal with `→ Job 3 · 2m`.
- [x] **F166 — Local servers in the sandbox** (M17) (P2) ([ADR-0087](../../adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md), [spec](../../tech/executors.md#listening-on-this-computer), [listen](../../../core/src/permissions/listen.rs), [grants](../../../core/src/grants.rs), [sandbox](../../../plugins/sandbox/src/profile.rs), [jobs](../../../plugins/jobs/src/command.rs), [e2e](../../../testing/e2e/scenarios/local-server.yaml), [docs](../../../docs/content/latest/use/sandbox.mdx))
  - [x] **S750** — Let a job listen on the ports that it names and the owner allows, and end it when others could reach it.
  - [x] **S751** — Let commands connect to the local ports that the owner lists in config, and never to Servo's own.
- [x] **F208 — Commands Servo always refuses** (M13) (P2) (after `F38`) ([ADR-0140](../../adr/0140-servo-refuses-a-few-commands-by-itself.md), [spec](../../tech/permissions.md#commands-servo-always-refuses))
  - [x] **S987** — Refuse administrator rights, the loss of the home or a system folder, an erased disk, and a few more in every mode, by what a command is aimed at. ([core](../../../core/src/permissions/harmful.rs), [tests](../../../core/src/permissions/tests/harmful.rs), [docs](../../../docs/content/latest/use/permissions.mdx))
  - [x] **S988** — Let an entry of the owner's that names the harm take one back, never a project's, and list them in `/permissions`.
- [x] **F213 — A sandbox that asks less** (M13) (P1) (after `F35`) ([ADR-0149](../../adr/0149-commands-read-servos-files-and-use-the-network.md), [spec](../../tech/executors.md#macos-containment), [docs](../../../docs/content/latest/use/sandbox.mdx))
  - [x] **S1008** — Let commands read Servo's config, sessions, automations, and memory, and what is no key in `~/.ssh`, and write none of it. ([paths](../../../sdk/src/paths.rs), [profile](../../../plugins/sandbox/src/profile.rs), [tests](../../../plugins/sandbox/src/tests.rs))
  - [x] **S1009** — Open the network where nobody set a mode, and take host rules without a mode as an allowlist. ([config](../../../core/src/config/extract.rs), [tests](../../../core/src/config/tests.rs))
  - [x] **S1010** — Let package managers write caches that nothing outside the sandbox runs from, and ask once when a build needs new crates. ([caches](../../../plugins/sandbox/src/caches.rs), [tests](../../../plugins/sandbox/src/caches/tests.rs))
  - [x] **S1011** — Keep the network off for a run that a stranger can have a say in. ([executor](../../../core/src/exec/offline.rs), [checks](../../../plugins/automations/src/check/github.rs), [tests](../../../plugins/automations/src/check/github/tests.rs))
- [x] **F39 — Linux containment** (M21) (P5) (after `F31`, `S129`)
  - [x] **S109** — Choose a backend by what supported kernels allow, and hold commands to the workspace policy with it, for owners who turn it on ([Linux containment](../../tech/executors.md#linux-containment), [ADR-0164](../../adr/0164-bubblewrap-holds-commands-on-linux.md)). Break-out attempts run in CI on Ubuntu 22.04, 24.04, and 26.04 (`plugins/sandbox/src/linux/tests.rs`).
  - [x] **S1037** — Hold host rules, the ports of jobs, and the script of an automation ([ADR-0165](../../adr/0165-servo-carries-a-linux-commands-connections.md)). Tested with a real bubblewrap in `plugins/sandbox/src/linux/tests.rs`, `cli/src/automation/script/tests.rs`, and `testing/e2e/tests/permissions.rs`.
  - [x] **S110** — Make it the default where bubblewrap runs, with rerun questions for what was refused, and one line and a `servo doctor` check where it cannot ([ADR-0168](../../adr/0168-linux-has-a-sandbox-where-one-can-run.md)). Tested in `plugins/sandbox/src/linux/tests.rs`, `plugins/sandbox/src/linux/heard/tests.rs`, and `testing/e2e/tests/permissions.rs`.
