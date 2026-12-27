---
type: Architecture Decision Record
title: "ADR-0120: A command that reaches the default time limit becomes a job"
description: The default time limit of a bash call hands the running process to the session's background jobs, and only a timeout that the model sets kills it.
tags: [spec, adr, jobs, bash]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0120: A command that reaches the default time limit becomes a job

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0036](0036-session-owned-background-jobs.md)

## Context

A `bash` call that sets no `timeout` was killed after 120 seconds. A build or a test run that takes three minutes lost its work, and the model ran
it again with a longer `timeout` or as a job. The model often cannot know beforehand how long a command takes. Background jobs, and wakes
that tell of their end, now exist.

## Decision

1. **The default limit is soft.** When `bash.default_timeout_s` passes and the call set no `timeout`, the same process goes on as a background job,
   and the call returns the output so far, the job's number, and an armed wake.
2. **A `timeout` that the model sets is hard**, and `bash.max_timeout_s` caps it.
3. **The job has no time limit**, as one of `job start` has none. A command that hangs is no longer killed by default. The model can kill it.
4. **Without the `job` command the default stays hard**, because the model could neither read nor stop the job.
5. **There is no new setting.**
6. **Foreground commands stay apart from jobs until that moment.** [ADR-0036](0036-session-owned-background-jobs.md) keeps two launch paths, two guard
   folders, and no grant in a job. The guard and the process now move from the first to the second, and a sandbox rerun takes its
   grant along, because the owner allowed that run of the command.

## Alternatives Considered

- **A second, shorter setting for the handover**, such as 60 seconds. Two limits have to be explained and kept in order, and the default alone gives the same.
- **Start every command as a job.** Each one would take a number and a log, for the few that are long.
- **Kill it, and tell the model to use `job start`.** That is the lost work this is about.
- **Keep a hard limit on the job**, such as `bash.max_timeout_s`. It would kill long work that nobody asked to limit, and no other job has one.

## Consequences

- A slow command costs at most the default limit of waiting, and never its work.
- A command that waits forever holds a job until the session ends. A headless run stays until its wake fires, so one that must end needs `--max-time`.
- A result can now say that a command is still running, so whatever reads `tool.finished` has to look at `job` before `exit_code`.

## Related

- [Long commands](../tech/long-commands.md) · [Wakes](../tech/wakes.md) · [Executors](../tech/executors.md)
