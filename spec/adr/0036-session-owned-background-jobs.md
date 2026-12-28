---
type: Architecture Decision Record
title: "ADR-0036: Session-owned background jobs"
description: A core-owned background process service supervises jobs through the session executor with host-owned logs and guards, while the jobs plugin owns the model command, metadata, and lifecycle bookkeeping.
tags: [spec, adr, plugins, sessions, jobs]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T00:22:33Z" }
---

# ADR-0036: Session-owned background jobs

**Status**: Accepted, amends [ADR-0008](0008-reconcile-an-orphaned-command.md), [ADR-0027](0027-settle-descendants-on-resume.md), amended by [ADR-0057](0057-redact-job-logs-as-written.md)
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amended by**: [ADR-0056](0056-subagents-are-background-jobs.md) · [ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0111](0111-waiting-is-a-command-of-its-own.md) · [ADR-0119](0119-a-call-leaves-no-process-behind.md) · [ADR-0120](0120-a-long-command-becomes-a-job.md)

## Context

Background jobs are ordinary commands (`F33`) that outlive the tool call that started
them. They must use the session's selected executor, inherit its environment policy
without carrying an approval grant, and leave guards that a later resume can reconcile.
They differ from foreground commands in three ways: their lifetime spans several tool
calls, a plugin exposes their model and owner surfaces, and they must still be stopped
when that plugin is disabled, reloaded, or its session-end hook times out.

The existing guard format and reconcile contract ([ADR-0008](0008-reconcile-an-orphaned-command.md),
[ADR-0027](0027-settle-descendants-on-resume.md)) fit jobs, but the foreground cleanup path
treats every guard in `<session>/run/` as a command owned by the current turn. Putting
jobs there would make `abandon_turn` kill them. Plugins also have no way to reach the
executor, the guard directory, or session-end cleanup; handing those internals to the
jobs plugin would let a plugin decide containment and duplicate process supervision
(`COR-8`).

## Decision

The host adds a **session-owned background process service** to the SDK, reachable from
`SessionHandle` by commands, hooks, and slash commands through the
`BackgroundProcesses` contract. The service, not the plugin:

- prepares and spawns through the session's selected executor, with the session's
  stripped and extra environment and `grant: None`;
- writes the executor's guard to `<session>/jobs/run/<job_id>.guard` (owner-only, id
  checked as one safe path component) and deletes it when the child ends normally;
- writes merged stdout and stderr to `<session>/jobs/<job_id>.log` (owner-only), capped
  by an atomically settable byte limit; output past the cap is discarded and the job is
  marked truncated;
- tracks live children for the session, signals their process groups, and waits for
  them;
- reconciles `<session>/jobs/run/` on resume, using the executor's guard and `reap`
  contract, and sweeps live children and remaining guards when the session ends,
  regardless of whether the jobs plugin is loaded.

The SDK child contract gains a cloneable `ProcessSignal` handle, so a waiter task can
own the child while a kill command signals its group concurrently, and
`Executor::prepare` lets an executor prepare its confinement inputs before a background
spawn. The service exposes start (job id, exact argv, caller cwd), status, wait,
kill, retry-reap, active lookup, unverified lookup, `stop_all`, non-blocking `wake`
and `set_wake_listener`, and log-cap configuration. Plugins choose neither executor
nor guard semantics.

`wake` takes a selector — every running job (`all`), the first to settle (`any`),
or one job id — arms a watch, and returns without blocking. It refuses an
unverified job rather than guessing its outcome and returns a terminal job's final
status immediately without arming; `all` and `any` skip unverified jobs when a
verified job runs and refuse when none is verified. When the selected jobs settle,
the service calls the installed wake listener with their statuses, including an
unverified settlement reported as unverified. Core turns each wake event into a
developer turn describing the statuses and pointing at `job list` and `job logs`:
the canonical log gains a `developer.message` carrying a `WakeTrigger`, the model
reads it as a developer-role message rather than user input, and a terminal surface
shows it as an activation note (`↵ Servo activated from N background job(s)
completing`). A wake waits behind a running turn, starts a turn when the session
is idle, and is dropped when the listener clears or the session ends. `wait` remains on the
host service and SDK as a blocking read for callers that need one.

The jobs plugin names jobs with plain decimal ids (`1`, `2`, `3`, ...), assigned in
increasing order, stores per-job metadata atomically under
`<session>/plugins/jobs/<id>.json`, and contributes the `job` command, `/jobs`, and
`SessionStart`/`SessionEnd` hooks. Core owns the process, its guard, and its log; the
plugin owns metadata and bookkeeping. A job's guard is removed by its supervisor on
normal exit and by reconciliation after a crash. The plugin maps a stale `running`
record whose guard is gone to `killed`; an `Unverified` guard is kept and reported as a
warning with its reason rather than claimed stopped. On plugin reload, the plugin asks
the service whether an id is still active before treating its guard as an orphan. The
supervisor records a wait failure as unverified with its reason and leaves the guard
for a later reap.

The plugin's `SessionEnd` hook stops its session's jobs (`SIGTERM`, the configured
grace period, then `SIGKILL` with a two-second settle), refreshes the records, and
raises its hook timeout to thirty seconds. After plugin hooks run, core unconditionally
runs the host sweep (`stop_all`), which targets every remaining live or unverified job
and re-reconciles unknown guards, so a disabled plugin, reload, or timed-out hook cannot
leave a job running.

The background service is separate from the foreground shell launch path. Foreground
commands keep their own launch and cleanup in `<session>/run/`, and `abandon_turn`
continues to reconcile only that directory; both paths share the executor, guard, and
reap contracts rather than one supervisor implementation. Jobs and their logs remain
excluded from forks along with plugin state.

## Alternatives Considered

### Put job guards in `<session>/run/`
- **Pros**: no new layout directory.
- **Cons**: turn cleanup and resume cleanup share one directory, so ending a turn would
  kill background jobs; adding an owner suffix to every guard still leaves one scanner
  with two lifetime rules.
- **Why rejected**: guard ownership is the lifetime boundary; a separate directory makes
  it structural.

### Let the jobs plugin own spawning and guards
- **Pros**: smaller SDK and core change.
- **Cons**: the plugin would need executor and guard internals, and every future
  background feature would repeat containment and reconcile logic; a disabled plugin
  could not be relied on to stop jobs.
- **Why rejected**: containment and process lifetime are host responsibilities.

### Rely only on the `SessionEnd` hook
- **Pros**: matches the plugin contribution table.
- **Cons**: a disabled plugin, reload, hook error, or five-second default timeout leaves
  a process running after the session closes.
- **Why rejected**: the session's process guarantee cannot depend on a removable hook.

### Keep metadata in `<session>/jobs/`
- **Pros**: everything about jobs sits together.
- **Cons**: plugin session state belongs under `plugins/<id>/`, which the host
  write-protects and excludes from forks; `jobs/` is the host-level process and output
  directory.
- **Why rejected**: metadata is plugin bookkeeping, while the process record and log are
  the host-level contract.

## Consequences

- **Easier**: jobs reuse the existing executor, environment, guard, and reap behavior.
  Core can stop jobs without loading the plugin. `/jobs` reads the same plugin records as
  the model command.
- **Harder**: the SDK adds a session service and a child control handle, all `ExecChild`
  implementations change mechanically, and session startup and end now have background
  reconciliation and a sweep in addition to plugin hooks.
- **Security**: jobs never inherit approval grants or credential-bearing environment
  additions. Logs are raw on disk and must be redacted whenever read by the model or the
  owner. Core write-denies `jobs/` so a plugin cannot alter job records, and guards use
  the existing guarded-process contract.
- **Follow-ups**: durable background jobs across restarts remain out of scope; a resumed
  session reconciles or reports them, and never adopts a process as a live child.

## Revisit When

- Jobs must survive a session restart or be attached to from another session.
- A non-process executor cannot supply guard or reap semantics for long-lived children.
- Background job state needs to merge with foreground shell supervision into one table.

## Related

[Tech spec: Plugin system](../tech/plugin-system.md) · [Tech spec: Sessions](../tech/sessions.md) ·
[ADR-0008](0008-reconcile-an-orphaned-command.md) · [ADR-0027](0027-settle-descendants-on-resume.md) ·
[ADR-0007](0007-sandbox-as-pluggable-executor.md) · [ADR-0018](0018-sandbox-escalation-in-the-tool-path.md)
