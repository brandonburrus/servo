---
type: Technical Spec
title: Detached sessions
description: "The split of a session from its terminal: a host process for each session, /detach and coming back, several surfaces at once, servo run --detach, sending from a script, and the connection they share."
tags: [spec, tech, sessions, protocol, tui]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Detached sessions

**Status**: Approved by the owner on 2026-12-22 and built (`F65`, `F136`), except what is marked *Later* or *Open* · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F65`, `F136`) · **Decisions**: [ADR-0062](../adr/0062-a-session-has-its-own-host.md), [ADR-0005](../adr/0005-process-per-session.md)

A session keeps working when its terminal goes away, and any surface can reach it. An interactive
session runs in a small process of its own, not in the terminal's, and a surface connects to it and
leaves. Automations, the desktop app, and remote sessions build on the same connection later.

The owner approved the commands, flags, config keys, methods, and events below.

## How it is split

```mermaid
flowchart LR
  T[Terminal] -->|connection| H
  D[Desktop app, later] -->|connection| H
  C[servo session send] -->|connection| H
  subgraph H[Session host, one for each session]
    A[Session and its agents] --> E[Commands, jobs, MCP]
    A --> L[(Log)]
  end
```

- **Each session has one host**, a `servo` process with no terminal. It owns the session, its agents,
  its jobs, and its lock. There is still no service that owns several sessions
  ([ADR-0005](../adr/0005-process-per-session.md)).
- **A surface is a client.** It draws, reads keys, and holds nothing the session needs. Losing it
  loses nothing but unsent text.
- **Every interactive session starts this way.** A running command cannot be moved to another
  process, so a session that might be detached later has to start in one.
- **`servo run` without `--detach` stays one process**, since it has no surface to lose. Containers and
  scripts have nothing to clean up.
- **A surface reaches a session only through the session interface and plain data**, so a screen works
  the same with the session in its own process. Only tests still run a session there
  (`servo_agent::run_in_process`). Such a session cannot be left running: `/detach` says so and is not in
  `/help`, and `/quit` has no Detach row.

### What counts as running

Two words are used the same way everywhere below:

- **Finished**: no turn, no queued message, no live agent, no armed wake, and every agent's result
  has been read. [Workflows](workflows.md#the-graph) (`F58`) add: no run that is at work or waits with an `ask` step. [Agents](subagents.md), `servo run`, and
  [notifications](visibility.md#notifications) use the same rule. A question that waits belongs to a
  turn or an agent, or was asked with [`--later`](questions.md#asking-and-working-on), so a session with one is not finished. [Auto-merge](auto-merge.md#merging) asks outside a turn, and that counts the same.
- **Empty**: finished, and also no job, no `!` command, and no slash command at work. A development
  server running as a job keeps a session from being empty, not from being finished. A workflow
  run that waits for a repair, or that a limit or a restart stopped, keeps it from neither.

`SessionRef::standing()` answers both, and whether the session is **used**: whether it has recorded
anything the owner did, which includes starting an agent. A choice of reasoning effort alone does not
count, because the record of it does not say whether the owner made it. A slash command runs in the
surface or its host, where the session does not see it, so whoever asks has to add that to empty.

## Leaving and coming back

```
/detach
servo session resume [id]
servo session ls [--running]
servo session stop <id>... | --all
```

- **`/detach`** leaves at once and prints `Detached. Come back with: servo session resume <id>`. The
  session goes on. Only what was sent and has not reached the session yet is waited for, at most 5
  seconds. A line that still waits in the terminal is kept in its input history, and the way out says so.
- **Another session in the same terminal**, which `/new`, `/sessions`, `/fork`, and `/worktree new` open, leaves the
  one on screen as `/detach` does, without a question and also during a turn. The new one says in a line what
  was left: `Rate limiter goes on: 1 turn, 1 job. /sessions shows it.`, or `Rate limiter is not done
  yet.` when there is nothing to count. The way back is left out when the command said it. Of one at rest
  nothing is said, and `/sessions` lists it. One that was never [used](#what-counts-as-running) ends.
- **`/worktree rm`** of the worktree the session works in is the one switch that ends the session. It
  removes the folder and says so in the session it opened.
- **`servo session resume`**, or `servo -r` for short, joins a session that is running and opens one that is
  saved, so nobody has to know which state it is in. Without an ID it takes the running session of this
  [checkout](starting-sessions.md#which-session-is-taken-without-an-id), or else of another worktree of the
  repository, asks when there are several, and falls back to the latest saved one.
- **It asks before the terminal draws**, with a numbered list on standard output and the answer from
  standard input. No answer opens nothing and exits `2`. So does a start whose input or output is no
  terminal, and that one prints the list. An agent's session is opened by its ID alone.
- **What the command line says is told to a session that runs**: its model, effort, and permission mode. One
  that is at work takes the mode at once, and the other two when it is done, which a warning says. `-c`
  belongs to a session's start, so it changes nothing and warns. `--read-only`, `--agent`, and `--simple`
  hold from a session's start as well, and are refused, since going on without them would allow or load
  more than was asked for. All but `-c` and `--simple`, which are config of the whole terminal, are for the
  first session that opens. A later one that runs already warns that those two change nothing in it.
- **`/new` starts in the folder of the session on screen**, not in the one the terminal was opened in.
- **[`/sessions`](sessions-screen.md)** shows every running session and this project's
  saved ones, and switches to the chosen one by the same rules.
- **`servo session ls`** has a STATUS column. A running session is `working`, `needs you`, or
  `idle`. A saved one keeps `interrupted` or `error` when its last turn ended that way, and is blank
  otherwise. So is one that a plain `servo run` works in, which has no
  [host file](#finding-and-starting-a-host). `--running` lists only what runs in a host, from every folder.
  The listing reads the files and asks no host, so one that hangs does not hold it up.
- **`servo session ls --json`** keeps `status`, the word in the session's index. A session with a live host
  also has `running`, with the values of the host file: `state`, `since`, `line` if there is one, `agents`,
  and `surfaces`. From a `bash` call `line` is left out, since it can quote another session's command.
- **`servo session stop`** interrupts the work, stops jobs and agents, and ends the host. The
  session is saved, and [nothing starts again by itself](#queued-messages). If the host has not
  ended after 10 seconds it is killed, and what it left running is stopped, as a resume does after a
  crash. Several are ended at once. One that is not running says so and is no error. An unknown one is an
  error, the others are still ended, and the exit code is `2`.
- **Starting `servo`** says when other sessions are running, and how many need the owner. A session that
  nobody has written in yet is not counted. The files are read beside the start, which does not wait for them
  to draw.

**What a client shows after attaching** is the conversation, the reply and the command output as far
as they got, queued messages, and any question that waits.

### `/quit`

In an empty session `/quit` ends it. Otherwise it asks:

```
Still running: 1 turn, 2 agents, 1 job

 > Detach     keep working, come back with servo session resume
   Stop       end everything and quit
   Cancel
```

A session that is not empty and has nothing to count, such as an agent's result that the model has not
read, is `This session is not done yet`. A slash command counts as a command when leaving would end it.
Quitting with `Ctrl+C` follows the same rule. While another surface is attached, quitting only leaves, and
says `Still open in another terminal, so nothing was ended.` before how to come back. A terminal that attaches as another
quits keeps the session: the host looks at who is there when it is asked to end it, and then only stops
the turn.

Quitting can come before a session is on screen: while Servo starts, or right after `/fork` or `/sessions`
opened one. That session is ended too when it is empty and no other surface shows it. Otherwise it goes on
without a question, since nobody was told what runs in it.

### When the terminal is lost

A closed window, a dropped SSH connection, a killed client, or a signal to it is not a `/quit`, and never
asks. The user sets what happens, once no other surface is attached:

```jsonc
"session": { "on_disconnect": "detach" }   // "detach", "finish_turn", or "stop"
```

- **`detach`**, the default, is the same as `/detach`.
- **`finish_turn`** lets the current turn end, then stops jobs and agents and ends the host. A question
  that waits in that turn is refused, or it could never end.
- **`stop`** ends everything.

It is user-only. The host reads it when the terminal is lost, so a change holds for the sessions that run
already, and `detach` holds when the config cannot be read. A client that a signal ended exits with `0`
when its session goes on, and with `3` when the session ends.

### When a host ends

A host that is empty ends 15 minutes after the last surface that [holds](#what-holds-a-session) it left,
and the session is an ordinary saved one. Until then, coming back also finds its [named shells](named-shells.md) and its MCP servers. A job
that never ends keeps its host, which `servo session ls` shows. A session that is not
[used](#what-counts-as-running) ends as its last surface leaves, and is in no listing. One whose first
client never comes, because its start was killed, ends after a minute. A session that has been used stays
the 15 minutes without a first client too, as one does that `servo run --detach` or `servo session send`
started.

A slash command that still runs when nobody has been there for those 15 minutes counts as one that hangs,
and no longer keeps the host.

#### What holds a session

A terminal and an editor hold the session that they show. An app that says `reopens` when it opens a session
([`servo rpc`](rpc.md#about-sessions)) holds it only while its owner has it in view: it opens the session
again when something is done with it, so the owner notices nothing. The Mac app and `servo web` do. One that
was never used is held by every surface, since nothing of it could be opened again.

Ending is safe against a client that arrives at that moment: the host stops accepting, looks once more
for a connection or a queued message, and only then marks its file `ending` and goes. A client that is
turned away waits for it to be gone and starts a new host.

A slash command can go on after it ended its session, as `/worktree rm` does while it removes a large folder. The
host waits for it and passes on what it reports, for 5 minutes at most, so one that hangs does not keep it.

`SIGTERM`, `SIGHUP`, and `SIGINT` end a host as `servo session stop` does, and so does a shutdown of the system.

## Several clients

- **Every surface is the owner**, so each can type, and all see the same conversation. Messages are
  taken in the order they arrive.
- **A question shows everywhere.** The first answer counts, and the others see that it was answered.
- **Queued messages belong to the session**, so all see them, and any can take one back to edit it.
- **Each keeps its own** unsent text, scroll position, size, and theme. A list or page that a slash
  command opened shows only where it was typed.
- **A change to the session**, such as `/model`, shows in all of them.
- **A script is not a surface, and neither is a [preview](sessions-screen.md#preview).** They
  connect too, and do not count for `/quit`, `on_disconnect`, `on_ask_detached`, notifications, or
  the 15 minutes.

### Queued messages

A message is in the log as soon as it is queued, and again when it is delivered or taken back.

**Nothing starts again by itself.** Messages that were still queued when a session ended, by a stop or a
crash, are not sent when it is opened again. The session lists them apart from the queue, in the order
they had, and the owner sends, drops, or takes back each one. One that is not sent does not count as
queued, so a session with one can be [finished](#what-counts-as-running). A fork leaves them out.

The [records](protocols.md#event-schema), [the rules for them](sessions.md#messages-that-wait), and
[how the terminal shows and changes them](surfaces.md#messages-that-wait) have specs of their own.

## While nobody is attached

**Questions wait**, unless the user sets otherwise. A permission, an `ask-user` question, a sandbox
rerun, or a backup model to confirm waits until the owner attaches. Agents that do not need the answer
go on. This replaces the headless rule for a session that has a host, since its owner can come back. A
keychain that needs unlocking also counts as needing the owner.

```jsonc
"session": { "on_ask_detached": "wait" }   // "wait", "refuse", or a time such as "1h"
```

- **`wait`**, the default, has no time limit.
- **`refuse`** answers no at once, also to a question that is open when the last surface leaves. The
  model is told that nobody is there to answer, and may find another way.
- **A time**, in `s`, `m`, or `h`, waits that long and then refuses. It runs from when the last surface
  left, or from the question if that came later. Attaching stops it, and it starts over when that
  surface leaves. The time that the computer sleeps does not count, so whoever wakes it still finds the
  question. A client that is connecting as the time is up is waited for, since it may be a surface.
- **It covers every question**, since they share the problem that nobody is there. A backup model that
  is refused leaves the session on the model it has. A form or link from an MCP server is declined as
  one [that no owner can be asked about](plugin-system.md).
- **An answer counts or is told that it came too late**, never both. The refusal is in the log as one by
  `policy`, not by the owner, and a job that was refused so may ask again.
- **It is read each time the last surface leaves**, so a session that runs follows a change to it.
- **In [`auto`](auto-permissions.md#when-a-command-is-flagged)** it decides only what happens when the
  owner would be asked. A flagged command is still refused first with its reason.

It is user-only. `--on-ask` overrides it for a detached run. `--on-ask wait` without `--detach` is
refused with exit `2`, because nobody could ever answer.

**The owner is told** when the work ends, fails, or needs an answer, with the events, delays, and
fixed wording of [notifications](visibility.md#notifications):

- **By the system**: `osascript` on macOS and `notify-send` on Linux, where there is a desktop. On
  macOS it appears under the name of Script Editor, because a command-line program cannot use its
  own. The title and the line are arguments of the program and never part of a script. `notify-send` is
  taken only from a folder that the session's commands cannot write. Nothing is said when the program is
  missing or fails. An app that shows notifications of its own, such as the
  [Mac app](mac-app.md#notifications), does this instead while it runs. It says so with
  [`sessions.tell`](rpc.md), which holds a shared lock on `~/.servo/run/teller.lock`, and hosts send none
  while anyone holds that. The system frees the lock when the app is gone.
- **By any other open Servo terminal**, as a line that names the session and how to open it:
  `Update dependencies · Needs you: permission · servo session resume 01JFQ3M8K2T5V7W9XACDEFGHJK`.
  A run of an [automation](automations.md#commands) gets none.
  Each terminal looks at the [host files](#finding-and-starting-a-host) every 5 seconds, and tells only
  what came after its first look.
- **By hooks**, as always.

`"tui": { "notifications": { "detached": "system" } }` can be `"off"`, which leaves the last two.

## `servo run --detach`

```
servo run -d --name "Update dependencies" "Update the dependencies and fix what breaks"
01JFQ3M8K2T5V7W9XACDEFGHJK
```

- **It prints the session's ID and exits `0`** once the task is in the log. A bad flag or config, a
  missing key, or a locked keychain fails before that, with the exit codes of `servo run`. While the keychain waits
  for its owner, so does the command, and an interrupt then ends the host too. A key that the
  provider rejects is only known later, and shows in `wait`. `--json` prints an object with the ID.
- **It takes the other flags of `servo run`, and piped input.** `--trust` covers the project's config as it
  was when the command was typed, until the host ends. `--no-session` is refused, since there would be nothing to come back to.
- **`--name TITLE`** names the session as `servo session rename` does, so a list of detached runs can be
  read. It works without `--detach` too. No title is then made by a model. With `--resume` it renames the
  session, and with `--no-session` it is refused.
- **The run ends** at the first turn that fails or is stopped by a limit or a hook fault, or when
  the session is first finished. Its outcome is recorded then. Agents that still work after a
  failure go on, since the owner may come back to them. When the time of `--max-time` is up, they
  and the background jobs are stopped too, since nothing else would hold them to it. A job that is
  stopped that way does not wake the session.
- **Limits, the schema, `--approve`, `--on-ask`, `--allow`, and `--deny` hold until the run ends.** The
  first four are in the log, so a session that is opened again after a crash still has them. The entries
  and the `--agent` are not, and a run with one of them does not log `--approve always`: a session opened
  again would approve what they kept from happening. After the run it is an ordinary session, with
  the limits of its config. What it started before a failure is still held to the spend limits, until
  nothing of that is at work or the owner sends something. The limits of an `--agent` definition count as
  the run's.
- **The log has both ends of it**: `run.started` with the terms and `run.ended` with the outcome and the
  checked answer ([events](protocols.md#event-schema)). The end is written once nothing of the run holds the
  session, and before the session counts as finished. A host that is stopped ends the run as interrupted. A run that a crash cut short stays open in
  the log until the next turn after it is over. Its time goes on meanwhile.
- **What is said when such a session is opened again** stands in for what the run has of the same kind: a
  limit, a schema, `--approve`, or `--on-ask`.
- **Questions follow `session.on_ask_detached`** without `--on-ask`, because the owner can attach.
  `--on-ask` overrides it, and has the value `wait` for that. With `refuse` or `fail`, no question waits,
  sandbox reruns included. `--approve` answers those first, as in any run.

## Waiting from a script

```
servo session wait <id> [--timeout SECONDS] [--progress] [--json]
```

It blocks until the session is [finished](#what-counts-as-running), prints the answer of its last turn, and exits as
`servo run` would have.

- **While the session needs an answer** it says so on stderr, once for each question, and goes on
  waiting. A wait for the keychain that began before it connected is not told of.
- `--timeout` gives up with exit code `124` and leaves the session alone. Reaching the session counts
  toward it.
- `--progress` writes what `servo run` writes to stderr, from the moment it connects, and nothing about
  what came before.
- When the session goes on as another one meanwhile, in a worktree, `wait` names that one and exits `1`.
- `--json` prints one object: `{"session_id","reason","exit_code","answer","result?"}`. `reason` is that of the last
  `turn.finished`, or `timeout`. `answer` is `null` when the turn said nothing or failed. `result` is there
  when the answer had to fit a [schema](visibility.md#headless-runs).

**What it came to is read from the log**, so `wait` also works after the host has ended, and starts none.
A host that ended early leaves something undone in the log: a turn, a message that waited, or an agent
whose answer was not read. `wait` then says so and exits `1`, also when it was connected as the host
crashed. A stop is no crash: it interrupts the turn, and `wait` exits `3`, also when it ended an
agent whose answer nobody has read. A session that was opened
again has settled what was left before, so only what came after counts. An armed wake is not in the
log: when a host crashed with nothing else left to do, a later `wait` takes the session for finished.
For a detached run, `wait` takes the end that the run records itself, and one with no such end was cut
off.

## Sending from a script

```
servo session send <id> "message" [--steer] [--attach FILE] [--from NAME] [--wait]
```

- **To a running session**, the message is queued for after the current turn. `--steer` gives it to
  the turn that is running, with its files.
- **To a saved session**, a host is started, takes the message, and goes on by itself.
- **It does not answer a question that waits.** The message is queued behind it.
- **It is in the log before the command exits `0`**, which means that the operating system has it. A crash of
  the host does not lose it, and a power cut can. After a crash the session shows it as
  [not sent](#queued-messages).
- `-` in place of the message reads standard input. `--wait` waits as
  [`servo session wait`](#waiting-from-a-script) does, for the first time the session is finished after this message.
- It connects as a script, so the session does not count it among its surfaces.
- It is never sent twice. When the connection ends before the answer, the command fails and names the
  session to look at.

**It counts as the owner speaking**, because the owner wrote the command. Hooks see it. It is not read
for `@` files, skills, or slash commands, as `servo run` does not either: a script may build the text
from pieces, and one of them could name a file. `--attach` sends files.

**`--from NAME` marks text that came from somewhere else**, such as an issue or an email. It reaches
the model as an [agent's answer](subagents.md#results) does: in its own message kind
([`outside.message`](protocols.md#event-schema)), between delimiters with a random token, with the name. The files it
brings are inside them too. A name has at most 40 letters, digits, and `-_./#:`. `servo run` takes `--from` as
well, so a trigger can start a session with outside text.

It is never evidence that the owner asked for something:

| Where | What becomes of it |
|---|---|
| The terminal, and the list of messages that wait | Shown under its name, never as the owner's prompt. It can be dropped, and not be taken back to edit: sent again, it would be the owner's |
| Hooks | `user_message` hooks run, and are told [`outside` and the name](plugin-system.md) |
| Names in it | `@` files, skills, and slash commands stay plain text, also for a client that says where one is |
| Title | `from NAME: ` and its first line, so that nobody takes it for the owner's words. It is not sent to the summarizer |
| Compaction | It is summarized as text from `NAME`. A plan that keeps what the owner said word for word keeps it too, in its delimiters |
| Undo and checkpoints | A turn it opened is named `from NAME: `, and nothing is added to it |
| `/copy` | Copies replies only |
| Forks, `/aside`, resuming, and exports of the log | It stays what it is |
| An agent | Takes none: a message to one is refused with `from` |
| `auto` permissions | The reviewer reads `user.message`, which this never is. It is told that such text started the turn, [and not what it says](auto-permissions.md#what-the-reviewer-sees) |

Its text and its name are redacted, and cleaned for display, as other text is.

[Automations](automations.md#where-a-run-goes) use this for every trigger. For them, sending also takes [terms](automations.md#names-in-the-sdk), such as limits and what a
question does, which hold for the turns that message starts.

## The connection

One Unix socket for each host, beside the one its commands use. Messages are JSON-RPC 2.0, one per
line, and both sides can call the other. A line is at most 1 MiB. A message over 256 KiB, such as a file
or one very long message in the conversation, is sent in pieces, with other messages between them, so an
interrupt never waits behind it.

Both ends are in `servo_agent_core::connection`. [Protocols](protocols.md#session-connection) has the exact
messages and the limits: how many clients and open calls there can be, and how long a line, a message, and an
answer may get. What waits for the feature that needs it is marked *Later*.

**All that a surface uses, and where it runs:**

| Used by a surface | Runs in | On the connection |
|---|---|---|
| ID, title, model, folder, branch, effort, sandbox, who approves, jobs, display settings, the list of slash commands, status line, prompt decorations, permissions with the mode, agents, how many screens are open, and when the turn started | Host | `state`: whole when a client connects, then only changes. A session's limits show only in the status line, which the budgeting plugin writes. `standing` in it says whether the session is [finished or empty](#what-counts-as-running) |
| The conversation and live events | Host | `open`, then `event` |
| Older messages | Host | `history`, in pages |
| Sending, steering, taking back or dropping a queued message, sending one that was [not sent](#queued-messages) | Host | `send`, `steer`, `queue.take`, `queue.drop`, `queue.send`. `from` in both says that the text [came from somewhere else](#sending-from-a-script). *Later* (`F100`): `terms` in `send`, for an [automation](automations.md#names-in-the-sdk) |
| Settling the worktree of a new session before its first message | Host | `place`, and `ui.switch` for every client that did not ask: [where a session goes on](protocols.md#where-a-session-goes-on) |
| `@` text files and skills named in a typed prompt | Host | `complete`, and `expand` in `send` and `steer`: [where the names are](sessions.md#names-in-a-message). An image, a PDF, or a recording named with `@` is read by the client and uploaded ([terminal attachments](terminal-attachments.md)) |
| Attached files, read by the client | Both | `attachment` |
| Interrupting, also with every job, `!` commands, model, effort, name, permission mode, reload, applying a changed config | Host | `interrupt`, `shell`, `set`, `reload`, `apply` |
| Recording that a fork's changes were taken from outside it | Host | `session.take`, which does not wait for a turn ([forks](fork-worktrees.md#bringing-work-back)) |
| Waiting until idle, and how the last turn ended | Client | Read from `state` |
| Answering a question or a permission | Host | `answer`, with the scope, globs, or reason of a [permission answer](permissions.md#asking-the-owner) |
| Opening, watching, messaging, and stopping an agent | Host | `open`, `history`, `send`, and `interrupt` with an `agent` |
| Slash commands, finishing their arguments, and stopping one at work | Host | `slash.run`, whose answer says that a command did its work, for the [lines held behind it](surfaces.md#held-lines), `complete`, and `slash.cancel` |
| What a slash command shows | Client draws | `ui.print`, `ui.progress`, `ui.warn`, `ui.ask`, `ui.pick`, `ui.page`, `ui.aside`, `ui.switch`, and `ui.submit`, with which a skill sends its turn. *Later*, when a command needs it: `ui.edit` |
| A page row whose detail is made when it is opened, and a search through what is behind the rows | Host | `page.detail`, `page.find` |
| Closing an aside, which ends its work | Host | `aside.close` |
| The prompt, and a stored request | Host | `data`, with the source's name. *Later*: what is behind `/storage` |
| How full the context is, for the title line | Host | `context.use` |
| What changed in the files, for `/diff`, and by each command | Host | `changes.views`, `changes`, `changes.file`, `changes.content`, and `changes.commands` |
| What the session and those below it spent, for `/cost` | Host | `spending` |
| The sums of that, for the title line and the row that closes a turn | Host | `spending.totals` |
| Leaving and ending | Host | `leave`, `stop` |
| Themes, keybindings, clipboard, prompt history, the editor's window, focus | Client | Nothing |
| Opening and listing sessions, and the trust question | Client | Nothing, or `ui.switch` |
| Config, plugins, worktrees, and models, for slash commands | Host | Never offered |
| Child sessions, hooks, plugin folders, redaction | Host | Never offered |

- **A call can name an agent** of the session, at any depth, so `/agents` can list them, open several beside the
  session, message one, and stop one. Each event says whose it is. A call that is not for an agent refuses the name, so
  it is never taken for the session's own.
- **The host writes what "always" allows** to the owner's config, whichever client answered, and only once the session has
  taken that answer. Writing first would leave an entry behind for a question that a hook, an interrupt, or another client
  had settled, and taking one back could remove an entry the owner wrote. The globs are checked as the terminal's are, since
  they come from another process. A write that fails still answers the question, for the session.
- **The host reads status lines and decorations**, and sends one only when it changes. A client animates
  by itself.
- **`open` returns one moment**: the newest page of the conversation, the reply and output in progress,
  the queue, waiting questions, and a position. Events follow from that position, so none is missed
  or shown twice. The session keeps the reply in progress and a list of the queue for this, and the
  terminal draws both from there.
- **A client that lost its connection for a moment** sends its last position. Committed events are
  replayed from the log. Pieces of a reply are not, and come from the next `open`.
- **A slow client never holds the session up.** Past 8 MiB of waiting data, and the 1,024 events the session
  keeps for each reader, pieces of a reply and of output are dropped. Committed events and the queue are
  recovered when it catches up.
- **`ui.switch`** names a session, or a new one with its folder and whether it gets a worktree,
  since a new session has nothing stored yet.
- **`leave`** is a deliberate detach. A connection that ends without it is a lost terminal, unless it ends before
  the client asked for anything after its greeting: that one never showed the session. A terminal that gives up
  while it opens a session leaves it.
- **A question to a client that leaves** is answered with nothing, as if the owner had backed out of it.

**Messages reuse the types that exist.** `ui.ask`, `ui.pick`, `ui.warn`, and `ui.submit` are the ones typed
for external plugins, and the conversation is the session's own events.

**Two calls of the SDK have the shape they have because of the host**: `switch_to` takes a stored session's
ID, or the options for a new one ([plugin system](plugin-system.md)), since a host cannot take a session
that a command opened. `steer` takes the same input as `send`, so a file can go with it.

The terminal opens every session through `open` and `history`, so one of any length is shown from its newest
messages back and [older ones are loaded](surfaces.md#a-long-session) as the person scrolls to them.

### Slash commands move

Commands such as `/model`, `/config`, `/permissions`, `/inspect`, and `/reload` act on the session.
A host that serves the desktop app must not link the terminal, so they are in a plugin of their own,
`servo-agent-plugin-commands`. The terminal keeps
those that act on it alone: `/quit`, `/new`, `/sessions`, `/help`, `/copy`, `/theme`,
`/keybinds`, `/changelog`, and `/detach`. A command says which side it is
for when it registers (`SlashCommandOptions::for_surface`), and the host is
the default. A plugin that needs the owner's own machine, such as [voice](voice.md), is loaded by the
terminal instead of the host. It has the settings of when the terminal started, since a `/reload` is the
host's.

### Finding and starting a host

**Each host has a file**, `~/.servo/run/hosts/<session>.json`, that only the owner can read:

| Field | What it says |
|---|---|
| `schema` | The version of this format, `1`. A newer one is refused by its number, whatever else the file has. Fields a reader does not know are passed over |
| `session`, `pid` | The session, and the process of its host |
| `protocol`, `version` | The [protocol number](#versions-and-updates) the host speaks, and the Servo version it is |
| `program` | The [copy of the program](#versions-and-updates) it runs from |
| `socket`, `cwd` | Where it listens, and the folder the session works in |
| `title` | The session's title, if it has one |
| `state`, `since` | `working`, `needs_you`, `idle`, or `ending`, and since when |
| `line` | What waits for the owner, as one redacted line: ``Run `git push origin main`?``, or the text of a question. Absent while nothing waits |
| `agents`, `surfaces`, `attended` | How many agents are at work, how many surfaces are attached, and whether any has the session in view |
| `wants_browser` | Whether a command waits for an app to [open the session with its browser](browser.md#which-sessions-have-it) |
| `news` | The last thing that happened for the owner to hear of while no surface had the session in view: `at`, `kind` (`needs_you`, `error`, or `finished`), and the fixed `line` of the [notification](visibility.md#notifications). Gone once a surface has it in view |

The host holds a lock on that file for as long as it lives, and the system frees
it however the host dies. A host that ends normally removes its file while it still holds the
session's lock.

- **A reader tests that lock** and never the session's, so looking cannot disturb a start. Readers
  never delete the file. The next host of that session replaces it.
- **The next host clears what a killed one left**: its sockets, for clients and for commands. It
  reads which process they are of from the dead one's file, whose lock is free. A socket no file
  names is left alone, since a host listens before it has a file, and so is every process that a
  running host's file names.
- **The file appears complete and already locked**: it is written under another name, locked, and
  renamed. Every update does the same.
- **A free lock counts only on the file that is still there.** An update replaces the file, so a reader
  that opened the old one a moment before can lock it while the host is alive. The reader compares the
  file it holds with the one now under that name, by device and inode, and looks again if they differ.
  In a trial with a host that updated its file without a pause, 3 of 100 looks called it dead without
  this check, and none of 327,000 with it.
- **What a file says is checked as it is read**, because any program of the owner can write one. Text
  becomes one line without control or invisible characters, cut to a length, as when a host writes it.
  A process number of 0 or 1, or above 2,147,483,647, is refused: a signal to it could reach a whole
  group of processes. An error repeats nothing of the file but the number of its format and a session
  ID, cleaned in the same way. Paths stay as they are written, and whoever shows one cleans it.
- **The folder is checked too.** When `hosts/` is a link, belongs to someone else, or is open to other
  users, looking for a host is an error. When it is missing, no host runs.
- In a trial with three readers in a loop, 4,000 starts and 4,000 updates had no refused start, no
  running host that could not be found, and no half-written file. Testing the session's lock and
  removing files that look dead, as a first design did, failed about one start in 200.

**To open a session**, a client looks for its host file and attaches. Without one:

1. The client starts a host, which says on a pipe that it runs and then waits to be told what to open.
   Its one-word answer is ready, locked, or an error with its text. After 10 seconds without one the
   client gives up. The time until the host runs is not part of that, and has 60 seconds of its own:
   macOS looks at a program that it has not run before, which took 0.6 seconds for a new copy of a
   release build and up to 2 on a busy machine.
2. The host takes the session's lock itself, goes to the session's folder, binds its socket, publishes
   its file, and says ready. A terminal stays in the folder it was started in, and goes to its session's
   when a command such as `/worktree rm` has removed that one.
3. "Locked" means that another host is starting, is ending, or is not a host at all. The client keeps
   looking at the file and the lock for up to 10 seconds: it attaches when a file appears, and starts
   again when the lock is free. In trials all 35 pairs of clients that opened one session together
   reached the same host.

**A session that stays locked without a host file** belongs to a plain `servo run` or an older Servo, or
is an agent, which runs in the host of the session at the top. `resume`, `send`, `wait`, and `stop` say
which process holds it, and change nothing. For an agent that runs, `send` and `wait` name the session whose
host has it, and how to open that one.

**A terminal that resumes an agent that runs** joins the session whose host has it, with the agent's
conversation from `/agents` in front (`Opened::agent`). What was meant for the agent never reaches the
session around it: a line sent ahead comes back to the draft, and a resume that also asks for a model, an
effort, or a permission mode is refused, as is one from the terminal that shows that session already. The
refusal names the session to open.

**Before a session exists**, the client does what needs answers first: trusting the project and setting
up a provider. The terminal draws, settles both beside its loop, and only then tells a host what to open.
A key that the owner pastes goes to the keychain and never over the connection.

**The host of a terminal's first session starts with the terminal**, so that the two starts overlap. It
stops at step 1: it knows of no project, opens no file of its folder, and takes no lock until it is told.
What it does while it waits only saves time: it compiles the patterns of secrets, and lists the names on
`PATH` and those below its folder, to know later whether a subdirectory has context files. On macOS it also
follows the links to the paths of the home that the [sandbox](executors.md) names. The session uses those
when they are less than 2 seconds old, as if it had started that much earlier. It is used when
the terminal is still in the folder that it was started in, and only for a session that opens on screen. It
ends when its standard input closes, with the terminal at the latest, or as soon as the session turns out to
run in another host.

The host of the first session is told how the project's config is to be read and where its trust files
are, so that the project is [walked once](config.md). It is told nothing of what is in them. It reads
them and the trust store itself, so a file that changed in between is not trusted, and it walks the
project when one is gone or a new one is in a place where a start opens files. For a session that the
same terminal opens later, the host makes the walk. The files can be ones that [an earlier start](config.md) found, and
the host then walks the project whenever they do not show that it is trusted.

A session that gets a worktree with its first prompt is moved inside its host. The host opens another
session in the worktree, gives it a socket and a host file of its own, and only then says
[where the session goes on](protocols.md#where-a-session-goes-on). So a client that knows the new ID can
always go there, and moving is a switch like any other for it.

- **Model, effort, permission mode, limits, name, and queue go along.** What the prompt names is read
  [in the folder it was typed in](sessions.md#names-in-a-message). A message from another surface waits
  until it is settled.
- **The first session ends once its clients have left**, without a log, a file, or a lock. Until then the
  host has two sessions and two files, for as long as that takes. It then goes on for the new one, from
  the same copy of the program.
- **What fails is undone.** The worktree is taken away, the first session is as it was, and the next
  message asks again. So it is when the terminal that sent the message is gone before it is settled.
- **A host that is killed in the middle loses no message**: the message is in the new session's log, or
  the terminal kept it in its history. A worktree that was made by then stays, and `servo worktree` lists
  and removes it, as after a crash of a session without a host.

### Versions and updates

Two sides work together when they speak the same protocol number, which changes only when it must.
Fields and methods can be added without a new one. A new value of a field needs one, unless the field's
type reads values it does not know, as `session.attention`'s `kind` does: an older client would drop the
whole message, and count it as an update that was lost. A test compares the values that can cross with a
committed list, and fails when one was added and the number was not raised since the last release. One
raise covers every change of a release. The same holds for the `schema` of a host file. `hello` and `stop` never change. `hello` says
who connects, a surface, a preview, or a script, and answers with the host's version and what is
running, so any client can at least say what a host is and end it.

- **A host of another protocol**, older or newer than the client: the client opens nothing. It says which
  version runs the session and names `servo session stop`, which ends it. The session can then be opened
  again.
- *Open*: the approved design also has a box that offers to stop the host and open the session again, and
  names what would be interrupted. It is not built, and whether it still should be is the owner's to decide.
- **Updating Servo interrupts no work.** A host's commands are links to the `servo` program, and would
  suddenly run the new one, or nothing. So a host runs from a copy of the program that no update
  touches, and its session links to that.
- **The copies are in `~/.servo/programs/`**, where the sandbox lets no command write. There is one for
  each version and program file. The folder of a copy is named after the version and a key made from the
  file's device, inode, size, times, and name, so two builds of one version have a copy each. A copy is
  33 MB and took 4 ms as a clone on macOS and 55 ms in full. [Storage](storage.md#everything-else)
  counts them.
- **A copy is only as trustworthy as the owner's account.** It has mode `0500`, and a start that finds it
  checks its size and nothing else. There is no checksum: a program that can rewrite the copy could
  rewrite that too.
- **A program is copied once it has not changed for 200 ms**, since an update may still be writing it. If
  it goes on changing, the start is refused after about 2 seconds. A copy that exists is used at once.
- **A copy is never seen half made or half removed.** Its folder is filled under a temporary name and
  renamed when it is whole, and it is renamed again before it is removed.
- **A lock says that a copy is in use**, and a host that starts removes the copies that nobody holds. The
  lock is on a file in `~/.servo/run/programs/`, one for each copy, which the sandbox lets no command
  open. It is not on the copy: commands can read that, and whoever can read a file can lock it. Every
  process that uses a copy or makes it holds the lock together with others. The one that removes it
  holds the lock alone, and removes the copy, what a crash left under temporary names of it, and last
  the lock's file. A start waits about 2 seconds for such a removal and is then refused.

#### Moving to a new version

A session goes on in a newer Servo as soon as nothing is lost by it
([ADR-0186](../adr/0186-idle-sessions-move-to-a-new-version.md)).

- **`~/.servo/run/servo-version`** names the newest Servo here. `servo update`, `/update`, and the automatic
  update write it, and every Servo that reaches sessions raises it to its own version as it starts. So an
  update by Cargo or of the Mac app counts from its first start. No command of a session can write it.
- **A host looks at it every second.** Once it names a newer version than the host's, and did not when the
  host began, the host ends when it is empty and no surface pins it. There are no 15 minutes to wait then. A
  surface pins it as it [holds](#what-holds-a-session) it, but one that reopens the session and is not of
  the host's version does not.
- **A client that opens a session** whose host is older, idle, and has no surface ends that host and starts
  one of its own version, also when the two speak another protocol. The host is asked first whether
  anything runs in it.
- **A terminal looks every 5 seconds** whether another program is where its own was, and asks that for its
  version. It also looks whether the host of its session is older than itself. It says once `Servo 0.36.0 is
  installed. This session moves to it the next time it is idle`.
- **It then ends its host and becomes the installed Servo**, which opens the session with `session resume`
  and the terminal's `-c`, `--simple`, and `--plugin`. It does so when the session is empty and was used, no
  other surface shows it, the prompt field is empty, no line waits, no page or question is open, the
  transcript is at its end, and nothing came from the keyboard or mouse for 5 seconds. In the shell's screen
  it leaves the line `Opening this session in Servo 0.36.0`.
- **A terminal stays** with `--on`, in a session's own shell, when it was built from source, and when its
  program is in a folder that the session's commands can write, since nobody would have looked at what is
  started there.
- **Nothing moves to an older version**, which may not be able to open what a newer one wrote.
- **`servo web`, `servo acp`, and a running app go on with their own version** until they are started again,
  and so do the hosts that they start.

### The environment

A host keeps the environment it was started with. A few variables go stale when the owner comes back
from elsewhere, so an attaching surface sends them: `SSH_AUTH_SOCK`, `SSH_CONNECTION`, `DISPLAY`,
`WAYLAND_DISPLAY`, and `XAUTHORITY` ([`hello.env`](protocols.md#session-connection)). Commands started
later get them from the surface that attached last and is still there, and otherwise from the host's
own environment: `!` commands, those of the model and of agents, and background jobs. `PATH` and the
rest stay.

- **One the last surface does not have is unset**, so that a command never reaches for the SSH agent
  or the screen of somebody else. A surface that sent no `env` at all is passed over.
- **`sandbox.env_allow` still decides** whether commands get any of the five, wherever the value is
  from. The default list has none of them.
- **It is each session's own.** The clients of a session that moved greet the new one, and the order
  in which they do so counts there.
- **A [named shell](named-shells.md) does not keep any of the five** as something its commands set, unless one
  of them did. What a command there exported wins over the surface's.
- Hooks and MCP servers keep the host's own environment.

## Security

- **The socket is the owner's.** It has mode `0600` in a folder with mode `0700`, and the host checks
  that the other side is the same user.
- **A client makes sure of the host** before it sends anything, because any program of the owner can write a
  host file. The socket has to be in one of Servo's two folders for them, which nobody else may use, and the
  process at the other end has to be the one the file names, as the system tells it.
- **`servo session stop` kills only the process it was connected to**, by the number the system gave for it,
  and only while the host file is still locked and still names it. A number that belongs to another program
  by now is named in the error instead. Nothing runs the `program` of a host file.
- **Whoever connects can approve commands**, so the model must not be able to. In every network mode
  the `macos` sandbox denies every Unix socket but the dispatcher's and the one for DNS. A test
  has a sandboxed command try to connect to a host in each mode.
- **From a `bash` call**, `resume`, `send`, `wait`, `stop`, and `servo run --detach` are refused. A
  detached run would leave its session's limits and permissions behind. Agents are the way to start
  work from work.
- **What runs outside the sandbox can connect**: the owner's MCP servers and hooks, a command the owner let run
  without it, and everything when there is no sandbox. They run as the owner and could already write
  to the session's log ([permissions](permissions.md#security)).
- The environment a client sends is not logged, and no error or debug output shows a value of it. The
  host takes the five names it knows and no other, each with at most 4,096 bytes.

## Platform notes

- **Sleep pauses a session.** When the computer wakes, a request that broke is retried as any network
  failure is.
- **Linux can end a host at logout**, when `KillUserProcesses` is on in systemd's `logind.conf`. A host
  calls `setsid`, which leaves it in the scope of the login, and logind ends that scope. So before it
  opens its session, a host that logind would end moves itself to a scope of its own in the user's service
  manager (`StartTransientUnit` with its own process, through `busctl`; `cli/src/login.rs`). It moves
  itself, in place of being started by `systemd-run --user --scope`, because that cannot give it its
  name and would hold up every start. It has to be done before it has a child, which would stay behind.
  `busctl` and `loginctl` are taken only from folders outside the project.
- **A host moves only when logind would end it.** The service manager ends with the user's last login
  unless `loginctl enable-linger` is on. Without `KillUserProcesses` the scope of a login goes on after that, so
  there a host stays where it is.
- **A host that cannot move opens its session all the same**: without `busctl` or a service manager to
  reach, and in the login of somebody else, as after `su`. It ends at logout, and is saved as at a restart.
- **`servo doctor` warns of what is left** (`logout`): lingering is off for a terminal whose hosts are in the
  service manager, which most terminals of a desktop are themselves, or `KillUserProcesses` ends a host that
  cannot move. It says nothing when systemd does not say. Servo never turns lingering on by itself.
- Tried on 2026-12-30 on Ubuntu 24.04 (systemd 255) over SSH, with `KillUserProcesses` on and off, lingering
  on and off, a second login, and no `busctl`. *Open*: a desktop login, and a systemd before 253.
- **macOS grants access to protected folders to the terminal app**, and a host keeps it after that app
  quits. Tried on 2026-12-24 with processes that `Terminal` had started, from the installed program and
  from a copy: each still read `~/Documents` and the keychain once `Terminal` was gone. *Open*: what
  happens when macOS has to ask at that point, and whether access lasts for hours.

## Failure modes

| Failure | What happens |
|---|---|
| The host cannot start | The client shows its error. Nothing is left behind |
| The host crashes | Each client says so and how to open the session again, which recovers as after any crash. What was typed and not sent is in the prompt history. The next host clears its sockets |
| The program goes on changing while a host starts | The start is refused after about 2 seconds, and says to try again when the update is done |
| A process that removes a copy of the program is stopped in the middle | A start that needs that copy is refused after about 2 seconds. It names the lock's file and says to end that process |
| A copy of the program is incomplete | The next start makes it again. While another process uses it, the start is refused and says to end that process |
| The host does not answer | Whoever opens or leaves the session is told after 5 seconds, with `servo session stop`. A terminal that shows it already does not notice by itself: it shows the last state until it is left. `servo session ls` answers as always. A terminal that ends the session gives it 10 seconds, as `servo session stop` does. Either way it exits with `1` and the host is left running |
| The host ends while a client opens the session | The client opens it again, in a new host |
| The host speaks another protocol | The client names the Servo version it is and `servo session stop`, which ends it |
| Another process is where the host's file says it listens | Nothing is sent, and the client names the process |
| A client crashes | As a lost terminal. The session is not affected |
| The socket's path is too long | The shorter shared folder is used, as for the dispatcher |
| The disk is full, or the log is lost | The session ends once its turn is over, and the host tells its clients why. Each exits with `1` and says how to open it again, which goes on from what the log has |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| First frame of `servo` | p95 at most 40 ms, [as without a host](quality.md#performance-targets) | `scripts/tui-bench.py` |
| Ready for the first prompt | p95 at most 250 ms, as without a host | The same |
| Attaching to a session of 10,000 messages | p95 at most 300 ms | Criterion bench, then an end-to-end test |
| Added to each piece of a reply | p95 at most 2 ms | Criterion bench |
| Memory of an idle host and its terminal together | At most 50 MB | `scripts/tui-bench.py` |

An idle terminal with its session in the same process was measured at 7 MB when the target was set, and at 18 MB
with 0.10.0. Over a socket pair inside one process, a piece of a reply reaches a client in under 0.1 ms at p95, and joining a
session of 10,000 messages takes under 8 ms ([bench](../../core/benches/connection.rs), macOS release build).

A whole terminal and its host were measured on a busy macOS machine. A terminal that joins a host is ready after 34 ms,
53 ms at p95, at 10,000 messages as at 100, and takes 33 MB, or 79 MB once a person has gone to the first of them. Its host takes 24 MB at 100 messages and 85 MB at 10,000. So the two together are over their memory
target, with what they share counted twice.

## Testing

These are the acceptance test for `F65` and `F136`. What a person does is walked end to end, with real
programs, in [`hosts/`](../../testing/e2e/tests/hosts/main.rs), and combinations are in unit tests. A
*loopback* test runs a whole session over the connection inside one process, and
[another](../../testing/e2e/tests/connection.rs) does it from a second one.

| Area | Cases | Covered by |
|---|---|---|
| Leaving | `/detach` in a turn, with a job, and with an agent; a killed client; a closed terminal; each `on_disconnect` value, with a question waiting; each answer to `/quit`, and with a job or a `!` command only; `/quit` with a second surface and with a script connected | [leaving](../../testing/e2e/tests/hosts/leaving.rs) · [surviving](../../testing/e2e/tests/hosts/surviving.rs) · [switching](../../testing/e2e/tests/hosts/switching.rs) · [staying](../../cli/src/host/staying/tests.rs) · [the box](../../plugins/tui/src/leaving/tests.rs) · [attendance (loopback)](../../testing/testkit/tests/connection/attendance.rs) |
| Coming back | In the middle of a reply and of a command; with a queued message; with a question waiting; after the host ended; after a stop with messages queued, which do not start; a fork of that session; without an ID, with none, one, and several running; from another folder | [surviving](../../testing/e2e/tests/hosts/surviving.rs) · [paging](../../testing/e2e/tests/hosts/paging.rs) · [resuming](../../testing/e2e/tests/hosts/resuming.rs) · [asking](../../testing/e2e/tests/hosts/asking.rs) · [resuming (unit)](../../cli/src/sessions/resuming/tests.rs) · [forks](../../core/src/store/tests.rs) · [loopback](../../testing/testkit/tests/connection.rs) |
| Several | Two surfaces type; both answer one question; one takes back a message the other queued; a list opened in one; a slow one; one with another size; the mode, model, effort, and name set in one | [several](../../testing/e2e/tests/hosts/several.rs) · [opening](../../testing/e2e/tests/hosts/opening.rs) · [commands](../../testing/e2e/tests/hosts/commands.rs) · [second process](../../testing/e2e/tests/connection.rs) · [loopback](../../testing/testkit/tests/connection.rs) |
| Alone | Each kind of question waits and is answered later; each value of `on_ask_detached`, with a question open before leaving, one that comes later, and attaching before the time is up; set in a project; a notification for each event; none when attached; a line in another terminal | [asking](../../testing/e2e/tests/hosts/asking.rs) · [notifying](../../testing/e2e/tests/hosts/notifying.rs) · [unattended (loopback)](../../testing/testkit/tests/connection/unattended.rs) · [waiting for the owner](../../core/src/session/owner/waiting/tests.rs) · [staying](../../cli/src/host/staying/tests.rs) · [news](../../cli/src/host/news/tests.rs) · [notify](../../cli/src/host/notify/tests.rs) |
| `run --detach` | The ID and exit codes; a missing key and a rejected one; each `--on-ask` value with a sandbox rerun; limits before and after the run ends, and after a crash in it; a turn that fails while an agent works; an armed wake; `wait` during, after, and once the host has ended; its timeout; `--progress` from the start and from the middle; a job that never ends; `--name` with each kind of run, one that is too long, with `--resume`, and with `--no-session` | [detaching](../../testing/e2e/tests/hosts/detaching.rs) · [asking](../../testing/e2e/tests/hosts/asking.rs) · [waiting](../../testing/e2e/tests/hosts/waiting.rs) · [the run](../../core/src/session/run/tests.rs) · [reruns](../../core/src/session/escalation/tests.rs) · [waiting (unit)](../../cli/src/sessions/waiting/tests.rs) · [names](../../testing/e2e/tests/title.rs). A rejected key has no test with `--detach` |
| `send` | To a working, idle, waiting, and saved session; `--steer`; `@` and `/` are plain text; a crash right after it; standard input. *Later*, with [`auto`](auto-permissions.md): `--from` excuses nothing there | [sending](../../testing/e2e/tests/hosts/sending.rs) · [sending (unit)](../../cli/src/sessions/sending/tests.rs) · [names (loopback)](../../testing/testkit/tests/connection/names.rs) · [remote (loopback)](../../testing/testkit/tests/connection/remote.rs) |
| Hosts | Two clients open one saved session; a client arrives as a host starts, and as one ends slowly; a reader that opened the file just before an update; a crash in a turn; one that hangs; a full disk; a session held by `servo run`; a first prompt that makes a worktree, after a name and a mode were chosen, while a second terminal sends; the terminal killed while the worktree is made; the host killed at any moment of that | [broken](../../testing/e2e/tests/hosts/broken.rs) · [opening](../../testing/e2e/tests/hosts/opening.rs) · [ending](../../testing/e2e/tests/hosts/ending.rs) · [resuming](../../testing/e2e/tests/hosts/resuming.rs) · [moving](../../testing/e2e/tests/hosts/moving.rs) · [stopping](../../testing/e2e/tests/hosts/stopping.rs) · [host files](../../core/src/host/file/tests.rs) · [opening (unit)](../../cli/src/host/open/tests.rs) · [ending (loopback)](../../testing/testkit/tests/connection/ending.rs) · [placing (loopback)](../../testing/testkit/tests/connection/placing.rs) |
| Updates | The program is replaced, by a rename and by an overwrite, while a host runs, and its commands and agents still work; an unused copy is removed; a host of another protocol | [surviving](../../testing/e2e/tests/hosts/surviving.rs) · [resuming](../../testing/e2e/tests/hosts/resuming.rs) · [copies](../../core/src/host/program/tests.rs) · [loopback](../../testing/testkit/tests/connection.rs) |
| Refused | Each command from a `bash` call; a connection from the sandbox in each network mode; another user | [opening](../../testing/e2e/tests/hosts/opening.rs) · [stopping](../../testing/e2e/tests/hosts/stopping.rs) · [arguments](../../cli/src/args/tests.rs) · [verbs](../../cli/src/verbs/tests.rs) · [loopback](../../testing/testkit/tests/connection.rs) |
| The table | Every row, with every built-in slash command; a client that leaves in the middle of a list; a file of 32 MiB sent while a turn is interrupted; a message of 3 MB in the conversation | [second process](../../testing/e2e/tests/connection.rs) · [loopback](../../testing/testkit/tests/connection.rs) · [commands (loopback)](../../testing/testkit/tests/connection/commands.rs) |

## Decisions

| Decision | Why |
|---|---|
| One host for each session | A crash or an update touches one session |
| Interactive sessions always start in a host | A running command cannot change process |
| Slash commands run in the host | They act on its files, which may be on another machine later |
| Every surface can type | They are all the owner, and there is no handing over |
| Nothing starts again by itself | Work the owner stopped must not come back when they look at it |
| Questions wait by default | The owner can come back, and a refusal can make the model give up on something they would approve |
| Files with their own locks find hosts | A list kept by a service could be wrong, and testing the session's lock disturbs a start |
| One protocol number, and a restart when it differs | Supporting old versions is worth it only once other surfaces ship |

## Out of scope

- **Cloud sessions** (`F138`). They also need a machine, credentials, and a way to move files.
- **Schedules and triggers** (`F100`). They start sessions with what is defined here.
- **A surface that can only watch.** `servo session wait --progress` follows a run in plain text. A screen
  for it waits until someone needs one.
- **Stopping unused MCP servers of a running host.** Some hold state, such as a browser that is signed
  in. They end with their host.
- **Keeping the computer awake.**
- **Answering a question from the command line.** Attach instead.
