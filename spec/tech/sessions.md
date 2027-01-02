---
type: Technical Spec
title: Sessions and storage
description: Session filesystem layout, the authoritative event log, crash recovery and resume, and the SessionHandle API a frontend drives.
tags: [spec, tech, sessions]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }
---

# Sessions and storage

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0005](../adr/0005-process-per-session.md), [ADR-0008](../adr/0008-reconcile-an-orphaned-command.md), [ADR-0009](../adr/0009-record-a-reaped-command-in-the-log.md), [ADR-0027](../adr/0027-settle-descendants-on-resume.md)

A session is a directory and its event log is the truth. `meta.json` is a cache the log rebuilds, and the lock and the sidecars beside it are bookkeeping that costs nothing to lose. The payloads are not: `blobs/<sha256>` holds content the log cites only by hash, and `outputs/bash-<n>.txt` holds output the log only excerpts and then points at, so deleting either loses session data rather than costing a rebuild.

## Session API

The `SessionHandle` trait is the only way to drive a session. The TUI, the headless runner, and plugins use it; a surface in another process uses the same boundary through the [session connection](protocols.md#session-connection) ([ADR-0003](../adr/0003-fixed-loop-drivable-sessions.md)).

`SessionHandle` itself declares nothing: it is the name for three traits, each built on the one before. `SessionRef` is what a session is
(`id`, `depth`, `model`, `cwd`, `dir`, `plugin_dir`, `title`, `activity`, `reasoning`, `approval_report`). `SessionOps` is what a command in a
session asks for (`spawn`, `rename`, `context`, `edit_context`, `ask_summarizer`, `elicit`, `fire_hook`, `complete`). `SessionDriver` is what a
frontend drives with (`ask`, `send`, `steer`, `take_queued`, `drop_queued`, `send_unsent`, `subscribe`, `watch`, `history`, `snapshot`, `interrupt`, `wait_idle`, `set_reasoning`, `set_model`, `reload`, `run_shell`,
`resolve_approval`, `resolve_question`), plus two read-only reports of a session as it is: `system_prompt` and `inspect`. `resolve_question` drives the separate question
plane ([ADR-0035](../adr/0035-owner-questions.md)): it resolves the named pending
`QuestionId` with a `QuestionReply` (`Answered`, `AnsweredChoices`, or `Declined`) only on the driven handle,
and every other handle refuses by default, just as for approvals. The snapshot carries
the redacted question records and outcomes, never an answer.
The end of a session closes each question that still waits as `cancelled`, and its record is in the log before the log is let go of.
The signatures and the rules behind them are in
[tech/plugin-system.md](plugin-system.md#session-api). A durable fork that a plugin drives, and a method that
requests an approval, are no methods of the handle; a person's fork goes through `Sessions::fork`
([Forks](#forks)). `ephemeral_fork` is the one fork a handle makes today: an
in-memory copy for a question that must leave nothing behind ([Ephemeral
forks](#ephemeral-forks)).

`Sessions` (`create`, `resume`, `list`, `models`, `fork`, `close`, `leave`) is handed to frontends and
to plugins that need top-level sessions. A host may add `SessionControl` (`startup`, the answer to what it asks,
`before_first_send`, `holder`), `SessionSurfaces` (what a surface reads back), and the admin
traits, `WorktreeAdmin::remove_worktree` among them ([plugin system](plugin-system.md#session-api)).
`create` and `resume` take `OpenOptions`: who answers approvals and owner questions, the request
parameters, effort, attachments, and an extra event sink. `servo-agent` implements the traits
once, over the same assembly `servo run` goes through, so a surface and a script cannot open a
session differently. `list`
returns the sessions it read together with the diagnostics for the ones it could not, so a
directory left out of a listing is still named by every surface that shows one, not only by
`servo session ls`: narrowing that report to the command that happens to print it would make the
warning a detail of one frontend.

A directory is what ties listing and resuming together: `list` filters by it before its limit,
so a limit of one asks for the newest session *in that directory*. A listing shows every session,
children included. `resume(Latest, cwd)` takes the newest session *a person started* there: a
child, any session whose index names a `parent_id` at any depth, is never the latest, so the two
name the same session unless a child holds the newest log. A servo killed while a plugin's child
session is running leaves exactly that: the child has the newest log and the parent is the
conversation left unfinished, so resuming the newest session of any kind would continue the child
and never settle the parent. A child stays listed and is resumed by its id; a directory that holds
only children answers `NothingToResume`, and its hint says a child is resumed by its id while the
session that started it is still stored (a child's spawn spec is read back from its ancestors'
logs, so one whose ancestor was deleted cannot be resumed). A
directory whose log cannot be read has no parentage to read, so it stays a candidate. Both are
ordered by the same thing, the last timestamp in each session's own log, which is applied before
the limit rather than after: a stale `meta.json` sorts its session below one it outranks, so
ordering by the cache and truncating would name a different session than the resume that follows.
A resume id whose prefix names more than one session is refused instead of resolved to the first
match. The manager records the directory it was given in the only spelling
the store can match: the absolute, UTF-8 form `assemble` writes for `servo run`. A directory that
cannot be read that way is an error and never a dropped filter, which would list every workspace
instead of the one asked for.

How later features map onto the API (validation of "zero loop changes"):

| Feature | Mechanism |
|---|---|
| Subagents (`F54`) | `agent` starts a child session held by the background service, and its answer reaches the parent as a message of its own in the `user` role, apart from the developer message that says it ended ([subagents](subagents.md#results)) |
| `/btw` (`F55`) | slash command → `ephemeral_fork()` → `ask(framed question)` inside a future handed to `FrontendServices::aside` → the surface shows the answer in a box and drops the future, and with it the fork ([ADR-0032](../adr/0032-btw-plugin-and-ephemeral-forks.md)) |
| Spend and length limits (`F12`) | `turn_start` / `model_request` hooks return `Stop("budget reached: …")` |
| Model-managed context | `context` command emits `context.edit` events through the session's handle. The `core.edits` policy applies them in `view()`, live and after a resume ([ADR-0019](../adr/0019-model-managed-context-by-edits-and-priority-selection.md)). |
| Compaction (`F11`) | `compaction` plugin: `/compact` and an optional `TurnStart` hook ask the summarizer through the session's handle and commit a `context.edit` for each summary; its `compaction` policy wraps `core.edits` |
| Workflows | Plugin that orchestrates multiple child sessions |
| Desktop | A client of the [session connection](protocols.md#session-connection), which maps JSON-RPC over a private Unix socket to `SessionHandle` |
| Worktrees (`F101`) | `CreateOpts::worktree` and `SessionControl::before_first_send` build a session in a new worktree before its first prompt, and the old one is discarded. The model, the effort, the permission mode, and the name its owner gave it go along, and so does every message that waits, which the new session reads before any other. One that is sent meanwhile waits for the move too, and stays with the old session if that fails. A session that has done something (a turn, a `!` command, an agent) is not moved. One that was moved leaves no log, not even of the hook that was asked. The session's `cwd` is the worktree, so nothing else is recorded ([ADR-0028](../adr/0028-worktree-plugin.md)) |

## Filesystem layout

```text
~/.servo/                         # SERVO_HOME overrides; local filesystem with reliable flock
  config.json
  keybinds.json                   # TUI keymap overrides
  trust.json                      # project trust grants
  trust-files.json                # where a start last found the trust files of large projects
  workspaces.json                 # what the owner calls their projects
  history                         # TUI input history
  logs/servo.log                  # local diagnostic log (F104): daily rotation,
  logs/servo.log.YYYY-MM-DD       # active file plus up to six dated archives kept, 50 MiB in all
  run/servo-<uid>/<ulid>.sock     # a dispatcher socket, one per session that hosts
                                  # commands, or a session connection's; dir 0700,
                                  # socket 0600
  run/hosts/<ulid>.json           # what the process of a running session is and does,
                                  # locked while it lives (detached-sessions.md)
  run/teller.lock                 # held by each app that tells the owner in place of the hosts
  run/browser.lock                # held by each app that has a browser for any session
  run/programs/<version>-<key>.lock  # held by whoever uses that copy of the program
  programs/<version>-<key>/       # the copies of the program that hosts run from,
                                  # removed once nothing uses them
  deleted/<ulid>/                 # a session on its way out, which nothing lists
  usage/kept.jsonl                # what deleted sessions used (usage-records.md)
  sessions/<ulid>/
    meta.json                     # id, cwd, title, created_at, updated_at, model, provider, api,
                                  # parent_id, depth, forked_from, status, servo_version
    events.jsonl                  # append-only event log (authoritative)
    usage.json                    # what the session used, saved when its log was let go (usage-records.md)
    lock                          # flock held by the owning process
    turn.lock                     # flock held while a turn runs, or while a fork's changes
                                  # are taken (fork-worktrees.md)
    dropped                       # the offset and length of the torn tail the count
                                  # already accounts for, and the running total, until
                                  # a resume records them
    reaped                        # what a resume found running in run/, until it
                                  # records it (ADR-0009)
    storage.json                  # what was trimmed, whether the session is kept
                                  # (storage.md), and when it was archived
                                  # (session-library.md)
    unsaved                       # only in a run that is not saved: the id of its top
                                  # session (visibility.md)
    blobs/<sha256>                # system prompts, persisted parsed replies, and the
                                  # files a person attached to a message
    requests/<req_id>.json        # what Servo's own requests said (usage-records.md)
    outputs/bash-<n>.txt          # saved bash outputs (model-readable), counted from 1
                                  # and never overwritten
    run/<servo_pid>-<ordinal>.guard  # a running command's process group, so a later
                                  # process can stop it (ADR-0008)
    jobs/<job_id>.log             # background job output, host-owned
    jobs/run/<job_id>.guard       # background job process group guard, reaped on resume
    plugins/<plugin id>/          # a plugin's own per-session state (PLUGIN_STATE_DIR), made
                                  # by the plugin when it first writes; the checkpoints
                                  # plugin keeps its shadow repository here and jobs keeps
                                  # per-job records in plugins/jobs/<job_id>.json
    bin/                          # command shims, rebuilt at each process start
    tmp/                          # private per-session scratch, mode 0700, exported
                                  # to commands as TMPDIR
    scratch/                      # what the model keeps, mode 0700 (plans.md)
    plan/<n>/                     # the files of a plan, made by the plan plugin
```

A dispatcher socket lives under `$SERVO_HOME/run/servo-<uid>/`. When that path
would exceed 100 bytes, is not UTF-8, or there is no servo home, it falls back
to `/tmp/servo-<uid>/`; the fallback is shared temporary space and is never a
writable root or a narrow grant. The socket directory is `0700`, the socket is
`0600`, and the `macos` executor cannot write the socket path or, for a shared
temporary fallback, its parent directory.

- `$SESSION` is that directory, and every command the session runs gets it. The
  path is long enough that naming it costs a truncated result most of its width,
  so the spill a result points at is named `$SESSION/outputs/bash-1.txt`: short
  enough to read at a glance, and — because it is a variable the shell expands —
  already the argument that reads it back.
- `usage.json` is a session's saved usage, a cache read only while it still describes
  `events.jsonl`; it is written again whenever the log is let go
  ([usage records](usage-records.md#a-sessions-saved-usage)).
- **`plugins/<plugin id>/` is a plugin's own state for this session**
  ([ADR-0034](../adr/0034-checkpoints-plugin.md)). The host never creates it or reads
  it: a plugin finds it through `SessionHandle::plugin_dir` or `SessionCtx::plugin_dir`
  (the path is `<session>/plugins/<plugin id>`, built from the SDK's `PLUGIN_STATE_DIR`)
  and makes it `0700` when it first writes. The `macos` executor write-denies the whole
  `plugins/` directory, so a command the model runs cannot rewrite what a plugin later
  trusts. The `jobs/` directory is write-denied too: background job logs and guards are
  host-owned, so a model command cannot alter the output it is shown or the guard that
  death or resume relies on. Losing plugin state loses only what that plugin kept, never
  the session, and it goes with the session directory. A child keeps its own, beside
  its own log.
- A child session is a sibling of the session that started it, with the same
  layout: `parent_id` and `depth` in its `meta.json` are what make it a child, and
  a session started by a person has no `parent_id` and a `depth` of `0`. Its own
  `session.created` carries both, so the cache rebuilt from the log keeps the
  link: a child whose `meta.json` a crash lost is not read back as a session
  someone started, and it cannot spawn deeper than it was allowed to. A resume of
  the session that started a child, at any level above it, settles it: it stops what
  the child left running, closes its open turn, and records its groups, so a child a
  crash left is no longer `active` once its ancestor is resumed ([ADR-0027](../adr/0027-settle-descendants-on-resume.md)).
- **`tmp/` is the session's private scratch directory.** It is created mode `0700` when a session is opened, and `$TMPDIR` is set to it in every command the session runs after the sandbox environment allowlist is applied. Shared system temporary directories are not writable inside the sandbox; a command that ignores `TMPDIR` fails closed instead of writing to `/tmp`.
- `meta.json` is a cache rewritten atomically (write temp, rename) on `session.created`, title, status, or model change. It appears when the session gets its identity: a directory whose log holds no `session.created` is not a session, is left out of `session ls`, and is refused by a resume. `open` rebuilds the cache from `events.jsonl` whenever the two differ; a listing reads the cache and never writes it, because it holds no lock. A rebuilt cache reads a last turn that started and never finished as `Active`, so the cache a crash lost says what the cache the log would have produced says. Before trusting that cache, a listing reads the log's `session.created` header and gates on its schema: a log written with a newer schema than this build reads is left out with a `NewerLog` diagnostic naming the schema and writer, and the CLI tells the person to upgrade Servo; a schema older than the supported minimum is corrupt. A directory whose log cannot be opened or read at all is left out of the listing with one diagnostic naming it instead of failing the walk when it has no usable cached `meta.json`, and `servo session ls` prints that diagnostic as a warning on stderr and still exits 0. Several `NewerLog` diagnostics are one warning with their count and the newest writer, in the CLI and the terminal alike, because they have one cause; `servo session ls --unreadable` lists every session left out, with the reason. One corrupt session does not cost the person the others. When that log's cached `meta.json` is valid, the cache still lists and dates the session, so ordering by activity can select it and the open reports the read failure. A log whose size cannot even be read joins that skipped list rather than failing the walk, because a listing that stops at one unreadable directory is a listing the person cannot use to find the others.
- **A session is dated by its log**, not by the cache: `--resume` alone picks the latest session a person started in the directory (a child is never chosen) by the `ts` of the last event in `events.jsonl`, read from the tail of the file, and falls back to the cache's `updated_at` only when the log holds no record it can read. The cache is written on a title or model change as well as on an event, so ordering by it would let a change that happened during an older session outrank the answer that session never gave.
- **A working directory is the session's key**, so it has to be a string: a cwd that is not valid UTF-8 is refused with a message naming the path, because a key that cannot be printed is a session the person could not be shown, and two directories that differ only in bytes no terminal renders would list as one. It also has to be a directory: `canonicalize` succeeds for a regular file, and a session recorded under one is a session no turn can run in. Two spellings of the same directory are one key, because a session started through a symlink is a session in the directory the caller is standing in: `ls` and `resume` compare the strings first and then the resolved paths, so a removed directory still matches the name it was recorded under.
- **A title is the latest name a person gave, else the latest the summarizer generated, else the first line of the first message.** Naming a session is a committed `session.renamed` in the log, not an edit of `meta.json`, because the cache is rebuilt from the log and a name that lived only in the cache would be lost with it. The name is trimmed, must be one line with no control character, and is cut to 60 characters with a trailing ellipsis, the length a title taken from a message is cut to: it is refused only when it is nothing or is not one line. Terminal escape sequences, control characters, and bidirectional formatting characters are left out of the title the index shows, whichever of the three it came from, and of a cached title an earlier build wrote; the log keeps the recorded value. `SessionHandle::rename` commits it through the handle the session hosts, so it works while a turn runs and is refused for a session with no `session.created` yet; `SessionStore::rename` opens a stored session the way a resume does (its lock, a torn tail repaired first) and appends the one record, so a session another process holds is refused with the usual in-use error. A name is not conversation: it does not move `updated_at`, and the tail read that dates a session skips it, so renaming an old session does not make it the one a bare `--resume` picks. A fork copies the records through its cut, so it opens with the name its source had there.
- **A session that begins with a workflow is called by it**, such as `Roadmap Drift Cleanup`, with its first input after a colon when it has one. No generated title replaces that, and a name that a person gives does.
- **A new session is titled by the summarizer (`S458`).** With `session.auto_title` on (the default), the first message of a session that starts from nothing, at depth 0, is sent as one request to the `model.summarizer` role (the default model when unset), with a fixed instruction to answer with a title of at most six words and no tools, and the answer is committed as a `session.renamed` with `generated: true`. It is one provider call and nothing around it: no child session, no transcript, and no record of its own, so nothing about it is stored beyond its result. It starts when the message is committed and runs beside the turn, so it never holds the turn up, and it gives up after 30 seconds. The text sent is the message as it was logged, after redaction, cut to 4000 characters; the reply is tidied (its first line, without surrounding quotes or a closing full stop) and held to the same rules as a name a person gives. It is best effort: a summarizer that is unreachable, slow, answers with nothing, or refuses (finish reason `refusal` or `content_filter`, whose text is not a title) leaves the first line of the first message as the title, and the failure is neither an event nor a warning. It is written once the session's `session.created` is in the log and the session is still open. A resumed or forked session already has a transcript and is never titled again, a child session is never titled, and a generated title never replaces a name a person gave, whichever landed first: `LogSink` remembers that a person named the session (read from the log at the scan), and a rebuilt cache prefers the person's latest name to the generated one. `servo run` titles a new session the same way, and a process that ends before the answer lands leaves no title.
- `servo session ls` puts the id last, after the title: a row is read for what the session is — when it was last used, what it is doing, where it runs, what it was about — and a ULID is a fixed 26 cells of noise ahead of all of that. It stays on the row because the id is what a resume takes, and the end of a line is where a handle nobody reads unprompted belongs. A listing never prints a control character or a bidirectional formatting character from a session:  a title, a cwd or a model that holds one has it spelled `\u{7f}`, and the width a column is padded to is the width of what prints, so an escape cannot misalign the table it is in. `--json` output (`session ls`, `session inspect`, `run`) writes each bidirectional formatting character as its JSON `\uXXXX` escape, which parses to the recorded value.
- **An attached file is a blob a `user.message` cites (`S35`, `S276`).** A person's message can carry PNG, JPEG, GIF, WebP, PDF, WAV, and MP3 files, each at most 32 MiB. The kind is read from the file's first bytes, never its name (a WAV opens `RIFF` and `WAVE`, an MP3 an `ID3` tag or a frame sync), so a PDF called `photo.png` is a PDF and a text file called `scan.pdf` is refused. Each file is checked and written to `blobs/` before anything is committed, and the `user.message` cites it as an `image`, `document`, or `audio` part with the name the person gave, ahead of the text part; a refusal (a file that is empty, too large, of another kind, or of a kind the model's `capabilities.parts` rules out, a session with no blob store, or a store that cannot take it) leaves the log as it was, with no `session.created`, no turn, and no blob of any file in the message. A blob written for a turn that a hook then stopped is left behind, uncited, which costs a file and never a record. Redaction is a text pass: it never reads an attachment, so a secret in a picture, a PDF, or a recording is sent as it is. The transcript and the log hold references only; the bytes ride beside each request in `ModelRequest.media`, which the loop fills from the session's own copy and, where it has none (a message that came through a handle, a resumed session), reads back from the store the first round that cites each blob and checks against its hash then ([providers](providers.md)). A model the config declares not to take a kind (`providers.<name>.capabilities.parts`) is sent a note in its place, `[image shot.png omitted: model <id> does not accept images]`, `[PDF spec.pdf omitted: model <id> does not accept PDFs]`, or `[audio memo.wav omitted: model <id> does not accept audio files]`, with one `attachments` warning for the turn however many rounds it takes; the log keeps the file, so a switch back sends it again, and the request's `messages_blob` holds the note, so its replay needs no file. A context entry counts an attachment as zero bytes (`/context` sizes text), a known limit: its cost is the endpoint's, and it shows in `input_tokens`.
- **A blob reference is a content address or it names nothing.** A blob file's name is sixty-four lowercase hex digits, so a reader checks the shape before it joins the name to `blobs/`: a reference out of a hand-edited record — a traversal, an absolute path, `/dev/zero`, a FIFO — would otherwise point a read outside the session, where it could hang or copy an unbounded file into memory before any hash was ever compared. Session-owned reads open without following symlinks and without blocking (`O_NOFOLLOW | O_NONBLOCK`), require a regular file, and refuse one over 256 MiB before allocating or reading it; the read itself is bounded, so concurrent growth cannot evade the limit. A blob on disk stands for its name only when its bytes hash to that name, so an empty, corrupt, or replaced blob is written again rather than welcomed because its path exists.
- **The inspector prints values the way a listing does.** `servo session inspect request` escapes control characters and bidirectional formatting characters in everything it takes from the record — provider, model, api, turn and request ids, digests — and in the text of a refusal, so a newline in a model id cannot forge a report line and an escape sequence is the reader's to read rather than the terminal's to obey. The verified body is the exception: it is the bytes that were hashed, so it is printed verbatim.
- Session directories are `0700` and the files in them `0600`, so under a shared `SERVO_HOME` one user's prompts, commands and output are not readable by another. The shared store root may already exist, but each new session directory and each of its subdirectories is created exclusively and non-recursively: an existing session directory is refused rather than adopted under a second lock, and a name collision cannot mix two sessions. The session directory and store root are synced when those entries are made. Each `outputs/bash-<n>.txt` spill is created `0600` and with `create_new`, so output that may contain anything is owner-only and an existing path is never reused; the number continues past the highest one already there, so a resumed session keeps counting rather than writing over a file an earlier result points at. A spill is written incrementally under `bash.max_output_bytes`, synced with its directory before the `tool.finished` record that cites it commits, and a write that fails removes its partial file rather than leaving a truncated file a result points at. Session-owned files, including the event log, are opened with `O_NOFOLLOW` so a symlink planted inside a writable session directory cannot redirect host writes to a file outside it. A blob is installed under the same content name by writing a unique temporary file in `blobs/` (`O_EXCL`, owner-only), syncing it, renaming it into place and syncing the directory; concurrent writers of the same bytes each install a complete copy, and a failure removes its own temporary and leaves no partial blob a record could cite.

## Planned session management

None of this is built, and these specs own it:

- [Session library](session-library.md) (`F23`): searching, exporting, archiving, and deleting sessions.
- [Storage](storage.md) (`F135`): the limit on stored sessions, what is trimmed, and keeping a session.
- [Sessions screen](sessions-screen.md) (`F139`): the list, and switching between sessions.

Renaming stays `servo session rename` and `/rename`.

## Event log

- The log has one JSON object per line: `{"seq":N,"ts":"RFC3339","type":"…",…}`. `seq` starts at 1 and increments by one for every committed record; a complete record with a missing, repeated, or skipped `seq` is corrupt, and every reader that decodes the log refuses it rather than folding an ambiguous order. Full schema: [protocols.md](protocols.md#event-schema).
- **Schema compatibility is gated before records are decoded.** `session.created` carries `schema_version` and `servo_version`. Every whole-log reader (`open`, `children_of`, the fork reader, and the budgeting ledger) refuses a version above this build's schema with `NewerLog { schema_version, written_by }`, which names both and tells a CLI user to upgrade Servo, rather than reporting the first unfamiliar record as corrupt; a version below the supported minimum is corrupt. Within the supported schema, an unknown event type is preserved as `EventPayload::Unknown { type, raw }` over its entire payload object; folds ignore it rather than dropping it on the floor, and a fork copies its record verbatim. A listing checks only the header before trusting `meta.json`; a torn tail never produces a schema error.
- **Committed events** are appended one at a time, before they are broadcast, through one log descriptor shared by the session's writers. Streaming deltas are broadcast only, never persisted. An append is not synced by itself: the log and `meta.json` are synced at each turn boundary, before the frontend is told the turn finished, and when the session ends, and a failure to sync there is latched before that notification, so a reported turn cannot be lost to a crash. A single record that is written to a session nobody runs, such as a name or a settled child, is synced at once. Blobs, sidecars and spills are installed atomically and synced before the event that cites them commits. `meta.json` is a cache, replaced atomically without a sync after an event that changes it and synced at those same points. The `dropped` and `reaped` sidecars hold facts not yet in the log, so each is deleted only after the log records it and has been synced; a sync that fails keeps the sidecar. The sync is the Rust standard library's `File::sync_all`, with no setting to change it: on macOS it also flushes the drive's own cache, and on Linux it is `fsync`. Blobs and the folders of a new session use a plain `fsync` on macOS too, which is several milliseconds faster: only a power cut can lose them after it, and the sync of the log at the end of the turn flushes the cache for them as well.
- **Single writer:** an exclusive `flock` on `lock`, which holds the holder's pid while the lock is held. Releasing the lock truncates the pid before unlocking; a crashed holder can leave its pid behind, but the unlocked file names no holder and the next holder overwrites it. A second writer gets `SessionLocked{pid}` and does not touch the log. `SERVO_HOME` and its sessions must be on a local filesystem with reliable `flock`; a network mount that treats the lock as advisory, or shares no lock across clients, does not provide single-writer exclusion. The request inspector reads committed records and blobs without a writer lock: a session another process is running is the one most worth inspecting, and the log is append-only with one record per line, so what is on disk is what was committed — a torn tail is left alone rather than repaired, because repairing it would be a write to a session the reader does not own.
- **Conversation state** is the SDK's pure incremental reducer (`servo_agent_plugin_sdk::Transcript`): `Transcript::apply(&EventPayload) -> Change` runs on every live event, and `Transcript::from_events` replays a log (including unnumbered recovery repairs) through the same `apply`, so the live and resumed transcripts cannot diverge. The core exposes the materialized result through `fold(events) -> SessionSnapshot`; frontends read the same `Transcript` rather than folding events a second time.
- **Request recipe** (`model.request`): `provider` (the endpoint name), `api` (the implementation that encoded it), `encoder_version`, `model` (the wire model id), `message_count`, `message_ids_hash`, `context_policy`, `context_edits`, `messages_blob`, `tools_blob`, `params`, `reasoning_effort`, `cache_markers`, `cache_ttl`, `shared_prompt`, `cache_key`, `max_output_tokens`, `thinking_digest`, `dialect`, `system_prompt_sha256`, `body_sha256`, and `body_len`. The recipe describes the request that was sent, not the one the turn meant to send: a `ModelRequest` hook that rewrote the prompt, the messages, the tools, the params, or the reasoning effort is what `system_prompt_sha256`, `messages_blob`, `tools_blob`, `params`, and `reasoning_effort` record. `tools_blob` is on every request, and `messages_blob` only where the log alone does not give the messages. `message_count`, `message_ids_hash`, `context_policy`, and `context_edits` describe the transcript the round was built from whatever a hook did to the request; schema v1-v3 stored the full `message_ids` list instead.
- **Replay** (`servo session inspect request <session> <seq>`): the body is never stored, so the request is rebuilt from the record and encoded again. The prompt is read from the blob `system_prompt_sha256` names — content-addressed, so a hook-rewritten prompt is the blob the record cites rather than `session.created`'s — the messages are the fold of the events before the request, with the changes `messages_blob` holds made to it when the record cites one (an older blob holds the whole list and is used as it is), checked against `message_count` and `message_ids_hash` (or the full `message_ids` list an older record carries), with the recorded built-in `context_policy` recomputed from that snapshot and `context_edits` checked against the log, the bytes behind each attachment those messages cite are read from `blobs/` by hash (a blob that is missing, not an address, or no longer hashing to its name is refused as the `attachment` field), the tool list is the list `tools_blob` holds, which every request cites (an older record that cites none had the `bash` schema of its time, which core keeps), `params` is the record's, `reasoning_effort` is the record's when present, and `cache_markers`, `cache_ttl`, `shared_prompt`, `cache_key`, `max_output_tokens`, and `dialect` are the record's when present (all rebuilt into the request and encoded again under the recorded `encoder_version`). The recorded count and hash name every message the log held when the request was built and none it did not, so a count, hash, or policy view that disagrees with the log is refused rather than guessed at. Auth headers are transport and never part of the bytes, so nothing about a credential is needed or checked.
  - **An unverified body is never shown.** The replay either reproduces the recorded `body_sha256` and `body_len` or it is an error naming which check failed: no event at that `seq`, an event that is not a `model.request` (named by its type), an `api` other than the built-in `chat_completions`, `messages`, `responses`, `generate_content`, and `interactions` (replay does not load plugin providers), an `encoder_version` this build has no frozen encoder for (the recorded version and the versions it supports are named), a blob the record cites that is missing, does not hash to its own name, or does not hold the list or text its field recorded (the field named in each case), a transcript the log no longer holds, or bytes whose fingerprint or length differs from the record (both fingerprints and both lengths named). The command prints the body only when the check passed, and exits 2 with no body when it did not.
  - **A rewritten list is recorded, or it cannot be replayed.** The loop stores the post-hook `tools`, or what differs between the messages sent and the ones the log gives, as a blob and cites it, the way it stores a rewritten prompt. The changes hold no count of the conversation, so the same change in later requests is one blob. A change that does not fit the log is refused. A store that cannot take one fails the round rather than citing bytes that were never written. A session with no blob store — an in-process test session — keeps no copy and cites none, so a replay of a request such a session sent rebuilt from the transcript reports the fingerprint mismatch rather than a verified body.
  - **The one input the recipe does not carry** is the endpoint's `extra_body`, which the encoder merges into every request body: an endpoint that sets it encodes to bytes no replay can reproduce from the record, and that shows up as the fingerprint mismatch rather than as a verified body. `params` wins over `extra_body` for the same key, so a request that set a key in `params` replays that key exactly. Canonical `reasoning_effort` likewise overrides `extra_body`/`params` for that key, and when absent the encoder removes any configured `reasoning_effort`, so a request either way replays exactly. Every encoder version a release wrote has a frozen encoder (`chat_completions` versions 3, 4, and 6 onwards, and every version of each other built-in API), which reproduces the bytes and refusals that version wrote; an unsupported version is refused rather than encoded with today's rules. In `chat_completions`, version 6 refuses a request that asks for more than one choice (`n` above 1) and writes a tool result's text parts as one flattened string while ignoring its `is_error` flag, since Chat Completions has no field for either. Version 7 sends what agents answered (`agent.report`) in the `user` role; earlier versions refuse such a message.
- **Response:** schema v4 records the parsed reply inline on `model.response` (`blocks`, `reasoning_details` and `reasoning_field` when present, `finish_reason`, and `usage`) and carries `reply_sha256`, the SHA-256 of the canonical parsed-reply JSON, instead of writing the same reply a second time as a blob. Schema v1 through v3 wrote the parsed reply to the blob store and the event cited it as `reply_blob` (schema v1 and v2 called the key `raw_blob`, which still reads); a reply that could not be stored then ended the turn with an error rather than leaving a reference nothing resolves. The parsed-reply shape is ordered `blocks` (text, reasoning with any provider `opaque` metadata, and tool calls), `reasoning_details` and `reasoning_field` when the reply had them, effective `finish_reason`, and `usage` including `reasoning_tokens` when the provider reported the split. An older blob that serialized `text`, `reasoning`, and `tool_calls` instead of `blocks` is still read and canonicalized to reasoning, text, and tool-call blocks in that order. Neither the inline reply, the hash, nor the old blob means provider wire bytes or SSE frames were kept.
- **Message inspection** (`/inspect`, `SessionHandle::inspect`): the committed events are listed as messages, and the line behind each record is read from `events.jsonl` verbatim (`raw_records`), without the writer lock and through the same no-follow open the store reads its own files with. A line with no newline is a write cut off mid-record and was never committed, so it is not returned and is not damage. A complete line that is not a record is damage and is named by its line number: text that is not a JSON object, not UTF-8, with no `seq`, or repeating a `seq` an earlier line had (the first is kept, as a fold reads it). The store's own reader refuses such a log at open, so it can only have been damaged while the session ran; `inspect` says so in `unread` (`line 12 of the log is not a record, so a record may be missing or misread`, naming the first five) and still returns the lines it could read. A log that is not there is an error and not an empty log, because the caller already holds committed events. A seq the log does not hold is reported missing, not drawn empty. The read is of the whole file each time. A fanout is told where its log is once, by the session that owns it, so a surface can read the lines behind the events it was sent.
- **Response inspection** (`servo session inspect response <session> <seq> [--json]`): read the committed `model.response` without the writer lock. A schema v4 record carries `reply_sha256`: rebuild the canonical parsed reply from the event's inline blocks, `reasoning_details`, `reasoning_field`, finish reason, and usage, hash it, and require the recorded hash; no blob is read or cited. An older record carries `reply_blob`: require a `sha256:` blob reference with 64 lowercase hex characters before touching the filesystem, read the blob, verify its SHA-256 and parsed-reply shape, and reconcile blocks (and their text, reasoning, and tool calls), `reasoning_details`, `reasoning_field`, finish reason, and usage against the event; an older blob without reasoning is accepted only when the event records no reasoning, and a missing finish is accepted only when the event normalized an interrupted reply to `stop`. Every refusal — no event at that `seq`, a different event type, an invalid reference, a missing or altered or malformed blob, a missing payload hash, a hash mismatch, or a field mismatch — names the check that failed with no response printed, and `--json` prints the report only after verification succeeds. The report states parsed-reply fidelity, that raw wire bytes are not stored, the verified reply reference (the blob ref for old records, or the derived `sha256:` reply address for new ones) and length, the ordered blocks, and the recorded content and accounting including `usage.reasoning_tokens` when reported.

## Resume and recovery

1. Take the lock, and nothing else. The lock alone gives the directory, it is held until step 3 finishes, and nothing else about the session is read here: an index that is missing and a log that is corrupt are both failures a resume reports, and reporting either one before step 2 would leave the command the killed process started running beside the next session. A resume by explicit id therefore reaches step 2 without having read a byte, and a missing `meta.json` no longer has a fallback to reading the log because that read is what step 3 is for. Step 2 locks each session below this one the same way, without waiting.
2. Reconcile `run/`: a command the previous process started may still be running, because a `kill -9` skips the group kill that every other exit path does on the way out. Each record names a process group; if the group still has a live member and the member leading it is still the one the record wrote, it is stopped, and `Stopped` is reported only once the group's membership is confirmed empty. It is stopped before anything else happens, because the turn is over and the commands this run is about to issue would otherwise race it ([ADR-0008](../adr/0008-reconcile-an-orphaned-command.md)). A group with live members but no recorded leader, a group whose leader's start time does not match the record, a group whose signal cannot be delivered, and a process table `ps` cannot read within its second are each reported `Unverified` and left running rather than claimed stopped, so a record that can never be signalled expires and is dropped like any other one with no verdict. A record that cannot be settled is kept for a later attempt, until it is a day old, at which point it is dropped and reported `Unverified` with a reason saying it was discarded unverified, rather than warned about on every resume. A record written by a different executor — a resume under another `sandbox.mode` — has the same format and names the same process group, so it is reaped too rather than discarded unread; the executor id is diagnostic, not a reason to leave a command running. The record is deleted by the call that wrote it, so an empty `run/` is the normal state. Reconciliation runs as soon as the session is locked, before the index or the log is read, before the config is loaded, before the task is read, before the system prompt is stored, and before provider credentials are checked, because every one of those can fail and a run that dies there must not leave the previous command running unattended. The task comes after this pass rather than before it because a `-` task waits for stdin to reach its end, which takes as long as whatever is writing to it, and because a task that is empty or cannot be read ends the run: read early, it would hold the previous command's settling for the whole wait and then return without settling it at all. It needs nothing the config supplies: the records are under the session's own directory, and the shell it settles them with is built from the stored session alone, so a config that does not load cannot come first. The [terminal](surfaces.md#terminal-opening) reads the user's own config before this pass, to draw, and runs it in `SessionControl::startup()`, before the project's. When that first read fails, or the person leaves before the pass has run, it still runs before `servo` exits. That shell uses the local process-group executor regardless of the configured `sandbox.mode`: every record uses the same format and names the same process group, so any `ProcessExecutor` reaps it, and reconciliation needs nothing the config supplies. Those waits block, so a caller driving sessions rather than waiting on one runs the pass on the blocking pool: held in place it would stall every other session a current-thread runtime is driving, and the watcher that turns a termination signal into a cancel would never get a turn. A record the executor could not read or parse is one warning line, not a silent skip: a command that may still be running is the thing the person can act on, and the record is kept rather than deleted because an unreadable record still names it. `Shell::reconcile_with` hands each verdict to its caller as the executor reaches it and returns both the verdicts it reached and the records it could not settle (`reconcile` is the same pass with a sink that drops them), and the pass returns each record it could not settle rather than printing it: the frontend that asked owns the screen, so `servo run` prints one `warning: <record>: <error>` line per record, and a surface puts it wherever a line of that kind belongs without wrecking its layout. A record left unsettled, and equally a `reaped` file this run could not read, is a command that may still be running and cannot be attributed to a turn, so step 5 says the outcome is unknown rather than claiming the stopped verdict another record produced. The warning names the file to inspect; a record that does not parse is one of them, because nothing in it names a group the executor is responsible for, so it is dropped and said once rather than reported as a group that ended. The verdicts themselves, each with the file name of the record that settled it, are written to `reaped` in the session directory (temp file plus rename, `0600`) as each one is reached, before the next record is touched, for the same reason `dropped` exists: the executor deletes the record it settled, so a run that dies before step 7 commits them would otherwise lose them for good, and a pass cut short keeps everything already settled. A verdict that cannot be written stops the pass where it is rather than letting it settle records into nothing: the records not yet reached are left on disk for a later resume, the frontend is handed one message saying so, and step 5 then reports the outcome as unknown. One window remains: a run that dies between the executor's deletion of a record and the write of its verdict loses that one verdict, which only storage inside the executor could close. The next resume reads that file and applies what it holds together with what its own reconciliation found: a verdict is kept against the file name of the record that settled it, so a later run settles that same record rather than forming a second opinion about it, and a fresh verdict for that record replaces the pending one whatever process it names, while a verdict whose record is unnamed falls back to the process number. The file is removed only after the interrupted results and the `command.reaped` records are appended. A `reaped` file that exists but cannot be read or parsed is one warning line handed to the frontend with the others — the pass itself prints nothing — and is left exactly as it is — it may hold the only account of a group that is still running — so nothing is written over it and it is not removed; a missing file is simply no outcomes. The process table comes from `/proc` on Linux, where small containers have no `ps`, and from `ps` elsewhere.

   The same pass then walks the sessions below this one, because a command that started a child leaves the child's own commands running in a `run/` of its own that nothing above it reads ([ADR-0027](../adr/0027-settle-descendants-on-resume.md)). `SessionStore::children_of` reads a session's log without its lock, skipping a line that does not parse, and keeps each `child.spawned` of `kind: child` (a fork is an independent session and is left alone). The walk is depth first, visits a session once, and goes no deeper than 255 levels. Each session is locked without waiting, its `run/` is reconciled exactly as above with the verdicts stored in *its own* `reaped` file, and its log is scanned to learn whether its last turn was left open. A session another process holds is left to that process, said so, and counted as unsettled, with nothing below it touched; a directory that is gone is skipped; a log with no `session.created` ran nothing and is skipped with its directory kept. A session that could not be opened, a log that will not scan (the groups it left are still stopped and reported, its `reaped` file is kept, its log is left untouched), a log that cannot name its children, and a tree deeper than 255 levels are each one line and each count as unsettled. A session whose log was read stays locked until the closing pass that follows step 8 has closed it; step 7 only records what it left. The cost is one more read of every descendant's whole log; a marker under `run/` is the upgrade path.

   Background job guards under `jobs/run/` are settled in the same resume pass, for the resumed session and for every descendant the walk reaches ([ADR-0036](../adr/0036-session-owned-background-jobs.md)). A guard whose process group is confirmed stopped or gone is deleted and the live job record becomes `killed`; an unverified or failed reap keeps its guard and its record reports `unverified` with the reason rather than claiming the job ended, and a warning event names it so `job list` and the log agree. A guard from a disabled jobs plugin is still settled because the host, not the plugin, owns guards and processes. A real session end — not a reload — fires plugin `SessionEnd` hooks (the jobs plugin stops its jobs but retains the records) and then unconditionally stops every remaining live or unverified background job and re-reconciles unknown guards, even when the jobs plugin is disabled, removed by a reload, or its hook timed out. A child is closed the same way, and a fork copies neither `jobs/` nor `plugins/`.
3. Read `meta.json`, and scan `events.jsonl`. The index is read here and not before, because step 2 does not need it; a directory whose index is missing or names another session is rebuilt from the log, and one whose log holds no `session.created` is not a session at all, so the resume fails here with nothing left to reconcile. An incomplete final record (no trailing newline) is torn: truncate the file to the last good offset and record the dropped byte count. A complete record that fails to parse is corruption, not a torn tail: the open fails and the log is left untouched rather than truncated. The truncation offset, the length of the torn tail, and the new running total are written to `dropped` in the session directory (temp file plus rename) before the `set_len`, not after it, because the truncation destroys the only evidence of how long the tail was: a crash between the two would otherwise leave a log that lost bytes and a sidecar that never said how many. The recorded offset and length are what make a retried scan idempotent — a record naming the tail this scan found has already counted it, so it is not counted again, and a record holding a single bare number predates the offset and counts for no tail. Once the truncation succeeds the offset and length are cleared and only the total is kept, because the bytes they named are gone: the identity is written for the truncation it describes, never left behind as a claim about a tail a later scan might find. The sidecar survives so the loss outlives this process: an open that truncates nothing still reports what the sidecar holds, and the sidecar is removed only after the `session.resumed` record that carries the count is appended and synced. Because this runs after step 2, a log this process cannot read costs the resume its history, not the command the killed process left running.
4. Fold the events. The session takes its context reading from them too: the input tokens of the last reply that reported any, unless a `context.edit`, a `model.changed`, or a `session.resumed` naming another model or provider (this resume's included) came after it. Automatic compaction and the context meter can therefore act on the first turn after a resume.
5. Close every request that nobody answered and every plugin command that did not finish, wherever in the log it is, ahead of any result: a question and a form of an MCP server as cancelled, an approval, a permission, and a grant as denied. `core/src/unsettled.rs` is the one list of them, which a fork and a surface that joins go by too. The result of a call that was waiting says the request was never answered, so nothing was run again. Then, if the last turn has no `turn.finished`:
   - append `tool.finished{interrupted}` for each started-but-unfinished call
   - append synthetic results for each unexecuted tool call
   - append `turn.finished{reason:"interrupted"}`

   A command a person ran is outside every turn, so it is repaired whatever state the last turn was in, after the turn's own repair: each `shell.started` with no `shell.finished` gets one marked `interrupted`, with the same note a `bash` call gets from step 2's verdict (the newest command's, since a verdict names no command), and a `msg_id` above every id the log holds. A request the command was waiting on and a plugin command it was hosting are closed before it, like all others, and its result says that it was not rerun ([ADR-0030](../adr/0030-person-run-shell-commands.md), [ADR-0035](../adr/0035-owner-questions.md)).

   Step 2 answers the one question this repair cannot: what became of the command. When it stopped a group, left one alone, or found one already gone, the result of the call the log says was running — the last `tool.started` with no `tool.finished` after it, and the first unanswered occurrence of that id when a reply announced it more than once — says so in its `output_inline` instead of claiming nothing happened. When no verdict is available at all, the same result says its outcome is unknown and that the command should be checked rather than run again, because the record is deleted as the last thing a finished call does and a `kill -9` before that deletion leaves a started call nobody can settle. A verdict always wins over that note. A call that never started keeps an empty result, and the note survives the renderer: an interrupted result keeps whatever output it had, so `interrupted by user` no longer drops the sentence explaining it. When more than one record survives, the records cannot be told apart by turn, so the weakest verdict is used and a stopped group is never claimed beside an unverified one ([ADR-0009](../adr/0009-record-a-reaped-command-in-the-log.md)). A record step 2 could not settle produces no verdict at all and is likewise unattributable, so it is ranked before every verdict: it leaves the outcome unknown while it might still be running.

   A call is told about the sessions below only when it was hosting a command, meaning a `command.invoked` with its call id and no `command.finished` in the log as it was written (a `command.finished` the turn's repair adds does not make it stop having been hosting), because nothing else can be waiting on a child. Then its result names the direct children that left anything and says whether their work was stopped, could not be confirmed stopped, or only had its turn closed, reading as the weakest of those and of the call's own verdict; its own `Ended` and no-verdict readings say nothing of the work below the shim and are set aside. A pending approval keeps its own note, and every other call reads as before ([ADR-0027](../adr/0027-settle-descendants-on-resume.md)).
6. Rebuild the system prompt (A5), write it as a blob, choose between it and the [prompt the session has](agent-loop.md#a-prompt-that-changes), and append `session.resumed{recovered_events, dropped_bytes, system_prompt_sha256, system_prompt_blob}` with the one the session goes on with, plus `system_prompt_layout` when no earlier record has it, `model` and `provider` when this run serves the session with a different model than the log recorded (`run --resume -m …`), and `reasoning_effort` when this run's `--effort`/`--thinking` differs from the stored override or from the level remembered for the provider and model it runs. Without the flags, a resume keeps the model and reasoning override the last run recorded; when `-m` moves it to another model, the target model's remembered effort applies when declared, and otherwise its configured default (or no control).
7. Append `command.reaped{pid, outcome, reason?}` for each group step 2 stopped or could not confirm stopped; these are the session's own groups, so `session_id` is left out. Then one `command.reaped` per `Stopped` or `Unverified` group of every session below, at any depth and depth first, with `session_id` naming the session the group belonged to. Nothing is appended for a group that had already ended, and nothing is appended when there was no record. The frontend renders the line the person sees from these events, so the log and stderr cannot disagree.
8. Rebuild `bin/` and the socket. This happens while the session is built, before `Session::resume` commits steps 5 to 7 (`assemble::build` starts the dispatcher, then resumes); nothing drives the session until `build` has returned, which is after step 7, so the order cannot be observed.

Then each session below is closed, ancestor first, and only once the resumed session's own log has taken steps 5 to 7: its open turn is repaired by the rule of step 5 (its note computed from what is below it), its own groups are recorded with no `session_id`, its `reaped` file is forgotten only when this run could read that file and the commit was clean, and its lock is released. It is repaired, not resumed, so it gets no `session.resumed`, and the count of its torn tail waits for a real resume of that session. A level whose commit failed keeps its turn open and its file and nothing below it is touched; a resumed session whose own log failed leaves every session below it for the next resume. So a kill or a failure anywhere repeats a line on the next resume and never loses one, and a second resume of the same tree reports nothing new, except an `Unverified` record still inside its day.

With `--effort`/`--thinking`, the flag overrides the stored reasoning effort when the resolved model supports it; `servo run` refuses an unsupported flag before the session is built. Without a flag, a resume takes the effort remembered for the provider/model it runs when the model declares it, and otherwise applies its configured default (or no control). That holds on the same model too, so a process that died between `model.changed` and `reasoning.changed` does not carry the previous model's level across. A recorded override the current model does not support is cleared by a following `reasoning.changed` (absent field), so the current model's configured default (or no control) applies. Each explicit level is remembered per provider/model and reconstructed on resume from `session.created`, `session.resumed`, `model.changed`, and `reasoning.changed`; clearing the override forgets that model's level. A mid-session model switch restores the target model's remembered level when it declares the level, drops a remembered level the target no longer declares (recording the removal with `reasoning.changed`), and otherwise falls back to the target model's configured default (or no control), committing `reasoning.changed` after `model.changed` whenever the effective override changes. A child resolves its own model profile and default and never inherits a parent's effort. An effort change applies between turns only, never during one.

The prompt blob goes out before the first request of the run, so the hash the log points at always resolves. A prompt that cannot be stored fails the run before the first event is committed: a record must never reference a blob that was not written. Prompt and model are the session that was stored, not the configuration: only an explicit `-m` moves them. The model that decides the endpoint is taken from the index after step 3 has rebuilt it from the log, so an index write that was dropped cannot point a resume at an endpoint the log says the session has left; a fresh session has no log to rebuild it from, so there the configured model decides.

Tool-call/result pairing invariant: after step 5, every assistant `tool_call` id has exactly one tool result. Providers reject requests otherwise. Results are matched by id and occurrence, in order, because a provider may reuse an id inside one turn. Recovery tests exercise this invariant; broader property coverage is tracked on the roadmap.

## Messages that wait

A message that has to wait is in the log from the moment its sender is told that it was taken
([`message.queued`](protocols.md#event-schema)), and what becomes of it is there too. `core/src/queue.rs` keeps the
list and writes the records.

- **The provider's key is known before the record is written.** Redaction keeps a key out of the log only when
  it knows the key, so the message first waits for [`Provider::prepare`](providers.md), as a turn does. The
  session goes on with everything else meanwhile, and messages that wait together keep their order.
  An interrupt gives them back: each sender gets an error, and nothing is in the log. When the key is missing
  or refused, they are recorded, and their turns fail with the reason without asking for it again. A message
  sent after that asks again.
- **What still waited when a session ended is unsent.** Reading the log finds each `message.queued`
  that no `user.message`, no `outside.message`, and no `message.withdrawn` names. `resume` lists them apart from the queue, in
  the order they would have been read, and starts none. They are in `Moment.unsent` and in
  `queue.changed`, and `SessionRef::standing()` does not count them as queued.
- **What the owner sees waiting has the same order in the log, at any moment.** What is steered into a turn
  comes before that turn's `turn.finished`, because its inbox shuts first, and waits ahead of the queue. A
  message sent to the front after that record goes ahead of what the turn left unread. A message whose own
  turn is starting is no longer among them. After a crash at that moment it waits behind what was steered into
  that turn or sent to the front since.
- **A person decides about each one.** `take_queued` gives it back with its files, `drop_queued` drops it, and
  `send_unsent` sends it, behind the running turn if there is one. All three name it by its ID, and
  `take_queued` and `drop_queued` work on a queued message as well. A message whose file can no longer be
  read stays unsent and can still be dropped. One that [came from somewhere else](detached-sessions.md#sending-from-a-script)
  can be sent and dropped, and not taken back. Its text is the redacted text of the log, and what it
  [names](#names-in-a-message) comes back as ranges of that text.
- **Interrupting is a decision, and ending is not.** A turn that the owner interrupts before its message is
  recorded, while the session starts, the provider's key is fetched, or its hooks run, withdraws the message.
  A session that ends at that moment leaves it unsent.
- **An [ephemeral fork](#ephemeral-forks) has none.** They belong to the session it was made from.

## Names in a message

A person can name a file (`@src/main.rs`) or a skill (`/okf`) in the words of a message. The session
reads both, so a surface in another process sends the same as one in the session's own.
`core/src/names.rs` has the code.

- **Whoever sends the message says where the names are**, as byte ranges of its text (`Input::expand`). The
  session looks for no others. An `@` in pasted text names nothing, and only the surface knows what was
  pasted. A message from a program names nothing either, so `servo run` reads no file for the words of its
  task.
- **A range is checked before the message is taken.** One that is out of bounds, splits a character, overlaps
  another, holds no name, or names a skill the session does not have refuses the message. Ranges read back
  from a log are checked again, and one that no longer fits is left out.
- **What is named is read when the turn that carries the message starts**, not when it is sent. A message that waits
  is in the log as it was typed, with its ranges, so one that was not sent can be edited. A file that changed in
  between is read as it is then, and one that is gone is reported as missing. Nothing is read before the
  provider's key is known, because what is read goes to the log and redaction has to know the key first.
- **`user.message` holds the text with what was read**: the message as typed, then
  `\n\n<file path="rel/path">\nBODY\n</file>` for each file in the order it was first named, once each. Any `<file` or
  `</file` in a body, in any letter case and whatever follows it, is written `<\file` and `<\/file`, so a file cannot
  close or forge its own block. A message that names skills is what each skill's command sends, in the order they
  were first named, then `ARGUMENTS:` and the message with its files. All of it is one string, so it is redacted
  as any message is, and hooks see it whole. `servo_agent_plugin_sdk` has both ways, `mention_block` and
  `split_mentions`, because stored logs depend on the spelling.
- **A file has to be inside the session's folder** once links are followed, outside the
  [sandbox's protected paths](executors.md#macos-containment), and a regular file of UTF-8 text with no NUL in its
  first 8 KiB. It can have 256 KiB, and all files of one message together 1 MiB. A name that holds a `"`, a `<`,
  a `>`, or a line break is refused, because the block could not carry it. Of `.,;:!?)]}'"` after a path, what the
  path does not have is taken for the sentence's.
- **What is checked is what is read.** The file is opened once, from the root one folder at a time and through no
  link (`O_NOFOLLOW`), without waiting on a pipe (`O_NONBLOCK`). Its type and size are asked of what was opened,
  and afterwards the path must still lead to the same file inside the folder. Otherwise a process that can write in
  the folder could swap the file for a link to a credential in between.
- **A file that cannot be read does not stop the message.** It is sent as typed, and one `session.warning`
  (`mention_unread`) after it says which names were left as they are and why. It is in the log, so it reaches whoever
  sent the message over a connection, also after the message waited, and shows again when the session is
  opened. The model is not told.
- **A skill that cannot be loaded does stop it**, since the message would ask for something else without it. The
  message is withdrawn as `refused`, a `session.warning` (`skill_not_loaded`) says why, and the turn ends as
  `stopped` before the model is asked. In a turn that is running, only the steered message is left out. The skill's command runs
  with nothing to draw on: one that asks something or opens a session is told no.
- **The first message of a session that [moves to a worktree](surfaces.md) for it is read where it was typed**, with
  the commands and the protected paths of that session. The new checkout has neither untracked files nor changes that were not
  committed. This holds while the session is open. When it is opened again before that message was
  read, the worktree is the only folder there is.
- **`SessionOps::complete` finishes the name of a file** from an index of the folder. There is one for each
  session, however many surfaces ask. The first question starts reading, one that comes 5 seconds or more after the last
  reading starts it again, and no answer waits for it. A file the sandbox protects is not offered.

- **`#<number>` names an issue or PR** of the project's GitHub repository, marked and read as a
  file is ([GitHub references](github.md)). Its `<github-reference>` block comes after the file blocks. Every block
  body writes every reserved block tag (`file`, `skill`, `shell`, `github-reference`, opening and closing, in any
  letter case) with a backslash after the `<`, so no body can forge a block of another kind.

## Forks

A fork is a new session copied from a stored one at a finished turn (`F7`). It works in a
[git worktree of its own](fork-worktrees.md), or in its source's folder. It is
an ordinary session with its own directory,
log, and lock, and nothing about it is special-cased by a listing, a resume, or
recovery, except that a resume reads as its children only the `child.spawned` records
the fork wrote itself. `SessionStore::fork_placed(source, turn, place)` makes one, and asks
`place` for its folder once nothing about the source can refuse it. `servo session fork`,
`--fork`, and `Sessions::fork` all go through `forks::fork` in the CLI, which makes the
worktree there, after the source prefix is resolved the way a resume resolves one.

- **The cut.** Turns are counted from 1 by `turn.started`, because a turn id is
  minted from the counter message and request ids share and so is not a turn
  number. With no turn named, the latest turn that has a `turn.finished` is the
  branch point. Any finished turn is one, whatever its reason: a resume treats an
  interrupted or failed turn as settled, so its transcript is as consistent as a
  completed one's. The fork keeps the source's records through that turn's
  `turn.finished` and everything committed after it until the next turn is asked
  for (a `user.message` or a `turn.started`), because a `/model`, an `/effort`, a
  context edit, or a resume between turns is how the session stood before the next
  question, and it is the next question a fork replaces. Forking the latest turn
  of an idle session therefore copies the whole log, and forking a session that is
  running copies up to the question it is answering.
- **A copy, not a reference.** The fork's log opens with the source's
  `session.created`, renamed to the fork's id and given `forked_from` {`session_id`,
  `turn`, `seq`, `workspace`} and this build's `schema_version`; every other kept record is copied as it was, `seq` and `ts`
  included, byte-for-byte from the source log, so key order, whitespace, and
  fields this build does not model all survive, the log stays gap-free and in
  time order, and `created_at` is when the conversation began. The only
  rewrites are the copied `session.created` and `tool.finished.output_path` (and
  `shell.finished.output_path`): a path into the source's `outputs/` names the
  fork's copy instead. Every blob a kept
  record cites (including each file a kept `user.message` or `message.queued` attached, which only they cite; a file a hook adds to a request lives in the `messages_blob` that request cites, which is copied and not opened, so the fork would not hold it), the blob each kept `model.request` names by `system_prompt_sha256`
  (a hook can have replaced the prompt the session opened with), and every saved
  output a kept record names is copied into the fork,
  owner-only and never over an existing file, so `$SESSION/outputs/bash-<n>.txt` in a
  copied result reads the fork's own file and a replay of a copied request verifies.
  `run/`, `dropped`, `reaped`, `jobs/`, `plugins/`, and `bin/` are not copied: the fork has run
  nothing, its background jobs are its source's, a plugin's state describes the session it was
  made in (a fork starts with no restore points of the `checkpoints` plugin, for one), and a
  resume rebuilds `bin/`.
  Question history is copied as records, and every request the copied prefix left
  pending, a grant and a permission included, is closed in the fork's log after the
  copied records, so a fork never reopens one its source was still waiting on;
  the source is left untouched ([ADR-0035](../adr/0035-owner-questions.md)). A
  [message that waited](#messages-that-wait) at the cut gets a
  `message.withdrawn{why: "dropped"}` there for the same reason, also when its source
  has read it since: the fork has neither it nor its turn.
  Copied `child.spawned` records stay as history: a child still resumes through its
  own `parent_id`, which names the source, and a resume of the fork does not settle
  it ([ADR-0027](../adr/0027-settle-descendants-on-resume.md)), because only the
  records after the fork's `forked_from.seq` are children the fork started. The fork
  needs nothing from the source once it is written, so it outlives a deleted source.
- **The source is never written.** It is read the way the inspector reads it,
  without its lock, so a session another process is running can be forked and a
  torn tail is left where it is. The fork takes its own lock while it is written,
  and the order is what makes it safe: each copy is synced and so are the `blobs/` and
  `outputs/` entries, then `meta.json` is written, then the log is written to a file
  beside `events.jsonl`, synced, and renamed into place, then the directory and the
  store are synced. A crash, or a failure at any step before the rename, leaves no log
  (a directory no listing shows and a discard takes back) and never a log that cites
  a file that is not on disk; a failed index write cannot leave a stored fork that was
  never reported. A log cut short would be read as a torn tail and repaired into a
  shorter fork without anyone being told, which is why it is renamed whole.
  `meta.json` is rebuilt from that log.
- **Refusals** are decided before the fork's directory is made, and each names the
  source: a session with no finished turn; a turn the log does not have (naming how
  many it holds); a turn that has not finished, which is the one running or the one
  a killed process left for a resume to settle; a session another session started
  (`parent_id` or a `depth` above 0), because a child runs on the command grant its
  spawn recorded and a fork, being nobody's child, would run on whatever its config
  loads; and a blob or saved output a kept record cites that is missing or is not a
  plain file; and a kept result that names its saved output by the whole path into
  the source's directory, which is how a log written before results said
  `$SESSION` names it: the fork would copy the file and the model would still be
  told to read the source's, and the words cannot be rewritten without changing
  the request they were sent in, whose recorded `body_sha256` covers them, so such
  a session can be resumed and not forked. A missing session, an ambiguous prefix, a log with no
  `session.created`, a complete record that does not parse, and a blob reference
  that is not a content address are the store's ordinary errors. A copy that fails
  after the directory is made takes the directory with it.
- **Lineage** is `forked_from` on the fork's `session.created` and in its `meta.json`,
  where a rebuild of the cache finds it the way it finds `parent_id`. A listing marks
  the fork `(forked)` after its title and leaves where it came from to `forked_from`
  in `--json`. The record is shown to a person, and otherwise only names the conversation to [a provider that
  asks](provider-setup.md#defaults-by-provider): a fork has no `parent_id` and a `depth` of 0, and
  a resume reads only the fork's own log.

## Ephemeral forks

An ephemeral fork is a session that exists only in memory, made for one question
that leaves only [its token counts](usage-records.md#side-questions-and-titles) behind (`F55`, [ADR-0032](../adr/0032-btw-plugin-and-ephemeral-forks.md)).
`SessionHandle::ephemeral_fork` makes one; `/btw` is its caller. It is not a
[fork](#forks): it has no directory, no log, no lock, and no listing, and nothing
about it is stored, resumed, or recovered.

- **The cut is the last settled point.** The fork is built from the events the
  session's fanout has kept, cut where every announced call has its result
  (`fork::settled`, which counts a `tool.vetoed` as an answer, matches calls to
  results by occurrence so a reused call id works, and leaves out the call still
  running and the reply that announced it). It works while a turn runs: an open
  turn is closed in the fork's memory only. A cut with no message, that is no
  `user.message` and no finished command a person ran (`shell.finished`, which folds
  to one), is refused ("there is nothing to fork yet: send it as a message
  instead"), and nothing is created. A session that has closed refuses too ("is no
  longer running"), though a frontend may still hold its handle.
- **The session publishes what a fork needs.** While a turn runs the actor serves
  only calls that need nothing from the session, so the session writes its settings
  (without its store, hooks, dispatcher, or providers), prompt, provider, context
  policy, redaction boundary, and whether its tools are disabled into a cell its
  handle reads, at start, resume, `set_model`, `set_reasoning`, `reload`,
  `set_context_policy`, `set_redaction`, and `disable_tools`. A fork made at the
  instant of a switch can pair a fresh log with a seed that is microseconds stale;
  both only change between turns.
- **The request is the session's next request plus one message.** The fork is
  built with `Session::resume` over the cut events, with the session's prompt,
  provider, model, parameters, effort, cache mode, context policy, and redaction,
  so its first request carries the same system prompt, the same tool schema, and the
  same earlier messages, and the provider's cached prefix covers the conversation.
  `Session::refuse_tools` keeps the schema on the wire but answers every call with
  "tools are disabled in this session; reply in text", so nothing runs and the
  model then answers in text. A session whose own tools are disabled forks with an
  empty schema. The shell is an inert executor, and a fork hosts no commands:
  `spawn` is refused ("an aside cannot start a child").
- **Nothing reaches the session.** The fork has its own fanout over sinks that keep
  nothing, so no log, telemetry, local log, or subscriber of the session sees it.
  It has no hooks and no summarizer title, and `set_model` is refused. Its blobs go
  through an overlay: a read of a blob the session holds falls through to the
  session's store, and a write stays in memory. The session's store is held weakly,
  so a fork, or a handle a frontend keeps after the session closed, never holds the
  session's directory open; once the session is gone a fork of it is refused ("the
  session is no longer running") and a fork that outlives it cannot read the
  session's blobs.
- **Its events are the whole conversation.** The fork's fanout starts from the cut
  events, as a resumed session's does, so its snapshot is the conversation plus the
  side exchange. The fork keeps the session's `depth` and `parent_id` and has an id
  nothing stores, which its copy of `session.created` carries, so whatever reads the
  fork back reads that id.
- **It ends when the last handle drops.** That cancels an answer in flight, so a
  caller that holds the only handle inside a future abandons the question by
  dropping the future. `ask` returns the last assistant text of the turn, as on any
  session: `Ok("")` for a reply with no text, the text so far for a reply cut at the
  output limit (the `truncated` warning is committed and live-only, so subscribe
  before asking to see it), and `Err` for a failed turn even after partial text.
- **Known ceiling: no round cap.** A model that answers every refusal with another
  call is refused again without end, so the question never finishes on its own. The
  box that waits for it is the bound, and closing it ends the fork. The upgrade is a
  cap on refused rounds in the fork.
