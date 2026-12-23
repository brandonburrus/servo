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
