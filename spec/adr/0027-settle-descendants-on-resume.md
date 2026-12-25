---
type: Architecture Decision Record
title: "ADR-0027: Resuming a session settles the work its descendants left running"
description: The session that is resumed stops, records, and closes the orphaned work of every session below it, and "latest" never picks a child.
tags: [spec, adr, sessions, recovery]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-18T00:00:00Z" }
---

# ADR-0027: Resuming a session settles the work its descendants left running

**Status**: Accepted, amended by [ADR-0036](0036-session-owned-background-jobs.md) and [ADR-0092](0092-a-session-is-found-from-its-checkout.md)
**Date**: 2026-12-18
**Deciders**: @brandonburrus
**Amends**: [ADR-0008](0008-reconcile-an-orphaned-command.md) · [ADR-0009](0009-record-a-reaped-command-in-the-log.md)

## Context

[ADR-0008](0008-reconcile-an-orphaned-command.md) and
[ADR-0009](0009-record-a-reaped-command-in-the-log.md) settle what a killed Servo
left running in *its own* `run/`. A hosted command can start a child session, and a
child is a directory of its own: its own `run/`, its own `reaped` file, its own
lock, and its own log. Kill Servo while a `bash` call is waiting on a child (the
crash scenarios use the fixture plugin's `delegate`) and three things are left that
the resumed parent knows nothing about:

1. **The child's command keeps running.** It is a process group recorded in the
   child's `run/`, and nothing looks there until someone resumes the child. The
   resumed parent is about to run commands in the same workspace, which is exactly
   why ADR-0008 stops a session's own group first.
2. **The parent's model is told the wrong thing.** The call that was waiting is
   closed from the state of its own group, which has usually ended by the resume, so
   the result says it "may have finished". The work it delegated may be running, and
   the model has every reason to delegate it again.
3. **The child is `active` forever, and `-r` picked it.** Its turn never finished,
   so it lists as active. It also holds the newest log in the directory, so
   `servo run -r` chose the child and never settled the parent.

The open question (`S17`) is which session reconciles descendants' orphaned work,
and what the log and the model say about it.

## Decision

The owner decided three things.

1. **Resuming any session settles its whole descendant tree.** The resuming
   ancestor, not the child, reconciles descendants. It stops orphaned process groups
   in every descendant's own `run/` before anything that can fail, repairs each
   descendant's open turn, and tells the model the truth about the delegated call.
   Resuming a child by id settles that child's descendants the same way and never
   its ancestors. *Why:* the resumed parent is about to run commands in the same
   workspace (ADR-0008's reason), and a child nobody resumes stays `active` for
   good.
2. **"Latest" skips every session that has a parent.** `servo run -r`,
   `servo session resume`, and the terminal surface's resume of the latest take the
   newest session *a person started* in the directory: any session whose index names
   a `parent_id`, at any depth, is never chosen. Children stay in `servo session ls`
   and the picker and resume by id, while the session that started them is still
   stored (a resume reads a child's spawn spec back from its ancestors' logs and
   refuses when they are gone). A directory holding only children answers
   `NothingToResume{only_children}` and says so; a directory whose log cannot be read
   has no parentage to read and stays a candidate. *Why:* after the crash the orphaned
   child has the newest log, so "latest" chose it and never settled the parent.
3. **The resumed session's log records a descendant's group, at any depth.**
   `command.reaped{pid, outcome, reason?, session_id}` names the descendant the group
   belonged to. Each descendant's own log records its own groups with no
   `session_id`, which still means "this session's own command", so a log written
   before the field reads the same.

### Finding the descendants

`SessionStore::children_of(id)` reads a session's `events.jsonl` without its lock and
repairs nothing, line by line, and keeps every `child.spawned` with `kind: child` in
log order, once each. A fork is an independent session, not work the parent was
waiting on, and is left out. So are the records a user fork copied from its source:
they are history, and the sessions they name are the source's to settle. The fork's
`session.created` tells them apart, because its `forked_from.seq` is the last record
copied and what the fork spawns after that is its own; a log whose first record will
not read cannot say it was a fork, and names every child it can read. A line that does
not parse is skipped rather than failing
the read: a crash ends the log in a torn line, and one corrupt record says nothing
about the children around it, which may be the ones still running. A session with no
log started nothing. The link is the parent's `child.spawned`, committed before the
child's opening turn, not the child's `parent_id` or working directory, so a child
created in another directory is still found.

### Phase 1: stop what they left (`assemble::opening`)

It runs on the blocking pool, right after the session's own `run::reconcile` and before
the config, the task, the prompt, or the credentials, for the reason ADR-0008 gives:
every later step can fail, and a failure must not leave a group running. The walk is
depth first with a visited set and a bound of 255 levels below the resumed session. A
session at depth 255 starts no child, so a log that names one below it was edited, and
a tree deeper than the stack is the one case a recursion has to refuse. For each id:

| What it finds | What it does | Counted as |
|---|---|---|
| The session is locked by another process | One line (held open, with the pid); not touched, not descended into | Unsettled: its work may still be running |
| No directory | Skipped | Nothing |
| Any other failure to lock it | One line (could not be opened); not descended into | Unsettled |
| Its `run/` and `reaped` file | The same `run::reconcile` the session uses; each verdict is stored in that session's own `reaped` file as it is reached; its lines are prefixed with the session id | Unsettled if a record could not be settled or the file could not be read or stored |
| A log with no `session.created` | Skipped, directory kept, nothing below it looked at. Its `run/` was already settled by the row above, so a group there is stopped but never recorded in the resumed session's log: its verdicts stay in its own `reaped` file. None is expected, since nothing ran in it | Nothing |
| A log that will not read or scan | One line (could not be read); the groups it left are still stopped and reported to the parent, its `reaped` file is kept, its log is untouched, and its children are still looked for | Unsettled |
| A log that cannot name its children (an I/O failure) | One line (could not be listed) | The session whose log it was: unsettled |
| A log that names a session more than 255 levels down | One line; not followed. The session at level 255 is walked like any other, and only a name below it is refused | Unsettled |

Each session whose log was read stays locked, so no other process can open it between
the stop and the repair, until phase 2 has closed it. A session whose log would not read
is let go at once, since there is nothing to repair. A resume that fails after this
phase and before the session is built (a config that will not load, an empty task)
drops the nodes: every orphan is already stopped, and the verdicts wait in each
descendant's own `reaped` file for the next resume. The terminal surface runs the same
pass once to find the stored workspace (`settle_leftovers`) and again in the resume.

### Phase 2: say what was found (`assemble::build`, `Session::resume`)

The order is the decision. A kill anywhere repeats a step instead of losing a fact.

1. **The resumed session first**, in the order it always had: the repair of its open
   turn, `session.resumed`, a `reasoning.changed` when the effort moved, its own
   `command.reaped` records. Then one `command.reaped{session_id}` for every
   `Stopped` or `Unverified` group of every descendant, depth first, a descendant's own
   before its children's. A `Gone` group commits nothing, as in ADR-0009. A middle level
   does not repeat what a grandchild left: the resumed session's log is the one the
   person and the model read, and it says it once.
2. **Then each descendant, ancestor first**, and only if the resumed session's own log
   took step 1. Its open turn is repaired by the same `recovery_with`, its own groups
   are recorded with no `session_id`, and it gets **no `session.resumed`**: it is
   repaired, not resumed. Its `reaped` file is forgotten only when this run could read
   that file and the commit was clean, and then its lock is released. A level whose
   commit failed keeps its turn open and its file, and nothing below it is touched,
   because what its note says depends on what is still there to read.

The crash-window argument. The `reaped` file is the only account of a group the
executor already deleted, so it is forgotten last. A kill after phase 1 and before step
1 loses nothing: the next resume finds the verdicts in the files and reports them. A
kill between step 1 and step 2 leaves the descendant's turn open and its file
in place, so the next resume repairs it and the resumed session's log gets the same
`command.reaped{session_id}` a second time, a repeated line and never a lost one. Closing
descendants first would invert that: a kill before the resumed session committed would
have forgotten the only record its log was ever going to get.

### What the model is told

`recovery_with(events, leftover, &[Descendant])` takes what the resume found below.
`Descendant` carries, for each session, `id`, its own `interrupted` and `unsettled` flags
and its own `reaped` groups, and the sessions it started in `children`: nothing is
rolled up, and the subtree is read through `children`.

A call is blamed on descendants **only when it was hosting a command**: the call that
was running (ADR-0009's "last `tool.started` with no `tool.finished` after it") has a
`command.invoked` with its call id that never finished. Nothing else can be waiting on a
child. A pending approval keeps its own note. When the call is blamed, the note names
the *direct* children that left anything and reads as the weakest of three outcomes,
from weakest: **unknown** (a group could not be confirmed stopped, or the session could
not be reached, read, or listed), **stopped** (a group was found and stopped), **closed**
(nothing was running and only the turn was open). A session's outcome is the weakest of
its own and everything below it. The call's own verdict joins that ranking only when it
is a `Stopped` or `LeftAlone` group; its `Ended` verdict and the absence of a verdict
say nothing about the work below the shim and are set aside once a descendant has
something to report. When nothing is blamed, the bytes are ADR-0009's, unchanged. The
texts, with `X` the session id and "sessions X, Y ... Their ... they" for several:

- closed: "servo was killed while this command ran, which was waiting on session X to
  answer. Its turn was closed at the resume, so whatever it did up to that point
  happened."
- stopped: "servo was killed while this command ran, which was waiting on session X.
  Its work was still running at the resume and was stopped, so whatever it did up to
  that point happened."
- unknown: "servo was killed while this command ran, which was waiting on session X.
  Its work could not be confirmed stopped at the resume and may still be running, so
  what it did is unknown."

### What the person sees

`servo run` prints `warning: a command left by session <id> was still running (pid
<pid>) and was stopped`, or `warning: a command left by session <id> (pid <pid>) could
not be confirmed stopped and may still be running: <reason>`. The terminal surface says
`stopped the command session <id> left running (process group <pid>)` or, for a group it
could not confirm, warns that process group `<pid>` may still be running. Both are
rendered from the log's events, as in ADR-0009, and strip terminal escapes from the id
because it comes out of a file. The
refusals in phase 1 print as `warning:` lines. A repaired child lists as `interrupted`
in `servo session ls` and `--json`. The local diagnostic log names the descendant
`descendant_id`, since `session_id` on a line is the session that wrote it.

### Idempotence

A second resume of the same tree reports nothing new. Each `reaped` file is forgotten only
after its commit, and a repaired descendant's log ends in `turn.finished`, so the walk finds
no open turn and no verdict. The exception is a guard ADR-0008 keeps on purpose: an
`Unverified` record inside its day is reached again, and reported again, on each resume of
the ancestor until it expires.

## Alternatives Considered

### Each child reconciles itself only (today)
- **Pros**: no walk, no locks across sessions, ADR-0008 unchanged.
- **Cons**: nothing resumes a child. "Latest" never chooses one, so its command keeps
  writing to the workspace the resumed parent is running in, its turn stays open, and
  the parent's model is told the call "may have finished".
- **Why rejected**: it is the failure being fixed.

### The resuming ancestor stops the processes but leaves each child's log to its own resume
- **Pros**: smaller; no locks held across the two phases, no repair of another session's
  log, no ordering argument.
- **Cons**: an un-resumed child stays `active` forever, and since "latest" skips children
  the common case is a child nobody resumes.
- **Why rejected**: the owner wants the tree settled by the session being resumed, and a
  child left `active` is a false statement about the workspace.

### Record every descendant's groups only in the descendant's log
- **Pros**: each log is the truth about its own session; no new event field.
- **Cons**: the parent's model and the person reading the parent's log, `--json`, or
  `session inspect` never learn that the work a call was waiting on was running and was
  stopped. The line on stderr is rendered from the resumed session's events, so it would
  not appear either.
- **Why rejected**: the reader who has to act on the fact is the resumed parent, which is
  ADR-0009's argument unchanged. Each descendant also keeps its own groups in its own log;
  this decision is to do both.

### A marker file under `run/` instead of reading descendant logs
- **Pros**: finding the children is a directory read, so the cost no longer grows with the
  size of every descendant's log.
- **Cons**: a second parent-to-child link to keep in step with `child.spawned`, wrong
  whenever a crash lands between the two writes, plus a format and a migration for the
  logs that predate it.
- **Why rejected for now**: the measured cost (Consequences) is not a problem yet, and
  `child.spawned` is already the link, committed before the child's opening turn. This is
  the upgrade path.

### Blame every unfinished call for descendants
- **Pros**: simplest; no dependency on `command.invoked`.
- **Cons**: it tells the model that a call which never hosted a command was "waiting on
  session X".
- **Why rejected**: ADR-0009's rule is that a note belongs only to a call that could have
  had the fact. An unfinished `command.invoked` with the call's id is the log's own record
  that the call was hosting a command.

## Consequences

- **Easier**: `kill -9` inside a delegated call is survivable at every depth. A resumed
  session can assume it is the only thing running commands in its workspace, and the
  model is told what became of the work it was waiting on. A child nobody resumes no
  longer lists as `active`.
- **Harder**: a resume now opens and locks sessions that are not its own, and writes to
  their logs. It is ordered so a failure repeats a line instead of losing one, but the
  order is load-bearing and `settle_descendants` must stay ancestor first.
- **The cost**: a resume reads every descendant's whole `events.jsonl` twice, once to
  list the sessions it started and once to parse it, and holds each parsed log in memory
  until phase 2 has closed it. The terminal surface runs the walk twice, once to find the
  stored workspace (`settle_leftovers`) and once in the resume. Measured on a 52MB child
  log: `children_of` takes 52ms in a release build and 809ms in a dev build, and
  `settle_below` for that one child 116ms and 1.3s. The upgrade path is a marker under
  `run/`.
- **A deliberate approximation in who is blamed.** The note blames descendants on a call
  by an open hosted `command.invoked` with the call's id, not by which command it is. A
  hosted command that did not delegate (`hello`, say) is therefore blamed on any older
  descendant that was interrupted, stopped or unsettled, and the call's own "may have
  finished" is dropped. Accepted because the log links no call to the child it used:
  blaming only the children spawned inside the call would under-blame an `ask` on an
  older child, and report "may have finished" for work that is still running, which is the
  failure this ADR closes. It follows ADR-0009's rule that uncertainty outranks absence.
  The refinement is to record the call id on `child.spawned` and on an ask, a protocol
  change. `a_hosted_command_that_did_not_delegate_is_still_blamed_on_older_sessions_below_it`
  pins today's behavior, so changing it is a conscious act.
- **Contract changes**, all in the same breaking change set:
  - `Session::resume` takes a `ResumeFindings { left_behind, unsettled, descendants }`
    in place of `left_behind` and `unsettled`.
  - `recovery_with(events, leftover, &[Descendant])` takes the descendants.
  - `Descendant { id, interrupted, reaped, unsettled, children }` is new and public;
    `interrupted` and `unsettled` are each session's own flags.
  - `SessionStore::children_of` is new and public.
  - `command.reaped` and `ReapedRecord` gain `session_id`. It is compatible on the wire:
    an older log reads, `null` reads as absent, and a record without it serializes as it
    did.
  - To confirm (not yet reviewed by the owner): `Descendant::settle`, the one place a
    descendant's log is closed, is public because the CLI crate calls it; `turn_left_open`
    is a new public function in `servo_agent_core`; `LockedDir::id` is a new public
    accessor; `StoreError::NothingToResume` is a struct variant, `{ cwd, only_children }`,
    in place of the tuple variant.
- **Known residuals**: a child whose log has no `session.created` is skipped after its
  `run/` was settled, so a group there would be stopped but never recorded in the resumed
  session's log, its verdicts sitting in its own `reaped` file for every later resume to
  skip again. That cannot happen, because `session.created` is committed before any command
  can run, so such a `run/` is empty. A descendant's torn tail is truncated and counted
  when its log is scanned, but the `session.resumed` that records the count waits for a
  real resume of that session.

## Revisit When

- The cost of reading descendants' logs becomes visible in a resume, which `S178` measures.
  The answer is the marker under `run/`.
- `servo session fork` (`S365`) records a `parent_id` on a fork. "Latest" would then skip it,
  and whether a fork counts as a session a person started needs deciding then.
- A process record carries a call or turn id. ADR-0009's limitation that a record names no
  call still holds for a session's own groups; descendants are attributed by the call id on
  `command.invoked`, which is the one place the log has it.
- An executor cannot report a host pid. Its groups read as `Gone`, so a descendant on it is
  not settled, the same trigger as ADR-0008.

## Related

[Tech spec: Resume and recovery](../tech/sessions.md#resume-and-recovery) · [Tech spec: Plugin system, child sessions](../tech/plugin-system.md) · [Event schema](../tech/protocols.md#event-schema) · [ADR-0008](0008-reconcile-an-orphaned-command.md) · [ADR-0009](0009-record-a-reaped-command-in-the-log.md) · [ADR-0036](0036-session-owned-background-jobs.md) · [ADR-0005](0005-process-per-session.md) · [ADR-0003](0003-fixed-loop-drivable-sessions.md)
