---
type: Technical Spec
title: Sessions screen
description: "The /sessions screen: every running session and this project's saved ones in one place, switching without stopping anything, a preview that sends and answers, and starting one in the background."
tags: [spec, tech, sessions, tui]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Sessions screen

**Status**: Built (`S581` to `S584`) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F139`) · **Decisions**: [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

Sessions run without a terminal, so the owner needs one place that says what is running, what needs
them, and what is done. `/sessions` is that place, and it is where
[searching](session-library.md#finding-a-session), starting, and switching happen.

**A search finds what was said in every project**, as the
[session library](session-library.md#finding-a-session) says.

The owner approved the commands, flags, keys, and config keys below.

## The screen

```
╭ Sessions ────────────────────────────────────────────────────────────────╮
│                                                                          │
│ / to search                                                              │
│                                                                          │
│ Needs you                                                                │
│ ? Billing export           Run `git push origin main`?                4m │
│                                                                          │
│ Running                                                                  │
│ ◜ Rate limiter             Running the integration tests             12m │
│ ◜ Dependency update        Thinking                                   1m │
│   Header spacing           Open in this terminal                     20m │
│                                                                          │
│ Finished                                                                 │
│ ✓ Docs cleanup             Updated 14 pages                           3h │
│ ✗ Nightly import           The provider refused the key               6h │
│                                                                          │
│ Saved in ~/api                                                           │
│   Fix flaky login test                                            Dec 23 │
│   Session store rewrite                                           Nov 28 │
│                                                                          │
╰──────────────────────────────────────────────────────────────────────────╯
 ~/billing                 Ctrl+N New  Right Preview  Enter Open  Ctrl+K More
```

- **It shows no more than it takes to pick a session**: a title, one line, and a time. A blank row
  separates the groups. The folder of the selected session is at the bottom left, and its model, cost,
  mode, and agents show once it is open. The bottom row names only the keys used most. `Ctrl+K` lists
  every other action with its key.
- **Sessions of every project that matter now come first**: `Needs you`, `Running`, then
  `Finished`. What works is first in `Running`, with a mark that turns, and then what is open and has
  nothing to do. The one that has waited or worked longest is first. Of those that do nothing, and in
  `Finished`, the latest is.
- **`Finished` holds what ended while nobody was attached**, failures included, until the owner opens it
  or marks it as seen, for at most 7 days. Its host may have ended long ago. Without this, a task
  that was started in another project would vanish from the screen 10 minutes after it was done. One
  whose process crashed is there too, as failed.
- **Then this project's saved sessions**, the most recently used first. A project is a repository with
  all of its worktrees, so a session that got one is still found here. `Tab` changes between this
  project and all of them. A search has its own `Tab`, and begins in every project. Archived sessions appear only in a search, with `F23`.
- **The line for each session costs nothing to make.** It is the question that waits, else the
  description of the command that runs, which the model writes for every command, else the first words
  of the last reply, or the error. No model is asked for a summary.
- **Agents are not listed.** They belong to their session, and `/agents` shows them there.
- **The session the screen was opened from** says `Open in this terminal`. One that was never used is
  left out.
- **A session held by a plain `servo run` or an older Servo** has no host to ask. It is among the saved
  ones, and opening it says which process holds it.
- The screen updates itself within two seconds. The selected row stays selected when others move.

### Getting there

| From | How |
|---|---|
| A session | `/sessions`, or `Ctrl+G` |
| The shell | `servo -s`, or `servo --sessions`. It always opens this screen, whether anything is running or not |
| The shell | `servo session` on a terminal. In a pipe, and from a `bash` call, it lists sessions as today |
| Plain `servo` | A new session. The line that says what else runs names this screen: `4 other sessions are running, 1 needs you: /sessions` |

`Esc` and `Ctrl+C` go back to the session it was opened from, or to the shell.

`servo -s` takes only [`--cwd`](starting-sessions.md#--cwd), which says whose project comes first, and
`-c`. Without a terminal it exits `2` and names `servo session ls`, and from a `bash` call it is refused.

`"tui": { "start": "new" }` can be `"sessions"`, and plain `servo` then opens this screen. It is
user-only, and any option or prompt after `servo` still starts a session, as does `servo` without a
terminal. In the list [`Ctrl+N`](#starting-a-session) starts one. `/resume` stays as a second name for `/sessions`. Words after either one open the session with that
ID or title at once. An action such as
[`keep`](storage.md#everything-else) is taken first, so a session with that title is opened from
the screen.

### Moving and searching

**The list has the keyboard when the screen opens.** The arrows, or `j` and `k`, move in it, and
`/` begins a search. In a search every plain character is text, and the other keys do what they do in
the list, so `Enter` opens what was found. `Esc` or `Ctrl+C` ends the search and
shows the whole list again, with the cursor on the same session.

## Opening and switching

`Enter` opens the selected session: a running one is attached to, and a saved one is resumed. If its
project is not trusted, or its config has changed since, that is asked first, as when Servo starts
there. `SessionControl::startup_in` asks it for any folder.

**Switching never stops anything and never asks.** It follows the rules that `/new`, `/resume`, and `/fork`
[have already](detached-sessions.md#leaving-and-coming-back): the session that was left goes on, an empty one
ends by itself after 10 minutes, and one that was never used ends at once and leaves nothing.

- **The line that says what was left running** names this screen, such as
  `Rate limiter goes on: 1 turn, 1 job. /sessions shows it.`
- **Unsent text and attachments stay with their session** for as long as the terminal is open, and are
  there again when it comes back. This comes with the screen and holds for every switch. Without it, what
  was not sent goes along to the session that is opened.
- **What is sent behind plain `/sessions`** comes back to the prompt, because it was not written for the
  session under the list. Behind `/sessions` with words, it goes to the session that they open.

## Preview

`→` shows the selected session in place of the list. In a search it does so at
the end of the text.

```
╭ Billing export ──────────────────────────────────────────────────────────╮
│                                                                          │
│ I've finished the export and all 41 tests pass. The branch is ready to   │
│ push.                                                                    │
│                                                                          │
│ ◜ Waiting for you to allow a command                                              │
├─ Run this command? ──────────────────────────────────────────────────────┤
│ Command: git push origin main                                            │
│                                                                          │
│ › No                                                                     │
│   Once                                                                   │
│   This session                                                           │
│   Always                                                                 │
╰──────────────────────────────────────────────────────────────────────────╯
 ~/billing                       ↑↓ Move  Tab Reason  Enter Choose  Esc Back
```

- **It shows** the conversation from its end, as the session itself does: the last reply, the command that
  runs with the end of its output, and queued messages. Below them is either a message field or the
  question that waits. The keys and the wheel that scroll a session scroll here too.
- **The message field** sends to that session. `Enter` queues the message for after the turn or steers
  the turn, by the same setting as in the session. In an empty field it opens the session. `@` files work.
  A slash command or `!` needs the session open: the preview says so, and a second `Enter` opens it with
  the line in its prompt. A half-written message stays with its session. One that the session does not
  take is in the field again, with the reason.
- **A question takes the place of the message field**, the oldest first, with a count when there are
  more. It is the same box as in the session, with the same choices, glob editing included, and the
  agent that asked. `No` is selected first.
- **Nothing is approved with a part out of view.** When the box does not fit, the preview says so, and
  `Enter` opens the session instead.
- **A saved session** shows its last messages, at most the newest 4,000 events. Nothing is started to read
  them. Sending one a message starts it again, after its project is trusted.
- **The session that is open in this terminal** has no preview, and the screen says so.

**Keys in the preview belong to what is in it.** The arrows move within the question or the text, `Esc`
and `Ctrl+C` go back to the list, and only there do they move between sessions. Neither one refuses a
question, as `Esc` does in its session: going back leaves it open.

- **A question never takes over a key press.** One that arrives while the owner is writing waits, with a
  line that says so, until `Ctrl+Y`, as in the session. A new question starts at `No` and ignores
  `Enter` for half a second.
- An answer names the question it was for, and is refused if that one is gone.

**Looking changes nothing.** A preview is a kind of client of its own: it may send and answer, but
it does not count as somebody being attached. It does not keep a host alive, does not start or
stop the clock of `session.on_ask_detached`, and does not change what happens when the terminal
closes. Two things take it into account: this terminal does not notify about the session it shows,
and a time limit does not run out on a question that is on the screen.

## Starting a session

`Ctrl+N` opens a field for a task in place of the list, with the folder at the bottom left:

```
╭ New session ─────────────────────────────────────────────────────────────╮
│                                                                          │
│ Update the changelog for the last three releases                         │
│                                                                          │
╰──────────────────────────────────────────────────────────────────────────╯
 ~/api             Enter Start  Ctrl+Enter Start and open  Tab Folder  Esc Back
```

- **The folder** is this project, or one picked from the projects of earlier sessions, or a typed path.
  This project is the folder that the terminal was opened in, or else that of the session on screen, and
  its repository when that session was given a worktree. The list of folders works as the list of sessions
  does: `/` searches it, and what begins with `/` or `~` there is a path.
- It starts as `servo run --detach` does, with the config of that folder: its model, mode, and
  `worktree.auto`. `-c` and `--simple` carry over from this terminal, as they do for `/new`. Its other
  flags, such as `-m`, do not. Its environment does, `PATH` included, as for anything started from here.
- A folder that is not trusted asks first.
- The field is the prompt's, with vim editing when that is on, but it lists no files or commands. A line
  that begins with `/` or `!` is refused, because a command needs a session.
- `Enter` leads back to the list, with the cursor on the new session. `Esc` keeps what is written, and does not
  stop a session that is starting.
- An error, such as a missing key, is shown and the text stays in the field. One that comes later puts
  the session in `Finished`, with the error as its line.
- `Alt+Enter` does the same as `Ctrl+Enter`, which some terminals do not report.

## Other actions

- **`Ctrl+X`** stops a running session. It asks first. The one that is open in
  this terminal ends with `/quit`, and the screen says so.
- **`x`** [deletes](session-library.md#deleting) a session that does not run. It asks first.
- **`Ctrl+K`** opens a list with the rest: stop, all projects, rename, and mark as seen. The features that archive, export,
  keep, and [delete](session-library.md#deleting) sessions add their own entries. What does not fit the
  session's state is left out.

The keys are a `sessions` context in the keybinds file, where a plain letter can be bound. The actions
have a `Ctrl` key by default, so that they work in a search too, except `x`, which is text there.

## How it knows

- **The list is read from [host files](detached-sessions.md#finding-and-starting-a-host)** and from the
  stored sessions. A host file also holds the session's line and its number of agents, redacted. A
  change of state is written at once, and a change of the line at most once a second. The screen reads
  the host files every second while it is open. It reads the stored sessions beside them, when it opens
  and when a session has ended, because listing thousands takes too long to repeat.
- **How a session ended is kept by its host** in `ended.json` in the session's folder, as
  `{"schema": 1, "at", "kind", "line"}`, when work finished or failed with no surface attached. The file
  that a host leaves in the runtime folder when it crashes says the same of that one.
- **What was seen is kept by core, not by a surface**, because every surface shares it. `seen` in the
  session's folder holds the time, written whole, by a rename, without the session's lock: neither file
  is part of the log, so a host that still holds the session is not disturbed. Commands cannot write
  them, and a fork does not copy them. [Storage](storage.md) may later keep them in `storage.json`.
- **A surface asks a `SessionLibrary` for all of this**, which `FrontendHost` offers. It lists what runs
  and what is stored, marks as seen, renames, stops, starts, gives a preview, and sends a message. `sessions.seen` of [`servo rpc`](rpc.md) uses
  it too.
- **Only the preview connects to a host**, one at a time, for as long as it is open. So a list of fifty
  sessions opens no connections. Only then can it be known that a host does not answer, and the preview
  says so and tries again. When the host ends, the preview goes on with what is stored.
- The screen runs in the client. It needs no session of its own, so `servo session` starts no host.

## Failure modes

| Failure | What happens |
|---|---|
| A host ends or crashes while selected | The row moves to the saved ones, or says that it crashed |
| Someone answers in another terminal first | The box goes away and says so |
| A saved session cannot be read | It is left out and counted at the bottom, as in `servo session ls` |
| The terminal is small | In a narrow one the line goes first, then the time. In a short one the blank rows go first |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Opening with 50 running and 5,000 saved sessions | At most 150 ms | In-process test |
| A change of state shows | At most 2 s | End-to-end test |
| Opening a preview | p95 at most 200 ms | End-to-end test |
| Processor use while open with 50 sessions | At most 1% of one core | `scripts/tui-bench.py` |

These are goals. No benchmark measures them yet.

## Testing

End-to-end tests cover each way in, the trust question, and switching with unsent text
(`testing/e2e/tests/hosts/choosing.rs`), reading, writing, and answering in a preview
(`testing/e2e/tests/hosts/previewing.rs`), and starting a session (`testing/e2e/tests/hosts/starting.rs`). The rest has tests in the crates
(`plugins/tui/src/sessions/`, `cli/src/sessions/`).

| Area | Cases |
|---|---|
| The list | Each group and its order; other projects; a worktree of this project; `Tab`, with and without a search; one that finished and one that failed while nobody was there, after its host has ended; seen, and after 7 days; one held by `servo run`; a small terminal |
| Its line | A question, a command, a reply, a failure; a secret in each |
| Getting there | Each way; `-s` with nothing running, with `--cwd` and with another flag, without a terminal, and from a `bash` call; `servo session` in a pipe; `Esc` and `Ctrl+C`; both values of `tui.start`; `/resume` with and without an ID |
| Switching | From a working, waiting, empty, and never used session; unsent text comes back; `/new` and `/fork` during a turn; a project whose config changed |
| Preview | A message to a working, idle, and saved session; a question; each answer to a permission, also from an agent; two questions; one that arrives while writing, and one that replaces another; answered elsewhere first; a box that does not fit; a host that does not answer |
| Looking changes nothing | Each value of `on_ask_detached` and `on_disconnect` with a preview open and closed; the 10 minutes; `/quit` in another terminal |
| Starting | Here and in another folder; not trusted; a missing key; a failure later; start and open; `-m` not carried over |

## Decisions

| Decision | Why |
|---|---|
| One screen replaces `/resume` | Finding, watching, and switching are one task |
| Running sessions of every project are shown | One that needs the owner must not hide in another project |
| `/` begins a search, and typing does not | Owner's choice. Going through the list is what the screen is for |
| Switching never asks | Nothing is lost, since the session goes on |
| Commands can be approved from the list | Owner's choice. The box is never shortened, and never takes a key meant for something else |
| Looking at a session changes nothing | Moving through a list must not answer, stop, or keep anything |
| Finished work stays until it is seen | It was started to be read later |
| Little on each row, and one thing at a time | The first drawing was too dense for the owner. What a row leaves out is one key away |
| No summaries by a model | Commands already describe themselves, and a summary would cost money for every session |

## Out of scope

- **Sessions on other machines** (`F137`). A terminal that is attached to one gets that machine's list, in place of this one's.
- **Pull requests in the list.** Revisit with `F59`.
- **Acting on several sessions at once**, except `servo session stop --all`.
- **Changing the order by hand.** Archiving and search come first.
