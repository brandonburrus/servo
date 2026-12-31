---
type: Technical Spec
title: Storage and memory limits
description: "The limits on what Servo keeps on disk and in memory: the session storage limit, what is trimmed and when, the owner's control over it, and the bounds on a running process."
tags: [spec, tech, sessions, config, performance]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Storage and memory limits

**Status**: Approved by the owner on 2026-12-22, partly built ([what is](#order-of-work)) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F135`) · **Decisions**: [ADR-0061](../adr/0061-storage-is-trimmed-before-sessions.md), [ADR-0034](../adr/0034-checkpoints-plugin.md)

Servo should never fill a disk or slow a machine down. A session is a small conversation log with
bulky extras beside it, so Servo removes old extras by itself and leaves conversations alone unless
the owner says otherwise.

The owner approved the config keys and commands below.

**Core does it**, in `servo_agent_core::storage`, and no setting turns the code off. It knows only the
files it writes itself. A plugin [lists its own in its manifest](#what-a-plugin-lists).

## Configuration

The defaults, all optional:

```jsonc
"session": {
  "storage": {
    "limit": "16GiB",            // all stored sessions, or "none"
    "session_limit": "1GiB",     // the extras of one session, or "none"
    "over_limit": "trim",        // "trim", "delete", or "warn"
    "trim": ["checkpoints", "snapshots", "outputs", "jobs", "plan", "scratch"],  // PLANNED: "runs" last
    "trim_after_days": 30        // 0 turns this off
  }
},
"worktree": { "snapshots": 100 },   // 0 turns them off
"checkpoints": {
  "max_history": 50,
  "max_file_size": "50MiB"
}
```

A planned key or value is refused as an unknown one until the code that reads it ships.

| Key | Meaning |
|---|---|
| `limit` | The most that stored sessions may take together |
| `session_limit` | The most that one session may take, also while it is open: its checkpoints and snapshots, and the saved output and job logs of the session and its agents. A [workflow](workflows.md) can start 1,000 agents, whose output would otherwise have no bound together |
| `over_limit` | What happens over `limit`. `trim` removes extras. `delete` also removes whole sessions when that is not enough. `warn` removes no extras by itself, whatever their age, and says when the total is over |
| `trim` | Which extras may be removed, in this order. One that is not listed is never removed by itself, except past the counts set by `worktree.snapshots` and `checkpoints.max_history` |
| `trim_after_days` | Extras of a session unused for this long are removed even under the limit |
| `worktree.snapshots` | How many [turn snapshots](fork-worktrees.md#turn-snapshots) a session keeps |
| `checkpoints.max_file_size` | A larger file is left out of checkpoints, so `/undo` does not cover it |

A size is a number with `KB`, `MB`, `GB`, or `TB` (powers of 1000) or `KiB`, `MiB`, `GiB`, or `TiB`
(powers of 1024), in any case. It is measured as the space taken on disk.

All of these
keys are user-only: a repository must not decide what is deleted from the owner's disk or how far
back `/undo` reaches.

## What can be trimmed

| Name | What is removed | What is lost |
|---|---|---|
| `checkpoints` | The `checkpoints` plugin's repository | `/undo`, and the turn and session views of `/diff`, for that session's past |
| `snapshots` | The `worktree` plugin's snapshot store, and nothing else it keeps | Forking an old turn with its files |
| `outputs` | `outputs/bash-<n>.txt`: full command output that was too long to show the model | The part that was cut. The head and tail stay in the conversation |
| `jobs` | `jobs/<id>.log` | The log. The result stays |
| `plan`, `scratch` | What the model wrote in the [folders it keeps](plans.md#the-scratch-folder). Only from closed sessions, and last | Those files. The plan that the owner approved stays |
| `runs` (planned) | The files that finished [workflow](workflows.md) runs handed from step to step | Those files. The steps and results stay. Files of a run that has not finished are never removed |
| `attachments` (planned) | Blobs that only a message's attachment cites | The model is sent a note in their place |

`attachments` is not trimmed by default, because the owner gave them and a resumed session sends
them again.

**Never trimmed by itself**: the conversation log, system prompts, records of running processes, and
anything else a resume needs.

**A trimmed session still works.** It resumes, and it can be forked: a fork accepts that an output its
log cites was trimmed, and carries that fact with it. `/undo` says why older points are gone, and
`/fork` says it for snapshots. Planned: a resumed session's model is told that saved outputs were removed.

**The last file stays as a note.** Outputs and jobs are numbered after the highest file there is, and
the conversation names the numbers it used. So the file with the highest number is replaced by the line
`Servo removed this to free disk space.` and the rest go.

### What a plugin lists

```rust
Manifest::new(ID, VERSION, SUMMARY)
    .with_extras(&[Extra::new("checkpoints", &["repo", "index"])])
```

An `Extra` is a name for the `trim` setting and paths relative to the plugin's own folder of a session.
Core removes those files from closed sessions without asking the plugin, so what a plugin that is turned
off left behind goes too. A path that leaves the folder, or a name that is taken, is an error. The
plugin has to work when they are gone, and say so where the owner looks for them.

## When it happens

### While a session is open

When it passes `session_limit`, the session drops its own oldest snapshots,
then its oldest checkpoints, then saved output and job logs of its agents that have ended, and frees their space at once. It drops only the kinds that `trim`
lists. It never drops the restore point from the owner's latest message, which
[auto permissions](auto-permissions.md#plain-project-edits) rely on, or the snapshots that `/diff`
compares with: the session's start, and the start and end of the latest turn
([visibility](visibility.md)). Points are dropped from the oldest on, so those made since that message
stay too. After the session closes they go with its checkpoints.

If what has to stay is too large by itself, new checkpoints and snapshots stop, and the session says
so once, with the reason. `/undo` does not cover changes made then, so in `auto`, project edits are
reviewed.

A kept session drops nothing, so its checkpoints stop at the limit. The changes made meanwhile become
one restore point when there is room again.

This runs whatever `over_limit` says, because an open session is what grows fastest.

**The plugin drops its own files**, since only it knows which are the oldest and which one it is
writing. Before each snapshot it asks core through [`SessionCtx::storage()`](plugin-system.md), which
answers `Free`, `Trim(bytes)`, or `Stop(reason)`. After `Trim` it drops what it can and asks again.
The `worktree` plugin also asks right before the `checkpoints` plugin does, whenever it has something to
drop. So snapshots go first, and they never take the room that `/undo` needs.
When that no longer helps, core trims the agents that have ended, and answers `Stop` if the session is
still over. Trimming aims at 90% of the limit. The size is measured on disk, at most about 5% of the
time. Core also looks after each command, so that agents' output is limited when no plugin asks. The
last snapshot before a check can pass the limit.

### Everything else

One pass runs in the background after a start, at most once a day, `servo run` included. It works for
at most 10 seconds and continues at the next start. The pass never runs when a session closes, since the
process is usually about to exit. No command waits for the pass: one that ends first leaves the rest to
the next start. A run that a session's own command starts has none.

Before anything else it empties the [temporary folders](#writing-less) of closed sessions. Then:

1. **By age.** Extras in `trim` go from every session unused for `trim_after_days`.
2. **By size.** While the total is over `limit`, they go from the least recently used session first.
   For each session, the first kind in `trim` goes, then the next.
3. **Only with `delete`**, and only if that was not enough, whole sessions go, least recently used
   first.

It stops at 90% of the limit, so it does not run again for the next few kilobytes.

- **Last used** is the time of the last activity in the log, as in the session list. Trimming does
  not change it.
- **An open session is not touched**, and neither is one that crashed and may have left processes
  running. Its next resume settles those first.
- **A session and its agents are one unit**, used, kept, and trimmed together. The lock of the session
  is held throughout. Each agent's is taken to see that nobody has it, and again while something is
  removed from it: a session can have 1,000 agents, and a process cannot hold that many files open.
- **A session can be kept**, with `servo session keep <id>`. `/sessions keep` protects the current
  one until `/sessions keep off`. The words that act on a session come before `/sessions <id>`, which opens
  one, and no ID reads like one of them.
- **`delete` skips a session that holds work**, and names it: a worktree with unmerged or uncommitted
  changes, its own or an agent's, or the starting point of a fork or an agent that is the only copy of
  uncommitted changes. An agent's branch that is not merged counts too, and so does anything Git cannot
  answer. A worktree that Servo did not make, or that another session also works in, does not. A pass that runs out
  of time goes on after the sessions it has passed over.
- **`delete` spares the session that is being resumed**, since the pass runs beside the start that opens it.
- **A session is deleted as [`servo session rm`](session-library.md#deleting) does it**, with its refs, its prompts in
  the history, and an empty worktree that Servo made. [What it used is kept](usage-records.md#usage-that-outlives-its-session).
- **The owner is told** how much was freed, and from how many sessions, once the terminal is theirs again.

**When the total stays over the limit**, because the rest is open, kept, or not allowed to go, Servo
says so once a day, naming the largest sessions, and goes on working.

### How it stays safe

- **One lock for the whole store** covers the pass. A resume that meets it waits for the session being
  trimmed, for a moment, instead of failing.
- **A deleted session is moved first**, to `deleted/` beside `sessions/`, where nothing lists it, as
  [`--no-session`](visibility.md#runs-that-are-not-saved) does already, and then
  removed. A session with agents is several folders, so all that will go is
  [written down first](session-library.md#deleting). After taking a lock, a process checks that the
  session is still where it was. Once it is written down, the pass looks at each agent a last time,
  and lets the session be if one is in use.
- **Every session that a pass deletes is told**, also when the process ends first: its name waits in
  `cache/storage.json` for the next pass.
- **What was trimmed is kept beside the log**, in the session's `storage.json`, with
  whether it is kept. Sizes are only a cache, in `cache/storage.json` of Servo's home, and a session is
  measured again when its log has changed. Writing it to the log would make the session look used, and the `meta.json`
  is rebuilt from the log. Commands cannot write it.
- A crash leaves either the files or a note that they are gone, and the next pass finishes.

### When the disk is nearly full

Whatever the limit, Servo stops writing checkpoints and full outputs while the disk has less than 1 GiB
free. The session warns once. The conversation is still recorded, and so are job logs, which are the only
record of what a job said. A command's result says that its full output was not saved. `/undo` does not cover changes made then, so in `auto`, project edits are reviewed.

## Seeing and controlling it

```
servo storage [--json]
servo storage trim [--dry-run] [--yes] [--older-than DAYS] [--session ID] [KIND...]
servo session keep <id> [--off]
```

```
Storage                                     1.8 GiB of 16 GiB

  checkpoints    1.1 GiB     61%    312 sessions
  outputs        402 MiB     22%
  jobs           190 MiB     10%     57 sessions
  conversations   96 MiB      5%    847 sessions, 3 kept
  temporary          0 B      0%
  other           40 MiB      2%

Outside the limit
  worktrees      6.2 GiB            4 checkouts
  voice model    640 MiB
  logs            12 MiB

Next trim: 41 sessions unused for 30 days, about 380 MiB
```

- `--json` writes one object with `schema_version` 1, sizes in bytes, and the ten largest sessions.
- Planned: folders that a [workflow](workflows.md) prepared are listed outside the limit. They are in
  `cache/workflows/`, and go after 30 unused days.
- `/storage` prints the same in the terminal and opens nothing. `/storage sessions` offers the ten largest
  sessions in a pick, where one can be trimmed or kept. `/storage trim [--older-than <days>] [<kind>...]` always shows what goes and asks.
  Both reach core through [`StorageAdmin`](plugin-system.md#session-api).
- `trim` with no arguments does what the daily pass would, temporary folders included, without its time
  limit. With a `KIND` it leaves those folders alone. A `KIND` that is
  not in the `trim` setting is allowed here, since the owner named it, and the age and size rules still
  choose the sessions. `--older-than` chooses them by age alone. Under `delete`, only a trim without `KIND`, `--older-than`, or `--session` deletes whole
  sessions, and only those it listed. It lists what goes and asks first,
  unless given `--yes`, and is refused when nobody is there to ask.
- From a `bash` call only `servo storage` runs.
- `servo doctor` reports the total, the free space, and a limit that cannot be met.

**Worktrees do not count toward the limit** and are never removed for space, because they hold the
owner's work. They are often the largest thing, so they are always shown. An empty one goes only with its session.

## Writing less

Limits matter less when less is written. The limit of a snapshot and the rebuilt review are planned, and the
rest is built. All of it holds whatever the settings:

- **Checkpoints and snapshots borrow from the repository**, in its own hash format.
  Checkpoints do since [ADR-0058](../adr/0058-shadow-takes-the-checkouts-object-format.md). A store
  made earlier for a repository that uses SHA-256 keeps its full copy, which was 82 of 95 MB on the
  owner's machine.
- **They are packed**, with borrowed objects left out. A session of 200 requests in this repository, 50 of
  which changed a file, holds 0.3 MB of restore points in one pack. Loose, they were 2.9 MB in 369 files.
  It happens [when the session ends](plugin-system.md#checkpoints-plugin), and before a restore point is dropped
  for space, so a session at its limit first loses none.
- **One snapshot adds at most 100 MiB**, counted from the sizes of new and changed files before Git
  writes them. Beyond that it is not taken, and that turn's files are not known.
- **A file over `max_file_size` is left out of checkpoints**, with one notice. When a file grows past
  it, an undo leaves that file alone, names it, and restores the rest. The file stays out until it is
  gone, even when it shrinks: captured anew, it would look like a file that a call made, and undoing
  that call would remove it.
- **A changed request stores only its changes.** When a request differs from the conversation in the
  log, because a secret was learned later or a hook rewrote it, Servo stores the messages that
  differ and their places. A secret in one message is stored once, however many requests follow.
  [A log that holds whole lists](sessions.md#event-log) is still read.
- **A review in [auto](auto-permissions.md#records) is rebuilt from the log.** Only what the log does
  not hold, such as a script's text, is stored.
- **A session's temporary folder is emptied** when the session ends, and by the daily pass after a
  crash. Commands use it as `TMPDIR`. The folders of its agents go with it and not before, since an
  agent that has answered can be sent more work. A kept session loses nothing, and one that may have
  left processes running waits for its resume.
- **Logs have a total size.** The diagnostic log keeps seven days and at most 50 MiB: a file ends at 25
  MiB, and so do all earlier ones together. The sandbox's log of refused connections keeps 10 MiB, in
  two files.
- **Copies of the `servo` program** that [running
  sessions](detached-sessions.md#versions-and-updates) use are kept in `programs/`, one for each version
  and program file, 33 MB each, and removed when nothing uses them. They count under "other". Their
  locks are empty files in `run/programs/`, and go with them.
- Command output and job logs keep the limits they have: 64 MiB and 50 MiB for each.

## Memory

A session can go on for weeks, and many agents can work at once, so only the conversation is
held in full, and the rest of the log is not. These bounds are fixed, with no setting:

- **The conversation is held once** by the process of the session. The history kept for late listeners, the
  session itself, and what commands read of it share each message (`Transcript::share`).
- **History comes from the disk** (`core/src/events/history.rs`). The process holds the events in the last 1 MiB of the
  log, and at least 64. Of an older one it holds where its line ends, the slot it was sent in, and whether a page
  can start there: 24 bytes. It is read back when a listener or the screen asks for it. A log that can no longer be read keeps
  the events that are held, and says that there were others before them.
- **A surface in another process holds the newest 2,048 to 4,096 events**, and asks the session for older ones.
- **The terminal holds what is near the screen**: while it follows the newest row, the rows that are drawn and
  about 2,000 above them. Others are laid out again when somebody scrolls there. The words of what is loaded stay.
- **An agent that has ended is unloaded.** Its page is read from its log.
- **Attachments are read for a turn and dropped after it**, unless there is no store to read them from again.
- **Command output is streamed to disk**, with only the head and tail in memory.
- **[Named shells](named-shells.md#limits)** hold at most 2 MiB together.
- **Listing and searching sessions** never loads a whole log. A log can be of any length, but not one of its lines, which
  is refused over 256 MiB.

Opening a session still reads its whole log once, to find what was left unfinished, and lets go of it. What an allocator
keeps after that is why a resumed session takes more than one that went on to the same length.

`/storage` shows what the terminal and all running sessions use, and `servo doctor` what the sessions use.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Memory, idle | At most 50 MB | `scripts/tui-bench.py` |
| Memory, after resuming a session with a 20 MB log | At most 150 MB | The same, with `--project empty --resume --messages` |
| Memory, eight agents running | At most 250 MB | The same, with `--agents 8` |
| Disk used by a 200-request session in this repository, 50 changing commands | At most 10 MB | By hand: 2.4 MB. An end-to-end test holds 40 requests to 2 MB |
| Working out what to trim among 5,000 sessions | At most 2 s, in the background | In-process test |

Measured on Linux on 2026-12-27, the terminal and the session's process together, in a release build without link-time
optimization: 131 MB after resuming a 20 MB log, 107 MB with eight agents at work, and 39 MB at most for `servo run` with a
command that prints 1 GB. Idle was 76 MB there, but Linux counts the pages of the program once for each of the two
processes, so that number does not compare with the target. On the owner's Mac idle was 51 MB before the terminal stopped
building its syntax set at the start, which saves 6 MB on Linux. **It has not been measured on a Mac since.**

## Failure modes

| Failure | What happens |
|---|---|
| A folder cannot be removed | It is skipped and named in the notice |
| A session's recorded size is missing or wrong | It is measured again |
| Two processes trim at once | The second finds the lock and leaves |
| `limit` is less than what cannot be trimmed | The daily notice, with what would free the most |
| An older Servo opens a trimmed session | It resumes, and a missing output is reported when it is read. It cannot fork the session, or send a trimmed attachment |
| An older Servo opens a session with a changed request stored the new way | It resumes. `inspect request` says that it cannot read that one |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F135`.

| Area | Cases |
|---|---|
| Trimming | By age; by size, in order; stops at 90%; each kind on its own; one left out of `trim`; `warn` and `delete`; `none`; more than one pass needed |
| One session | Over `session_limit` while open; the latest message's restore point stays; too large by itself; `checkpoints`, `snapshots`, and both left out of `trim`, which stops new ones and drops none |
| Protected | Open, kept, and crashed with a process left; running agents; under `delete`, a worktree with work, an agent's, and a fork's only copy |
| After | A resume; a fork from the latest and an old turn after each kind; `/undo`, `/diff`, and `/fork` explain; a missing output; a trimmed attachment is replaced by a note; the session's place in the list is the same |
| Interrupted | A crash at each step; a folder that cannot be removed; two processes; a resume during a trim |
| Disk nearly full | Extras stop; the conversation does not; `auto` reviews edits; writing starts again |
| Commands | Each flag; `--dry-run` changes nothing; refused from a `bash` call; `--json` |
| Config | Each size unit; a bad size; an unknown kind; set in a project |
| Growth | A secret learned late, over many requests; 200 reviews; a SHA-256 repository; a file that grows past the limit; a temporary folder; refused connections |
| Memory | Each target, and a command that prints a lot. 1 GB by hand, less in an end-to-end test |

## Order of work

**Built**: the daily pass by age and size, the `limit`, `over_limit`, `trim`, and `trim_after_days`
settings, `servo storage`, `/storage`, `servo session keep`, `/sessions keep`, the line in `servo
doctor`, the emptying of temporary folders, the size of the logs, `session_limit`, `max_file_size`, the stop
on a nearly full disk, storing only the changes of a request, packing, `delete`, and the bounds on memory.

`runs` can be trimmed once there are [workflows](workflows.md).

## Decisions

| Decision | Why |
|---|---|
| Extras go and conversations stay, by default | A conversation is small and cannot be made again |
| The owner lists what may go | People value `/undo` and saved output differently |
| An open session limits itself | It grows fastest, and nothing else may touch it |
| The daily pass runs after a start | A process that is closing cannot wait for it |
| Worktrees are outside the limit | They hold work, not history |
| Fixed memory bounds | A setting would only be found after the machine is slow |

## Out of scope

- **Compressing conversation logs.** They are a small share, and staying readable is worth more.
- **A limit for each project.**
