---
type: Technical Spec
title: Long commands
description: "What happens when a bash call reaches the default time limit: it goes on as a background job, with its output, its permissions, and a wake."
tags: [spec, tech, jobs, bash]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# Long commands

**Status**: Delivered · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F192`) · **Decisions**: [ADR-0120](../adr/0120-a-long-command-becomes-a-job.md)

A `bash` call that reaches the default time limit goes on as a background job. The model reads what the command printed so far and the
number of the job, and it is woken when the job ends.

## When

| The call | At its limit |
|---|---|
| Sets no `timeout`, in a session that has the `job` command | Becomes a job after `bash.default_timeout_s` (120) |
| Sets a `timeout` | Is killed, as [the table of the bash tool](agent-loop.md#bash-tool) says. `bash.max_timeout_s` caps the value |
| Is in a session without the `job` command: the `jobs` plugin is off, or the agent's [definition](subagents.md) leaves it out | Is killed |
| Is a command of the owner's, typed with `!` | Is killed |

- **There is no setting of its own.** `bash.default_timeout_s: 60` hands a command over after a minute.
- **Time that a question waits for the owner does not count**, as before. So a call that waits in `ask-user`, `agent run`, or a permission
  question is never handed over there.
- **When it cannot be made a job**, because its files cannot be written or nobody listens for wakes, it is killed as a call with a `timeout` is.

## The job

- **It is the same process.** Nothing is started again. Its record moves from `run/` to `jobs/run/<id>.guard` in one rename, so a Servo
  that is killed at any moment leaves exactly one record of it.
- **It is a job like one that `job start` made**: it has no time limit, stops with the session, and `job list`, `job logs`, `job kill`, `wake`,
  and `/jobs` take its number. It is named after the call's `description`.
- **Its log has all of its output**, also what came before. It is redacted as [every job's log](../adr/0057-redact-job-logs-as-written.md) is, by the
  pass that has read the output from its start, so a secret that the limit falls into is still found. When the output was already in
  `outputs/bash-<n>.txt`, that file moves into the log. If the earlier output could not be saved, the log starts with the shortened text.
- **A wake for it is armed** in the same step, as by [`job start --wake`](wakes.md#which-jobs-a-wake-covers).
- **An interrupt no longer stops it**, and neither does the end of the turn. A Servo command that was running in it goes on too.
- **It keeps what the call was allowed**: its settled commands, its guarded files, and the grant of a sandbox rerun, for this one run. From
  here on it asks the owner as a job does, and `ask-user` is refused.
- **A sandbox refusal after the handover is not offered a rerun**, as for any job.
- **A [named shell](named-shells.md)** stays as it was before the command, and the result says `state not saved: the command became job 3`.
- **`tool_after` hooks** run when it is handed over, with `job` set and no exit code. They do not run again when it ends.

## What the model reads

The [tool's text](agent-loop.md#bash-tool) says when this happens, with the configured number of seconds, wherever the session has the `job` command.
At the limit the result is:

```text
running job=3 120.0s
[This command reached the default time limit, so it goes on as background job 3. Nothing was stopped. A wake is armed for it, so you can
safely end your turn. `job logs 3` shows its output and `job kill 3` stops it.]
<the output so far, cut like any other>
```

The note is one line. When the output is cut, the marker names the log, `$SESSION/jobs/3.log`. With redaction on, the last words can be held
back until the log has them whole. The result is not an error.

`tool.finished` gets `job`, the number, and has neither `exit_code` nor `signal`. How the command ended is told by the wake.

## What the owner sees

The row of the command ends with `→ Job 3 · 2m` in place of `✓` or `✗` ([design](../DESIGN.md#command-block)). Folded work counts it as a background
job, as it counts `job start`.

## Testing

| Area | Cases |
|---|---|
| When | No `timeout`; a `timeout`; no `job` command; the owner's `!`; a failure to write the log |
| Output | Nothing yet; short; cut; a line and a character split by the limit; a secret split by it; binary |
| The job | Ends well, fails, is killed; its guard at each moment; an interrupt and the end of the turn; the session's end |
| Rights | A Servo command that runs across the handover, and one that starts after it; `ask-user` after it |
| Named shell | Unchanged after it, and the command can still end |
| After | `job list`, `job logs`, and `/jobs`; the wake; a resume |
