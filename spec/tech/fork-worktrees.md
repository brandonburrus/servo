---
type: Technical Spec
title: Fork worktrees
description: "The isolation of session forks: each fork's own git worktree, which version of the files it starts with, bringing its work back, and cleanup."
tags: [spec, tech, sessions, git]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Fork worktrees

**Status**: Approved by the owner on 2026-12-22. Built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F8`) · **Decisions**: [ADR-0059](../adr/0059-forks-get-a-worktree.md), [ADR-0028](../adr/0028-worktree-plugin.md)

`/fork` copies a conversation, and a copy that edited the same files would get in the way of its
source. So each fork has files of its own, so two attempts at a problem can run side by side.
[Sessions](sessions.md#forks) covers how the conversation is copied, which does not change.

The owner approved the commands, flags, fields, and events below.

## Commands

```
/fork [turn] [--here] [--files turn|now]
/fork take [session] [--undo]

servo session fork <id> [--at TURN] [--here] [--files turn|now]
servo session take <id> [--yes | --undo]
```

- **A fork gets its own worktree** on its own branch, made by the same host path as
  every other Servo worktree. It is trusted as any linked worktree is
  ([ADR-0072](../adr/0072-linked-worktrees-inherit-trust.md)): while the main checkout is trusted and
  every file that trust covers has the same content there, compared once the fork's files are in
  place. Otherwise, as when an earlier turn had another config, the owner is asked.
- **It opens in the same subfolder** of the checkout as its source.
- **`--here`** keeps the source's folder, as today. It cannot be combined with `--files turn`, which
  would rewrite files the source is using.
- Both commands print the worktree, the branch, and which files it started with.
- **From a `bash` call**, `fork` and `take` are refused. They write outside the sandbox.
- **`worktree_create` hooks are not asked**, as for the worktree of an agent. `servo session fork` has
  no session to ask them in.

**When a worktree cannot be made**, the fork works in place and says why: the folder is not a Git
checkout, has no commit, is in the middle of a merge or rebase, or the `worktree` plugin is off.
It then has the current files, whichever turn it was forked from. If the source session is open,
the message adds that both now edit the same files.

This is about forks a person makes. `/btw`, and agents started with `--fork`, are not affected.

## Which files it starts with

**From the latest turn**, the fork starts with the files as they are now. Staged, unstaged, and
untracked files are recorded as one commit on the fork's branch, as for
[agents](subagents.md#worktrees), with the source's checkout, index, and stash untouched. With
nothing uncommitted it starts at `HEAD`.

**From an earlier turn**, or while the source is running one, Servo compares the files now with the
files at the end of the forked turn. If they are the same, it goes ahead. If they differ, it asks:

```
Fork from turn 4
4 files have changed since then.

 > Files as of turn 4     what the conversation remembers
   Files as they are now
   Cancel

 M core/src/session.rs   M core/src/actor.rs   A core/src/queue.rs   D notes.md
```

- `--files turn` and `--files now` answer it. `servo session fork` cannot ask, so it fails and names
  the flag when they differ.
- **The fork's branch starts at the commit that was checked out then**, with the files of that turn as
  one commit on top. Starting from today's commit would make the branch look as if it undid
  everything committed since, and merging it would.
- **When a turn's files are not known**, only "as they are now" is offered, with the reason: the
  session is older than this feature, the folder could not have a worktree then, the snapshot
  failed or was dropped, or its commit is gone.

**The repository's filters run in the sandbox**, as [for agents](subagents.md#worktrees), whenever a
fork or `take` records files or writes them.

**Ignored files are not copied**, such as `node_modules` or `.env`, and submodules are left empty, as
for every worktree. The fork may need its dependencies installed again.

### Turn snapshots

At the end of each turn, once the files changed, the `worktree` plugin records them and the
checked-out commit. It is the same snapshot a fork of the latest turn uses, so there is one way to
record files and one to restore them.

- **It leaves no trace in the repository.** The objects go to a store in the session's own folder that
  borrows from the repository's. No ref, index, or object is written there until a fork is made.
- **It is not a checkpoint.** [Checkpoints](../adr/0034-checkpoints-plugin.md) follow each command and
  serve `/undo`. They leave out submodules and tracked files that match an ignore rule, and store
  contents without the repository's filters. A branch made from one would delete those files when
  merged, and could commit a decrypted file.
- **It runs in the session's sandbox**, able to write only to that store. Git runs the repository's
  configured filters, and one could be a script in the project that the model has changed. Where the
  session has no sandbox, a turn is not recorded while the repository's own config, and not the owner's,
  names a filter: nobody asked for this program to run.
- **The store is in the plugin's own state folder**, which the sandbox lets no command write
  ([executors](executors.md#macos-containment)). So a spawn that a plugin starts itself may name one folder
  inside that plugin's state folder as writable, for that spawn only: `SpawnSpec.own_state`, which
  `SessionCtx::spawn` checks is the plugin's own. A `bash` call cannot ask for one, and it is never offered
  when a refused command is asked about.
- **`turns.json`, beside the store, says which turn has which commits**, or why one is not known. Only Servo
  writes it. Turns keep their ids in a fork, so the entries of those it keeps are copied with the objects.
- **It runs in the background**, started by the `TurnEnd` hook. The next command waits for it, and so does
  the end of the session. After 10 seconds it is given up, and that turn is not known.
- Only top-level sessions take them. A fork copies those of the turns it keeps, so it can be forked at
  an old turn too. `-r --fork` always takes the files as they are now, since it cannot ask.
- **`worktree.snapshots` sets how many are kept**, 100 by default, and `0` turns them off. One adds at
  most 100 MiB, and old ones are trimmed. The setting is user-only. [Storage](storage.md) has the rules.
- **It asks for room first**, through `SessionCtx::storage()`. Over the session's limit, a quarter of the
  turns that take space go at a time, the oldest first, until there is enough. A turn that there is no room
  for is not known, with the reason, and the question about a fork's files shows it.
- The store uses the repository's own hash format, or nothing could be borrowed.

## What the fork is told

The copied conversation is full of the old folder's paths, so the fork's first request carries a
message from Servo: it is a fork, its folder and branch, the folder it came from, which files it
has, and that ignored files were not copied, with the names of those that [`.worktreeinclude`](other-harnesses.md#ignored-files-in-worktrees)
brought.

- With the `macos` sandbox the source folder is not writable from the fork. Without one, only this
  message keeps the model away from it.
- The fork keeps its source's system prompt, and [a message](agent-loop.md#a-prompt-that-changes) names the new folder. So its
  first request reads the conversation from the cache, and Claude's [earlier thinking](provider-apis.md#thinking) stays.
- Permission answers are not copied, and the mode is, as [permissions](permissions.md) says.

## Bringing work back

**`take` copies the fork's changes into the source's checkout**, uncommitted. In the fork it needs no
argument. In the source session, `/fork take <session>` names the fork, and with no name lists its
forks.

1. It compares the fork's files, committed or not, with what it started from or what was last
   taken.
2. It shows each file with its lines, and asks. `/fork take` does so on a [page](#the-pages), and
   `servo session take` prints the files with their counts. `--yes` skips this in a script.
3. It applies them all or, if one does not fit, none. Then it names the files that conflict and the
   branch to merge instead.

- **It covers the whole checkout**, also when the session is in a subfolder. Git silently skips files
  outside the folder it is run in, so it is run at the root, and the result is checked against the
  list that was shown.
- **It only adds what is new.** A second `take` brings what changed since the first.
- **`--undo` reverses the last take**, all or none, and the changes can be taken again.
- **The two sessions are held still.** A session holds a second lock, `turn.lock`, while it runs a turn.
  Turns share it, because a `/btw` question runs beside the turn it is about. `take`
  holds both alone, so it is refused while either is running one, in any process, and a turn started
  meanwhile waits. Nothing is held while the question is open, so what is new is compared again after a yes. A running job or agent in either is named in the question, since it may be
  writing files.
- **The source's model is told** which files came from the fork, with the owner's next message. The
  note is kept in the source session's protected folder, because the source is usually closed.

**The files are written in the sandbox of a session in the source's checkout**, with the owner's file
permissions, because git runs the repository's filters. A changed submodule, `.servo.json`, and a path that
looks like a repository of its own (`*.git`) stay in the fork and are named: no command may write those files.

**It is refused**, naming `git merge` where that works, when:

- the fork's branch now contains source commits it did not start with, after a merge or rebase. The
  comparison would include them.
- the fork was made with `--here`, or the source's folder is gone.
- the fork is open, for `servo session take`. Only the process that has a session open writes its log. From
  `/fork take`, `fork.taken` goes through that session's handle (`SessionOps::record_take`), which for one in
  another process is [`session.take`](detached-sessions.md). It does not wait for the turn: whoever takes
  holds `turn.lock`, and a turn that waits for it would wait forever.

For a fork of a fork, the source is the first fork.

**Git works too.** The branch is an ordinary one. Uncommitted work has to be committed in the fork
first, and `take` says so when it names the branch.

### The pages

`/fork` and `/fork take` show [pages](plugin-system.md#a-page-that-can-be-acted-on) that the owner approved as a
mock. Only what is described here reads or writes.

- **`Fork from turn N`** has a row for each version of the files, with what changed since the turn. Enter forks.
- **`Take from a fork`** lists the forks of the session that have a worktree. The list is up before the
  comparisons are done, and each row fills in as its own is.
- **What is new in one fork** has a row for all of it and one for each file, with its lines
  (`Sessions::fork_file`, read when the person gets there). `t` takes all of it, with no second question unless a job or
  an agent works in either session. With a file that does not fit there is no `t`, and the page says what to
  run instead.
- **When the fork changed after it was shown**, nothing is taken and the page shows what is new now.
- **`--undo` from the source** goes to the fork that was taken from last.

## Cleanup

- **A worktree stays until the owner removes it** with `/worktree rm`, which reports unmerged and
  uncommitted work and asks first ([ADR-0073](../adr/0073-confirmed-forced-worktree-removal.md)).
- **One that was never used is removed when its session closes**, with its branch. It counts as unused
  when nothing changed since the start, it holds no ignored file, which could be something the
  owner put there, apart from an unchanged copy that [`.worktreeinclude`](other-harnesses.md#ignored-files-in-worktrees) brought, and no other stored session works in it or was forked from it. A file git was told to
  pass over (`--assume-unchanged`, `--skip-worktree`) counts as a change, because git does not look at it. A folder that is ignored as a whole, such
  as `target/`, is build output and does not count, as with [agents](subagents.md), apart from a changed copy in it.
- **What it started from is kept** under `refs/servo/forks/<session>/`, with what was taken (`taken/<commit>`), until
  the session is deleted. Git would otherwise clean them up, and the start can be the only copy of
  the owner's uncommitted work from that moment.
- **Resuming the fork makes its worktree again** at the same path, from its branch, or from its start
  when it has none. If the branch is checked out elsewhere, the resume fails and says where.
- After a crash, an unused worktree is removed at the next resume or by `/worktree rm`.

## Records

`forked_from`, on `session.created` and in `meta.json`, has `workspace`: `source`, the folder the source
worked in; `worktree`, the root of the fork's own; `branch`; `start`, the commit the fork started at;
`base`, the source's `HEAD` when `start` is a commit of what was uncommitted there; and `files`, which is `turn`, `now`, or `here`. A fork put in a worktree also logs
`session.moved` with that record as `fork`, so its model is told in the same words after every resume, and
a fork of it is told where that one works. `fork.taken`, in the fork's log, holds the `snapshot` that was
taken, the checkout it went `to`, and the `files`, and `fork.untaken` reverses the last one that stands. A fork
of a fork counts only those after its own `session.moved`.

## Failure modes

| Failure | What happens |
|---|---|
| Git cannot make the worktree | No fork is made. The message holds Git's reason and offers `--here` |
| Servo dies between the worktree and the fork's log | The worktree is found with no session and removed by `/worktree rm` |
| `take` stops partway, as when the disk fills | The files that were changed are put back. If that fails too, they are named with the patch |
| The repository moved | Snapshots cannot find its objects, so earlier turns are not known |
| A submodule changed in the fork | It is listed as not taken |

## Performance targets

Measured with `scripts/fork-bench.py` (`task bench:forks`), which runs the real binary in a generated repository.
The targets are for the medians on macOS, where the sandbox runs. The owner set them on 2026-12-27, just above what was
measured, so that a change that makes one slower shows. A busy Mac can miss them.

| Metric, in a repository of 10,000 files | Target | macOS, median | Linux container without a sandbox, median |
|---|---|---|---|
| Forking, beyond `git worktree add` | At most 700 ms | 687 ms | 98 ms |
| A turn snapshot, with 20 files changed | At most 300 ms | 299 ms | 55 ms |
| `take` of 100 files | At most 850 ms | 831 ms | 294 ms |

The macOS numbers are 20 runs of a `dist` build on 2026-12-27, the slower of two rounds, on an Apple M1 Pro with macOS
26.6, while other work ran on it. A plain `git worktree add` took about 1050 ms there, and 118 ms in the container.

What is left on macOS:

- **The sandbox** adds about 250 ms to a fork and 80 ms to a `take`. Without one they take 431 and 747 ms. Most of it
  is the checkout, which the profile's rules slow by about 150 ms. They protect git's config and hooks.
- **Some twenty git commands run one after the other** in a fork, about 8 ms each. On macOS Servo looks up once which git
  `/usr/bin/git` starts, because starting it through that one takes 5 ms more.
- **Recording the fork's files** is the largest part of a `take`, about 350 ms.
- **A turn snapshot** takes 254 ms without a sandbox. It runs in the background.

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F8`.

| Area | Cases |
|---|---|
| Where | A worktree by default; a source in a subfolder; `--here`, also with `--files turn`; each reason to work in place; a fork of a fork; a source in its own worktree; from a `bash` call |
| Files | Now, with staged, unstaged, and untracked files; as of a turn, before and after a later commit, a plain `git commit`, an `/undo`, and a hand edit; a source running a turn; a fork forked at a turn it inherited; no difference; each reason a turn is not known; the flag missing in a script |
| Snapshots | The count, and `0`; a repository that uses SHA-256; A submodule, a tracked and ignored file, and a file with a filter survive a merge of the fork's branch; a filter in the project runs in the sandbox; nothing is written in the repository; after `git gc --prune=now` |
| Told | The first request names the folders; a write to the source is refused by the sandbox |
| Take | Committed and uncommitted work; from and to a subfolder; twice; undone and taken again; a conflict changes nothing; binary, renamed, linked, and deleted files; the owner's `diff` settings; after a merge from the source; either session running, in another process |
| Cleanup | Unused; unused with an ignored file; unused with only a folder that is ignored as a whole; unused with another session in it; used; the branch checked out elsewhere; resumed after each kind of removal; a crash |

## Decisions

| Decision | Why |
|---|---|
| A worktree by default | Two sessions in one folder overwrite each other |
| The branch starts at that turn's commit | It can be merged without undoing later work |
| `take` leaves changes uncommitted | The owner reviews them as their own edits |
| All or nothing | A half-applied change is harder to fix than a refused one |
| Snapshots of their own | A checkpoint leaves out files that a commit has to hold |

Trials on 2026-12-22 confirmed the steps. A snapshot kept a submodule, a tracked and ignored file, and
a filtered file, wrote nothing in the repository, and became a branch that survived a full `git gc`.
A conflicting patch changed nothing.

## Out of scope

- **Resolving conflicts in `take`.** The owner or the model merges the branch.
- **Comparing two forks side by side.** `/diff` shows each.
