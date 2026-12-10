# ADR-0008: Reconcile a command that outlives a killed servo

**Status**: Proposed
**Date**: 2026-12-09
**Deciders**: @brandonburrus

## Context

A bash call runs in its own process group, and every ordinary exit path kills that group before it leaves: a timeout, a completed turn, an interrupt, a panicking process unwinding. `kill -9` is the one path that skips it, and it is also the one an owner reaches for when a session hangs on a stuck command. What is left is a command still writing to a workspace no one is watching, and a resumed session that folds the log, sees a turn that never finished, and starts issuing new commands beside it.

The log is no help: `tool.started` records the call id and the command, not a pid, and a resumed process has no way to find the group from its own state. Something has to outlive the process.

## Decision

The executor owns a **process-group record**. Right after a spawn, before any output is read, the child writes one line to `<session>/run/<servo_pid>-<ordinal>.guard`:

```text
<executor id>\t<pgid>\t<process start, ms since the epoch>
```

The call deletes its own record when it ends. On resume, before the log is scanned, the session hands every file in `run/` to `Executor::reap`, which:

- reads and parses the record, and returns `Gone` if the group is no longer there, or is no longer a leader of its own group;
- returns `Unverified` if the group's start time is not within 5s of the record's, and leaves the
  record alone for one day from its recorded start, after which the record is deleted and the
  outcome is `Gone`: the person has been told once, and a record must not warn on every resume
  for the rest of the session's life;
- otherwise `SIGKILL`s the group and returns `Stopped`.

A record written by a different executor id — a resume under another `sandbox.mode` — is deleted unread, and an unparsable record is deleted too: neither can name a group this executor is responsible for. The session turns each outcome into one line on stderr, and the log records it as `command.reaped` ([ADR-0009](0009-record-a-reaped-command-in-the-log.md), which supersedes the "stderr, not an event" reading of this decision).

## Alternatives Considered

### Record the pid in `tool.started`
- **Pros**: no side files; the log becomes the record.
- **Cons**: the event schema gains a pid, a field that is not stable across a resume or a machine, for a fact the model never sees. Every provider encoder and every fold has to carry it, and a sandbox that spawns through a container does not have a host pid to put there.
- **Why rejected**: the event log is the conversation, not the process table.

### Wait for the orphan instead of killing it
- **Pros**: no command loses work.
- **Cons**: an unbounded wait in front of a resume, on a command whose output nobody is reading and whose turn is already over. `sleep 30` is easy; a `docker build` is not.
- **Why rejected**: the resume is the owner saying the previous run is finished. A wait turns a decision into a hang.

### Refuse to resume while a record exists
- **Pros**: the owner decides.
- **Cons**: the record outlives the process by design, so this makes `kill -9` a session-ender that needs manual cleanup. A stale record from a command that exited between the crash and the resume would block a resume for no reason.
- **Why rejected**: too much ceremony for the case that produces the record.

### Trust the pid alone
- **Pros**: the simplest possible reap.
- **Cons**: pids are reused. Between the crash and the next resume the number can belong to anything, and `killpg` on an innocent group is worse than leaving a stray command. The leadership check and the start-time check are what make the number mean something.
- **Why rejected**: killing the wrong process is the one outcome this design must not have.

### Compare the leader's program name too
- **Pros**: a third check on a reused pid.
- **Cons**: it does not work. `bash -c 'sleep 30'` replaces itself with `sleep`, so the leader of nearly every command worth stopping is not `bash`, and a name check refuses to stop exactly the commands that need stopping. It was written, it was tested, and it was wrong.
- **Why rejected**: the start-time check already covers what the name was for, without a false negative on every ordinary call.

## Consequences

- **Easier**: `kill -9` becomes survivable. A resumed session can assume it is the only thing running commands in its workspace.
- **Harder**: a record is a file with a lifetime that spans two processes, so the layout has a `run/` directory that must be created with the session and must stay out of listings. Executors that reach another machine or a container have to find a pid there or accept the `Gone` default, which means their orphans are not reconciled.
- **The window is a day**, measured from the record's own `started_ms` rather than from the resume, so it does not move when a session is opened. It is long enough that a kill and a resume on the next working day still gets the warning, and short enough that an unverifiable record becomes a one-off rather than a permanent cost.
- **Follow-ups**: background jobs (F2) will want the same treatment, and should reuse `guard`/`reap` rather than inventing a second record format.

## Revisit When

- A sandbox executor cannot produce a host pid for its children.
- A command that legitimately outlives the day-long window is observed, or a wrong-process
  kill is ever reported.
- Persistent shells and jobs need a record with more than one process group in it.

## Related

[Tech spec: Executors and sandboxing](../tech-spec.md#executors-and-sandboxing) · [Tech spec: Resume and recovery](../tech-spec.md#resume-and-recovery) · [ADR-0009](0009-record-a-reaped-command-in-the-log.md) · [ADR-0007](0007-sandbox-as-pluggable-executor.md) · [ADR-0003](0003-fixed-loop-drivable-sessions.md)
