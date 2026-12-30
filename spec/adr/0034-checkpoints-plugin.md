---
type: Architecture Decision Record
title: "ADR-0034: Checkpoints are a published plugin over a session-owned shadow repository, with a per-plugin session state directory"
description: Ship F52 as servo-agent-plugin-checkpoints, a published crate, keeping one restore point per change in a git repository the session owns inside a new write-protected plugin state directory, restoring files and telling the model, and bounding history with max_history.
tags: [spec, adr, plugins, sessions, sandbox]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-19T00:00:00Z" }
---

# ADR-0034: Checkpoints are a published plugin over a session-owned shadow repository, with a per-plugin session state directory

**Status**: Accepted, amended by [ADR-0058](0058-shadow-takes-the-checkouts-object-format.md)
**Date**: 2026-12-19
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0024](0024-publish-the-skills-plugin.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md) · [ADR-0032](0032-btw-plugin-and-ephemeral-forks.md)
**Amended by**: [ADR-0064](0064-auto-refuses-first.md) · [ADR-0061](0061-storage-is-trimmed-before-sessions.md) · [ADR-0163](0163-what-git-brings-is-not-a-change.md)

## Context

Checkpoints and undo (`F52`) let a person take back what a session changed in
their checkout. The model has one tool, `bash`, so there is no edit tool to hook:
the only way to learn what a call changed is to look at the tree before and after.
Five facts about the harness shape the design.

- **Hooks know almost nothing about the session.** A hook gets the session id and
  the working directory. No plugin API names the session's own directory, so a
  plugin that keeps per-session files has no place to put them
  ([ADR-0024](0024-publish-the-skills-plugin.md) gave plugins the workspace, not the
  session's store).
- **The sandbox allows the whole session directory.** The `macos` executor grants
  writes to the session's own directory and denies only the host-owned entries in
  it ([ADR-0015](0015-macos-containment-policy-and-egress.md)). State a plugin later
  trusts, such as a repository `/undo` restores from, would be writable by the
  commands the model runs.
- **A slow hook switches the plugin off.** A hook that errors, panics, or exceeds
  its timeout (5 seconds unless the plugin declares more) disables that plugin's
  hooks for the rest of the session. The first snapshot of a large checkout is the
  slowest.
- **`ToolAfter` is not run for every call.** It is skipped for a call that was
  interrupted, vetoed, or could not run, so an interrupted call's changes are only
  visible to the next snapshot.
- **The CLI links the plugin unconditionally**, so `cargo publish -p servo-agent`
  refuses to upload until the plugin is on crates.io
  ([ADR-0013](0013-publish-the-secrets-plugin.md)).

## Decision

### A removable, published plugin

`servo-agent-plugin-checkpoints` (plugin id `checkpoints`) snapshots the session's
git checkout after each `bash` call, and registers `/undo`. It is a published
crate, FSL-1.1-MIT with its own `LICENSE.md`, depends only on `servo-agent-sdk`
among workspace crates, and is on by default. Disabling it with
`checkpoints.disabled` removes the hooks and the slash command.

- **Published set:** a crate in the published set, with its order derived from
  the manifests by `scripts/publish-crates.sh` and the release skill under
  [ADR-0042](0042-published-set-from-manifests.md). The release procedure in
  [ADR-0014](0014-local-releases-with-the-release-skill.md) is otherwise unchanged,
  and the first release after this decision publishes the crate.
- **Id and name:** the id is `checkpoints`, plural, matching the crate and the
  config entry. The spec's earlier placeholder was `checkpoint` (crate
  `servo-plugin-checkpoint`); nothing shipped under it.
- **Two settings:** `checkpoints.max_history`, an integer from 1 to 1000, default 50,
  is how many restore points are kept; `checkpoints.exclude`, default empty, lists
  gitignore-style patterns a checkpoint skips. A value out of range or of the wrong
  type, or any other key, stops the build and names the key, as
  `compaction.auto_threshold_percent` does.
- **Hook timeout:** the manifest declares 30 seconds, because the first snapshot of
  a session hashes every file the checkout does not ignore. Anyone who needs longer
  sets `checkpoints.hook_timeout_s`, the host's generic key.
- **Hooks and command:** `ToolBefore` and `ToolAfter` take snapshots; `TurnStart`,
  `UserMessage`, and `SessionEnd` keep labels, deliver the undo note, and prune.
  `/undo` is a slash command with no CLI verb, because it acts on the open
  session's checkout ([surfaces](../tech/surfaces.md#command-structure)). It is
  refused while a turn runs.
- **Child sessions do nothing.** Each hook returns at once when the context has no
  session handle, which is a child's case. The parent's call that ran the child
  already captures what the child changed.

### The restore points live in a repository the session owns

The plugin keeps a bare git directory at `<plugin dir>/repo`, with its own index
at `<plugin dir>/index`, and uses the project root as its work tree. It never
writes the user's git: no refs, index, `HEAD`, stash, or config. Every file a
snapshot reads and every file a restore writes is addressed by the shadow
repository's own git directory, never the checkout's.

- **Checkout only.** The checkout root, found from the session's own working
  directory as its nearest ancestor with a `.git` entry (not from the registration's
  host context, because the frontend's `/undo` is registered by a build made for
  the directory the process started in), must have one (a directory, or a
  file that names a linked worktree's git directory). Outside a checkout the plugin
  warns once per session ("checkpoints are off: `<root>` is not a git checkout")
  and stays off. Detection reads files only (the `.git` entry, `gitdir:`, and
  `commondir`), the way the sandbox does, so a hostile repository's config is never
  run to find out.
- **One restore point per change.** A row is a ref, `refs/servo/checkpoints/<seq>`,
  with the sequence number zero-padded. It points at a commit whose tree is the
  after-state, and whose single parent is a parentless commit holding the
  before-state. Every row therefore carries its own before-tree. The oldest row kept
  stays restorable, and a row can be dropped without touching any other.
  `refs/servo/head` points at the newest state: the latest row, or the parentless
  baseline before any change. The subject of each commit is the label; the trailers
  are `Servo-Kind` (`start`, `call`, `outside`, or `undo`), `Servo-Call`, and
  `Servo-Prompt` (the first line of the turn's prompt, at most 60 characters).
- **Rows are one per changing call.** A call that changed nothing records nothing.
  A change nobody checkpointed, made by the person, a job, or an interrupted call
  between calls, is recorded as a row of its own (kind `outside`) before the next
  call's, and an `/undo` records a row of kind `undo`, so an undo is itself undoable.
- **Snapshot points.** `ToolAfter` records the call. Before every call,
  `ToolBefore` first snapshots whatever changed since the last row, so a change made
  between turns or while one runs, which `ToolAfter` never sees, is named rather than
  folded into the model's call. With no history yet, that first snapshot is the baseline
  (kind `start`). `ToolBefore` runs at priority 1000 so it sees the final arguments
  and can read the call's `description` for the label.
- **Storage borrows the checkout's objects.** `objects/info/alternates` points at
  the checkout's common `objects`, so a file unchanged since the checkout last wrote
  it is stored by reference and only new or changed content is written.
- **Isolation.** The shadow runs with `GIT_CONFIG_GLOBAL=/dev/null` and
  `GIT_CONFIG_NOSYSTEM=1` and its own config, so no hook, filter, `fsmonitor`,
  `autocrlf`, or signing setting applies and raw bytes go in and come out. The
  checkout's config and hooks are never read. Ignores match what `git status`
  shows: in-tree `.gitignore` files, the checkout's `info/exclude` (copied when the
  repository is opened), and the person's global excludes file, resolved once with
  `git config --global --path --get core.excludesFile` and the XDG default. Ignored
  files are never captured and never touched by a restore.
- **Concurrency.** One process-wide lock per repository path serializes the hooks
  and `/undo`. The task that runs git holds the owned guard, so a cancelled hook
  cannot release it while git is still running.

### What is skipped, and what a restore leaves alone

`checkpoints.exclude` adds gitignore-style patterns to what a checkpoint skips,
because a large or generated directory the checkout does not ignore would otherwise
be read, stored, and restored. The patterns are written after the checkout's
`info/exclude` in the shadow's own, so git applies them at capture; a `.gitignore`
`!` rule still wins. A leading `!` or `#` is refused: the first would capture
something the checkout ignores, and the second would silently do nothing.

A rule that no restore point holds (the checkout's `info/exclude`, the global ignore
file, a pattern) applies to old rows too. Without this an undo of a row recorded
before the rule would write the old content over a file the person now keeps out of
checkpoints. So a restore removes such files from its target first, and a new rule
moves the newest state past them without recording a row. A `.gitignore` rule is
left to the state being restored, because undoing the change that added it must
also bring its file back.

The settings are recorded in the shadow's config by the hooks and read from there by
`/undo`, since the frontend's build may have other settings than the session's.

### Retention is one ref per row

At most `max_history` rows are kept. Recording a row creates its ref, moves
`refs/servo/head`, and deletes the oldest refs beyond the cap in one
`update-ref --stdin` transaction. Because every row has its own before-commit,
dropping a ref rewrites no history. When rows were dropped the plugin writes a
`prune-due` marker, and the `SessionEnd` hook runs `git prune --expire=now` and
removes the marker, so reclaiming the content stays off the turn path. A session
that was killed leaves the marker, and the next end of that session prunes. The
repository has no reflog, so a dropped row is unreachable the moment its ref goes.
An `/undo` row counts toward the cap like any other.

### An undo restores files and tells the model

`/undo` lists the kept rows newest first in a picker and restores the chosen row's
before-state. It first snapshots the current state (kind `outside` if it changed),
then restores, then records the restored tree as a kind `undo` row. It prints what
was changed back, re-created, and removed (at most 20 paths each, then "and N
more"), names any outside changes it reverted, and says how to bring them back. The
same summary is appended to the next user message as a short note, so the model's
view of the disk matches the disk. `/undo` does not rewind the conversation.

The note is held in a process-wide table keyed by the session's plugin state
directory, not in a file under that directory. (The slash command and the hooks
come from separate builds of the plugin, one for the frontend and one for the
session, so the process is the one thing they share.)
The next user message is text the model trusts as the person's, so a file that a
command could write would let anything the model merely read put words in the
person's mouth, and under an executor that does not confine writes (`none`, the
default) every command can. An undo and the message after it are in one process,
so nothing has to survive a restart; the price is that a note is lost if the
session ends before the next message.

A restore checks every blob of the target tree first (`ls-tree -r` with
`cat-file --batch-check`, skipping gitlinks); a missing object refuses the restore
and changes nothing. A failure part way, or a failure to record the undo's own row once the
files have moved, rolls back to the pre-undo state and reports both results.
Ignored files, nested repositories, and submodules are not touched.

A restore also refuses, before writing anything, when it would write over something
no row holds: a directory holding ignored files where a file must return, or an
ignored file whose content differs from what would be written (a `.gitignore` rule
the undone change added is how that happens). The alternative, saving the file into
the undo's own before-state, was left out to keep the rule simple: the person moves
the file aside and undoes again.

The shadow neutralises what the checkout's attributes could do to the bytes
(`info/attributes` of `* -text -ident -filter -working-tree-encoding`, which outranks
`.gitattributes`), reads the checkout's ignore rules again before every snapshot, and
leaves nested repositories out altogether: git's entry for one names a commit a
restore never enters, so a row whose only change was that entry could not be undone
and would only use up the history.

### Plugins get a per-session state directory

The SDK gains `PLUGIN_STATE_DIR = "plugins"`, `SessionHandle::dir` (the session's
own directory, `None` by default) and `SessionHandle::plugin_dir(plugin)`
(`<dir>/plugins/<plugin>`), and `SessionCtx::plugin_dir()` (the same path for the
context's own plugin). The host sets the directory once per session on the hook
chain through `SessionState::set_session_dir`; a child's handle names the child's
own directory. Nothing creates the directory: the plugin makes it, mode `0700`,
when it first writes. A fork does not copy it, because a plugin's state describes
the session it was made in. `SessionSettings` gains a required `session_dir`
field, which breaks core's struct literals and is why the release that ships this
is a 0.x minor bump.

### Two more seams: scrubbing what a hook keeps, and whether hooks still run

A hook sees a call's arguments as they will run, with any credential in them, and
only the host's own copy is scrubbed. A label is kept in the restore point for as
long as the session is, so the plugin labels a call by its `description` and never
by its command, and it needs the description scrubbed as well: the model writes it,
and can write a credential into it. `SessionCtx::redact(text)` returns the text with
what the session's redaction boundary removes taken out, through a closure the host
installs (`SessionState::set_redactor`, a `RedactFn`) when the session gets its
boundary and again when a reload replaces it. With none installed it returns the
text unchanged. The plugin scrubs the whole description before it cuts it to a
picker row, so a credential the cut would split is not left half showing.

The note that tells the model what an undo moved rides on a `UserMessage` hook, and
a hook that faults turns off every hook of its plugin for the rest of the session.
An undo then would change files under the model with no note, and no restore point
would be recorded after it. `SessionHandle::hooks_active(plugin)` (default `true`)
lets `/undo` ask first; the host answers from the set of faulted-off plugins the
session keeps, shared with the frontend's, a command's, and a child's handle, so a
fault after the handle was made is still seen. `/undo` then refuses and changes
nothing, and says a `/resume` or a new session turns the plugin back on. Both are
additive to the SDK.

### The sandbox protects the state directory

The `macos` executor write-denies `<session>/plugins/`, with the rest of the
session's host-owned entries (`blobs`, `outputs`, `run`, `bin`), so a sandboxed
command can neither write, rename, nor remove what a plugin kept there. That is
what lets the plugin trust the shadow repository's config, refs, and `prune-due`
marker: the model's commands cannot have edited them. The text the model is told
after an undo is not kept there at all, for the reason given above.

## Alternatives Considered

### Record checkpoints in the user's git

Stash entries, commits on a hidden branch, or a ref namespace in the checkout's own
repository.

- **Pros:** No second repository, and the objects are already there.
- **Cons:** Writes the user's refs and object store, shows up in `git stash list`,
  `git reflog`, `git gc`, and every tool that reads them, and needs the checkout's
  config and hooks to run (a `pre-commit` or a clean filter is code the repository
  controls). A restore point must never alter `git status` or `git log`.
- **Why rejected:** Checkpointing has to leave the person's git history, index, refs,
  and config byte-for-byte unchanged. Only a repository the session owns can promise
  that, and borrowing the checkout's objects read-only gets the sharing without the
  writes.

### Checkpoint any directory, not only git checkouts

A content store of Servo's own, or a snapshot of whatever directory the session ran in.

- **Pros:** Undo everywhere, including scratch directories.
- **Cons:** A home directory or a build tree has no ignore rules to say what is
  noise, so a snapshot could be gigabytes; a git checkout already says what is
  tracked, what is ignored, and what a nested repository is.
- **Why rejected:** Bounded size and well-defined semantics need an ignore model the
  person already maintains. Outside a checkout the plugin says so once and stays off.

### One restore point per turn

- **Pros:** Fewer rows, and the picker reads as the conversation does.
- **Cons:** A turn can make dozens of calls, and a person who wants to keep the
  first half of a turn's work cannot. A turn is also a poor unit for an interrupted
  turn or a long one.
- **Why rejected:** The unit a person recognizes is a change ("ran the migration"),
  and the call's description is a better label than the prompt. The prompt is kept
  as the row's detail.

### Rewind the conversation as well, or restore silently

- **Pros:** A rewind makes the model and the disk agree by construction, and a silent
  restore has no note to carry.
- **Cons:** A rewind throws away turns the person may want, and the log is
  append-only. A silent restore leaves the model believing files exist that do not,
  and its next edit then fails or is wrong.
- **Why rejected:** `/undo` restores files only and tells the model once, in the next
  user message. `/fork <turn>` already rewinds the conversation, so there is one way
  to do each.

### A seam that names only the session directory

`SessionHandle::dir` alone, with each plugin choosing its own subdirectory.

- **Pros:** Smaller surface.
- **Cons:** The sandbox has to deny every name a plugin might pick, or none; the host
  cannot remove or exclude a plugin's state without knowing its name; two plugins
  could collide.
- **Why rejected:** The convention `<session>/plugins/<id>` must be a contract that
  host, sandbox, and plugins share, so it is a constant (`PLUGIN_STATE_DIR`) and a
  method that builds the path.

### Derive the path from `servo_home`

A plugin computes `<servo_home>/sessions/<id>/plugins/<id>` from the context.

- **Pros:** No SDK change.
- **Cons:** The store layout becomes a convention each plugin re-implements, and a
  host that moves the store, or a handle that names a child's directory, breaks every
  plugin silently. The sandbox still would not know the name.
- **Why rejected:** A convention is not a contract. The host owns where a session
  lives, so the host says.

### A self-contained copy instead of alternates

- **Pros:** The shadow does not depend on the checkout's object store, so a `git gc`
  or `git prune` there cannot invalidate a row.
- **Cons:** Every file the checkout tracks is copied into the shadow on the first
  snapshot, which doubles the disk use for a large repository and makes the first
  snapshot as slow as a clone.
- **Why rejected:** Borrowing makes only changed content cost space. The price is a
  ceiling: an object the checkout held when the row was recorded, and its own
  `git gc` has since pruned (a blob from before an amended commit, say), is gone. A
  restore checks for it first and refuses that row with nothing changed.

### Run the checkout's git, with its configuration

- **Pros:** The same ignore and attribute behavior as the person's own git.
- **Cons:** A repository's config, hooks, filters, and `fsmonitor` command are code
  the repository controls and would run on every call. Filters and `autocrlf` also
  change bytes on the way in and out.
- **Why rejected:** The shadow runs with no global, system, or checkout config. Ignore
  parity comes from reading the same ignore files, not from running the checkout's
  git.

### Squash or rebase old history to enforce a cap

- **Pros:** One linear history.
- **Cons:** A rewrite touches every kept row, can lose a before-state, and needs the
  repository lock for as long as it takes.
- **Why rejected:** One ref per row, each with its own before-commit, drops a row by
  deleting a ref.

### Snapshot only after a call

- **Pros:** One hook, simpler.
- **Cons:** A change made between turns, by the person or a job, is folded into the
  next call's row, so undoing that call also reverts the person's own work without
  saying so.
- **Why rejected:** `ToolBefore` records those changes before each call as an
  `outside` row, and the report names them.

### Off by default

- **Pros:** No cost for anyone who does not want it.
- **Cons:** An undo that must be turned on before the mistake is not there when the
  mistake happens.
- **Why rejected:** The owner chose on by default. `checkpoints.disabled` and
  `checkpoints.max_history` bound the cost.

## Consequences

- **Easier:** Taking back a model's changes with one command and one pick, without
  the person having committed first, and without checkpoints appearing in
  `git status`, `git log`, `git stash list`, or `git reflog`. A resumed session keeps
  its rows. Any plugin can now keep per-session files that a sandboxed command cannot
  rewrite, and can scrub what a hook keeps and tell when its own hooks are off.
- **Harder:** Every published crate moves in step at each release. Adding
  `SessionSettings.session_dir` breaks struct literals of `SessionSettings`. Every
  changing call now costs a `git add -A` and a `write-tree` of the checkout.
- **Ceilings, documented and not built:**
  - The first snapshot hashes every non-ignored file, once per session. The upgrade
    path is to seed the shadow index from the checkout's index.
  - A child session whose working directory is outside the parent's project is not
    checkpointed.
  - `max_history` bounds rows, not bytes. One huge non-ignored file stays on disk
    until its row is dropped and the session ends. A byte cap waits on
    `session.storage_limit` (`S443`, still reserved).
  - `/undo` is recorded in the shadow repository and in the next user message, not
    as a log event, because plugins cannot commit events. The note to the model is
    lost if the session ends before that message.
  - An object the checkout's own `git gc` pruned makes that row refuse to restore.
  - Ignored files are never captured, so a deleted ignored file is not recoverable
    by `/undo`; nested repositories and submodules are not captured and are left
    alone.
  - A hook that exceeds its timeout switches the plugin off for the session, as it
    does for every plugin.
  - The write protection exists only under the `macos` executor. Under `none`, a
    command can already do anything the person can, so a tampered shadow repository
    gives it nothing new, but nothing stops it either.
- **Follow-ups:** `S475` carries the SDK seam and the sandbox protection, and `S476`
  the published set. [ADR-0028](0028-worktree-plugin.md) called the worktree plugin
  an earlier published crate; the manifest-defined set is corrected in
  place as a factual fix, not a change of decision.

## Revisit When

- `session.storage_limit` ships, so a byte cap can sit beside `max_history`.
- The first snapshot's cost matters in practice, and seeding the shadow index from the
  checkout's index is worth building.
- A plugin can commit events, so an undo can be a log record.
- Undo is wanted outside a git checkout.
- The checkpoints plugin stops being a default dependency of `servo-agent`.

## Related

[ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0024](0024-publish-the-skills-plugin.md) · [ADR-0028](0028-worktree-plugin.md) · [Tech spec: Plugin system](../tech/plugin-system.md#checkpoints-plugin) · [Tech spec: Executors](../tech/executors.md) · [Roadmap: F52](../ROADMAP.md)
