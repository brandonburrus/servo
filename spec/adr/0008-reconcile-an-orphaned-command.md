---
type: Architecture Decision Record
title: "ADR-0008: Reconcile a command that outlives a killed Servo"
description: Reconcile a command that outlives a killed Servo.
tags: [spec, adr]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# ADR-0008: Reconcile a command that outlives a killed Servo

**Status**: Accepted, amended by [ADR-0027](0027-settle-descendants-on-resume.md), [ADR-0036](0036-session-owned-background-jobs.md)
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

The call deletes its own record when it ends. The name is reserved by creating the file exclusively (`create_new`, mode `0600`) and skipped for the next ordinal if it is taken, before the executor is handed the path: a killed Servo leaves its records behind and this process can be given the same pid, so an ordinal starting at zero would otherwise land on a path an older group is recorded in, and the write would truncate the only account of it. All command paths in one host, shell and external-command alike, take ordinals from one per-directory sequence and own the child through one supervisor: dropping a live child SIGKILLs its group, waits for it to exit when a runtime is available, and removes its record only after it has exited (without a runtime the record stays for resume reconciliation). A reservation the executor then fails to fill is removed, since an empty file names no group. The record is created owner-only (`0600`), the same promise the session store makes for its own files: it names a process group a later resume will signal, so another user must not be able to write one. On resume, before the log is scanned, the session hands every file in `run/` to `Executor::reap`, which:

- reads and parses the record, then lists the members of the recorded process group with `ps -A -o pid=,pgid=,stat=,etime=`. A group with no live member is `Gone`, and so is a group whose recorded number is only a zombie, because a zombie runs nothing. If `ps` cannot run or its output cannot be parsed, the outcome is `Unverified` and the record is kept: an unreadable process table is not proof that nothing is running;
- returns `Unverified` when the group still has live members but the recorded leader is not among them. Descendants can outlive their leader, and the leader is the only process whose start time the record can be compared against, so the group cannot be identified and nothing is signalled;
- returns `Unverified` when the leader's start time falls outside an asymmetric window: at most 5s before the record's `started_ms` and at most 1s after it. The record is written just after the spawn, so a genuine leader started slightly before it, while a process that reused the number necessarily started after; `ps -o etime` rounds down to whole seconds, which is what the one second of lateness covers. The clock is read *before* `ps` is spawned, so the rest of that latency is subtracted from the wide side rather than the narrow one. Start time is the only identity a portable `ps` can establish, because macOS has no `/proc`, so the decision is not to signal whenever identity is not established;
- keeps an `Unverified` record for one day from its recorded start, after which the record is deleted and reported `Unverified` with a reason saying it was discarded unverified: the person has been told once, and a record must not warn on every resume for the rest of the session's life. The verdict stays `Unverified` rather than `Gone` because an expired record is not evidence that its group ended;
- otherwise `SIGKILL`s the group, polls membership for about two seconds, and returns `Stopped` only once no live member remains. A group with a member still alive after the signal — one blocked in kernel I/O, for example — is `Unverified` with a reason saying it did not exit, and its record is kept. `ESRCH` from the signal means the group exited between the check and the signal, which is `Gone`.
- writes the record as the first thing after `spawn` returns, before any output is read or stdin written. In reach: that ordering, and making a failed write fatal by signalling and waiting on the child and reporting that the command was launched, was stopped, and may already have had effects, because an unrecorded command is exactly what the record exists to prevent and a model told it never started would re-run it. Out of reach: the instant between the spawn and the write, which cannot be closed without a supervisor process and is accepted as a known gap kept to one write;
- reports a record it cannot read or act on as one `warning: <record>: <error>` line and continues the resume. A reconciliation failure is a verdict about the *record* — it could not be settled, and the command it names may still be running — which is distinct from `Unverified`, a verdict about a live group whose record is kept. A record that cannot be read is kept for the same reason: a permission failure or an I/O fault says nothing about whether the group it names is still running, so only a missing file (`NotFound`) counts as nothing to own. A record that does not parse is dropped and reported as one warning line, not silently deleted as `Gone`: nothing in it names a group, so it can be neither signalled nor shown to be gone, and a malformed record never becomes readable on a later resume;

A record written by a different executor id — a resume under another `sandbox.mode` — is still reaped: the record has the same format and names the same process group, so the executor id is diagnostic rather than a reason to drop it while its command may still be running. A record that does not parse is deleted as well, but it is reported first, because dropping a record nobody can interpret is a fact the person resuming should see. The session turns each outcome into one line on stderr, and the log records it as `command.reaped` ([ADR-0009](0009-record-a-reaped-command-in-the-log.md), which supersedes the "stderr, not an event" reading of this decision).

An outcome outlives the process that reached it. The verdicts go into a `reaped` file in the session directory, rewritten in one step and `0600`, and are removed only once the log has recorded them: the executor deletes the record it settled, so a run that dies between reconciling and committing would otherwise lose the fact for good. The file is rewritten as each verdict is reached, before the next record is touched, so a crash during the pass keeps everything already settled rather than losing a whole pass. One window remains and only storage inside the executor could close it: a crash between the executor's own deletion of a record and the write of its verdict loses that one verdict. A file that exists but cannot be read is a warning, not an empty list, and it is left where it is rather than overwritten — it may hold the only account of a group that is still running. A verdict that is both pending and reached again is one record even when the verdicts differ, because a kept `Unverified` record can be settled as `Stopped` on a later resume: the fresh verdict replaces the pending one, matched on the number both name.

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
- **Cons**: pids are reused. Between the crash and the next resume the number can belong to anything, and `killpg` on an innocent group is worse than leaving a stray command. The membership check and the start-time check are what make the number mean something.
- **Why rejected**: killing the wrong process is the one outcome this design must not have.

### Compare the leader's program name too
- **Pros**: a third check on a reused pid.
- **Cons**: it does not work. `bash -c 'sleep 30'` replaces itself with `sleep`, so the leader of nearly every command worth stopping is not `bash`, and a name check refuses to stop exactly the commands that need stopping. It was written, it was tested, and it was wrong.
- **Why rejected**: the start-time check already covers what the name was for, without a false negative on every ordinary call.

## Consequences

- **Easier**: `kill -9` becomes survivable. A resumed session can assume it is the only thing running commands in its workspace, and since [ADR-0027](0027-settle-descendants-on-resume.md) that holds for the whole tree of sessions below it, not only for its own `run/`: a child's group is recorded in the child's `run/`, which this decision alone never looked at.
- **Harder**: a record is a file with a lifetime that spans two processes, so the layout has a `run/` directory that must be created with the session and must stay out of listings. Executors that reach another machine or a container have to find a pid there or accept the `Gone` default, which means their orphans are not reconciled.
- **The window is a day**, measured from the record's own `started_ms` rather than from the resume, so it does not move when a session is opened. It is long enough that a kill and a resume on the next working day still gets the warning, and short enough that an unverifiable record becomes a one-off rather than a permanent cost.
- **Follow-ups**: background jobs shipped in `F33` ([ADR-0036](0036-session-owned-background-jobs.md)) and reuse `guard`/`reap` in `<session>/jobs/run/` rather than a second record format.

## Revisit When

- A sandbox executor cannot produce a host pid for its children.
- A command that legitimately outlives the day-long window is observed, or a wrong-process
  kill is ever reported.
- Persistent shells and jobs need a record with more than one process group in it.

## Related

[Tech spec: Executors and sandboxing](../tech/executors.md#executors-and-sandboxing) · [Tech spec: Resume and recovery](../tech/sessions.md#resume-and-recovery) · [ADR-0009](0009-record-a-reaped-command-in-the-log.md) · [ADR-0027](0027-settle-descendants-on-resume.md) · [ADR-0036](0036-session-owned-background-jobs.md) · [ADR-0007](0007-sandbox-as-pluggable-executor.md) · [ADR-0003](0003-fixed-loop-drivable-sessions.md)
