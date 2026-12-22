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
  - [x] **S437** — Name a spilled output `bash-<n>.txt` in the session's `outputs/` directory, numbered from one and continuing after the highest number on disk, so a resume adds files instead of overwriting them.
  - [x] **S438** — Export `SESSION` as the session's directory for every command and name a truncated result's spill through it (`$SESSION/outputs/bash-1.txt`). It is injected after the strip list, so `bash.env_strip` cannot remove it.
  - [x] **S431** — Require `command` and `description` in the schema. A call that omits either, or sends a blank `description`, is refused as a tool result before it runs, so the model is asked again and the transcript shows no row. A call still being written is headlined with the model's own description, never the tool's name.
  - [x] **S432** — Give the model a command's output as text: `ESC [ … m` colours, `ESC ] …` strings, cursor moves, and control characters are stripped from the inline result, while `output_bytes`, `output_lines`, and a spilled file keep what the command wrote. The surface still draws the command's own colour inside the block's `DIM`.
- [x] **F32 — Orphaned process recovery** (M1) ([ADR-0008](../../adr/0008-reconcile-an-orphaned-command.md), [ADR-0009](../../adr/0009-record-a-reaped-command-in-the-log.md), [crash scenarios](../../../testing/e2e/tests/scenarios.rs))
  - [x] **S88** — Guard the process group on spawn and reconcile it on resume before reading config, task input, or history.
  - [x] **S89** — Stop verified groups, report uncertain outcomes instead of signalling unverified processes, and carry verdicts through a later interrupted resume.
  - [x] **S90** — Record `command.reaped` and tell the resumed model whether the interrupted call should be checked before repeating it.
- [x] **F35 — macOS containment** (M3) (after `S129`) ([ADR-0015](../../adr/0015-macos-containment-policy-and-egress.md), [executor](../../../plugins/sandbox/src/lib.rs))
  - [x] **S98** — Default to a pluggable macOS executor with workspace, temp, and session writes and network off.
  - [x] **S99** — Enforce protected paths and the documented dispatcher socket boundary.
  - [x] **S100** — Verify the command path uses the selected executor. The job path is verified by `S455` and named persistent shells by `S97`, each when its feature ships.
  - [x] **S101** — Make hosted plugin operations' separate trust boundary visible; do not imply they are automatically sandboxed.
  - [x] **S303** — Enforce a per-project network allowlist (hostnames and ports) in the macOS executor and record each denied connection by host and port without logging payloads.
  - [x] **S304** — `servo sandbox status [--json]` reports the selected executor, whether network is off, allowlisted, or open, the allowlist entries, and the protected paths in force.
  - [x] **S354** — `/sandbox` shows the same posture for the running session: live executor, network mode, allowlist, protected paths, and how many escalations were granted this session, whose extent `/permissions` lists (`S370`). It is read-only by design; a change goes through `/config` or the approval prompt (`F36`), so no slash command can widen a sandbox in one keystroke.
- [x] **F36 — Sandbox escalation and approvals** (M3) (after `F35`) ([ADR-0018](../../adr/0018-sandbox-escalation-in-the-tool-path.md), [tool path](../../../core/src/session/escalation.rs), [executor](../../../plugins/sandbox/src/grant.rs))
  - [x] **S102** — Request a one-command escalation after a detected denial. Record `approval.requested` followed by `approval.resolved` with `allow_once`, `allow_unsandboxed`, or `deny`; refusal and cancellation do not run the command again.
  - [x] **S103** — `servo run --approve never|always` overrides the user-only `permissions.approval.headless` policy for the run. Default to `never`; don't wait on a prompt in a headless run.
  - [x] **S104** — Prove an approved rerun does not change the default executor or authorize subsequent commands.
  - [x] **S370** — `/permissions [ls]` shows the approval policy in force for the session and for headless runs, and every escalation granted this session with its extent. It narrows or inspects only: widening still needs the approval prompt (`S102`) or a config change, so one keystroke cannot grant standing access.
- [x] **F37 — Project trust** (M3) (after `F17`)
  - [x] **S105** — Require an explicit trust decision before allowing a project to register external plugins or commands.
  - [x] **S106** — Keep trusted projects from overriding user-only credentials or weakening sandbox policy.
- [x] **F33 — Background jobs** (M6) (P2) (after `F31`, `F42`, `F45`) ([ADR-0036](../../adr/0036-session-owned-background-jobs.md), [background](../../../core/src/background.rs), [plugin](../../../plugins/jobs/src/lib.rs), [E2E](../../../testing/e2e/tests/scenarios.rs), `background_jobs_start_wake_log_list_and_stop_with_the_session`, [docs](../../../docs/content/latest/use/background-jobs.mdx))
  - [x] **S91** — `job start [--name NAME] -- <command...>` runs through the selected executor in the caller's directory and returns a job ID immediately. ([background](../../../core/src/background.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S92** — `job list` reports ID, optional name, status, age, log size, and whether output was truncated. ([command](../../../plugins/jobs/src/command.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S93** — `job wake [all | any | <job-id>]` arms a non-blocking wake for running jobs, reports an already terminal job's status immediately, refuses unverified jobs, and wakes the session with a developer message carrying a `WakeTrigger` that reports the settled statuses without appearing as user input, shown in the terminal as a primary cyan `↵` activation note (`Servo activated from N background job(s) completing`) in dim italic text; the blocking `wait` stays on the host service and SDK. ([command](../../../plugins/jobs/src/command.rs), [actor](../../../core/src/actor.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S232** — `job logs <id> [--tail LINES] [--from BYTE]` reads captured log output by tail or incrementally; cap stored output at `jobs.max_log_bytes`. ([settings](../../../plugins/jobs/src/settings.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S233** — `job kill <id>` stops the job's process group and reports the terminal state. ([background](../../../core/src/background.rs), [tests](../../../plugins/jobs/src/command.rs))
  - [x] **S371** — `/jobs [list|logs <id>|kill <id>]` gives the owner the same window the model has, so a running job can be seen and stopped without asking the model; it reads the same records as `S92`/`S232` and never starts a job of its own. ([slash](../../../plugins/jobs/src/slash.rs), [docs](../../../docs/content/latest/reference/slash-commands/jobs.mdx))
  - [x] **S234** — The session-end hook stops any still-running session-owned jobs before closing the session. ([hooks](../../../plugins/jobs/src/hooks.rs), [core](../../../core/src/background.rs))
  - [x] **S94** — Define and verify what resume does with orphaned jobs using the executor's guard/reconcile contract. ([E2E](../../../testing/e2e/tests/scenarios.rs), `a_background_job_left_by_a_killed_session_is_reaped_on_resume_with_the_plugin_off`)
  - [x] **S455** — Verify jobs run through the selected executor, including under macOS containment (split from `S100`). ([background](../../../core/src/background.rs), [sandbox tests](../../../plugins/sandbox/src/lib.rs), [E2E](../../../testing/e2e/scenarios/background-jobs.yaml))
  - [x] **S477** — Publish `servo-agent-plugin-jobs` as the sixteenth crate, after `servo-agent-plugin-checkpoints` and before `servo-agent` in `scripts/publish-crates.sh` and the release skill, at the next release. See [ADR-0038](../../adr/0038-publish-the-jobs-plugin.md).
