---
type: Technical Spec
title: servo rpc
description: "The servo rpc command, partly built: one process that an app in any language starts and talks to, for every session, the conversation as finished blocks, and what an app would otherwise read from Servo's files."
tags: [spec, tech, protocol, surfaces]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# servo rpc

**Status**: Approved by the owner on 2026-12-24 and, as changed since, on 2026-12-27. Partly built, as [below](#what-is-built) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F157`) · **Decisions**: [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

The [session connection](protocols.md#session-connection) lets another process drive one session. An
app needs more than that: it has to find sessions, start them, ask about trust, and turn a session's
events into the conversation a person sees. Today all of that is Rust code in the command line and
the terminal's crate. A Mac app, a web interface, and a Linux app would each write it again.

`servo rpc` does it once. An app starts it, writes requests to its input, and reads answers and
events from its output. It never opens a socket, tests a lock, or reads a file of Servo's.

```
app  <-- JSON-RPC over stdin and stdout -->  servo rpc  <-- session connection -->  a host for each session
```

The owner approved the command, its methods, and the form of a block, as below. That includes the additions for the [web interface](web.md#what-the-server-does).

## What is built

`hello`, `bye`, `sessions.list`, `sessions.watch`, `sessions.read`, `sessions.open`, `sessions.close`, `sessions.stop`, every `session.*`
call that the session connection has, [the conversation as blocks](#the-conversation-as-blocks) included, and the three `sessions.*` notifications. `sessions.open` does not take `on_lost`,
`mcp_servers`, or `chat` yet, a row has no `attended`, `root`, `source`, `chat`, `pinned`, or `fork_of`, and `sessions.present` is
planned. So is the rest of this page. The types are in `sdk/src/protocol/rpc.rs`, and those of the blocks in
`sdk/src/protocol/view.rs`. The rules that make blocks are in `core/src/view/fold.rs`. The terminal does not use blocks yet.

## The process

- **One `servo rpc` serves a whole app**, with any number of sessions, or one window or page of it, as in
  the [web interface](web.md) and the [Linux app](linux-app.md). It holds no session itself.
  Each runs in its own [host](detached-sessions.md), so a `servo rpc` that crashes stops no work.
  The app starts another and opens the same sessions again.
- **It is a client like any other.** The terminal and an app can have one session open at once.
- **When its input ends** after a `bye` notification, the app left on purpose, as with `/detach`.
  Without `bye`, each open session treats it as a [lost
  terminal](detached-sessions.md#when-the-terminal-is-lost).
- **Standard error is for people**: one line for a fatal problem. Nothing there is part of the
  protocol.
- **Over SSH** it works the same: `ssh host servo rpc`. That is how `F137` is meant to attach. A
  file path in an answer is then a path on that machine, and hosts get the environment of that
  login. A shell can print something before `servo rpc` starts, so an app skips up to 64 KiB before
  the answer to `hello`.
- **Refused for the agent** (`SERVO_BASH`), since whoever holds it can approve commands. That is a
  guardrail, as a command can unset the variable. What holds a command back is the sandbox.

## Messages

JSON-RPC 2.0, one message on each line, with the line and piece limits of the
[session connection](protocols.md#session-connection). Both sides can call. The first call is `hello`:

```json
{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol":1,"client":{"name":"servo-mac","version":"0.15.0"}}}
{"jsonrpc":"2.0","id":1,"result":{"protocol":1,"version":"0.15.0","home":"/Users/me/.servo"}}
```

- **The number changes only when it must**, by the rule of [versions and
  updates](detached-sessions.md#versions-and-updates). It is apart from the session connection's.
- **An open session has a handle**, such as `s1`, that is good for the life of this process. A
  session's ID can change, when its first prompt moves it into a worktree. The handle does not.
  `sessions.moved` then gives the new ID and folder.
- **A session's own calls keep their names and shapes**, one level down, so that nothing in them can
  clash:

  ```json
  {"jsonrpc":"2.0","id":7,"method":"session.send","params":{"handle":"s1","params":{"text":"Run the tests"}}}
  ```

  The calls a host makes to its client, such as `ui.ask`, arrive in the same form. `servo rpc` gives
  each message a new number in both directions, since every host counts from 1, and joins and splits
  large ones itself.
- **It reads three messages of a session**, since they say that the session is over or goes on as another: `state`, the answer to
  `place`, and a `ui.switch` that comes outside any command. It then connects to the other session, keeps the handle, and sends
  `sessions.moved`. An app calls `session.open` again after that, as a terminal does. A switch that comes from the app's own slash
  command is passed on, and the app opens the session it names.
- **`leave` and `stop` are not passed on.** They are `sessions.close` and `sessions.stop`.
- **An error** has the envelope of the session connection. Its `code` is one of that session's, or
  `not_open`, `too_many`, `needs_changed`, `not_available`, `not_found`, `busy`, or `exists`.
- **The types are generated for other languages** from the schema that is checked in today. For that
  the schema gains a name for each event and block, the side that calls each method, and the
  envelope and error shapes.

### About sessions

| Method | Params | Answer |
|---|---|---|
| `sessions.list` | `cwd?`, `archived?`, `after?`, `limit?` (200) | `sessions`, `more`, and `warnings`. Each has the `meta` of the session, its `branch`, `archived`, and, when it runs, `running` with `state`, `line`, `agents`, `surfaces`, `since`, `event`, the last [notification](visibility.md#notifications) that came due, and `attended`, whether any surface has it in view |
| `sessions.watch` | none | `sessions` that run now. Then a `sessions.changed` notification with those that `changed` and the IDs `removed`, within 2 seconds of a change |
| `sessions.read` | `id`, and `before?`, `after?`, or `around?` (a block's ID, or a `seq` from a search), `limit?` | `blocks`, `older`, and `newer`, as [below](#the-conversation-as-blocks), from the log of the session. It starts no host, asks no trust, and runs nothing. What the log of a session that nobody has open leaves unfinished is shown as stopped |
| `sessions.open` | `id`, or `new` {`cwd`, `model?`, `effort?`, `mode?`, `worktree?`}, `as?`, `on_lost?`, `mcp_servers?`, and `answers?` | `opened` {`handle`, `id`, `warnings`, `notes`}, or `needs`, whose `kind` is one of those below |
| `folders.list` | `path?` | The folders inside one, and which are repositories. Without a path, the projects of stored sessions and the home folder. It lists no files. For an app that cannot show the system's own dialog, such as the [web interface](web.md) |
| `sessions.present` | `handle`, `as`, `in_view` | `{}` |
| `sessions.close` | `handle` | `{}`. Leaves it running, as `/detach` does |
| `sessions.stop` | `id` | `{}` |
| `sessions.search` | as `servo session search` | The same results |
| `sessions.rename`, `sessions.seen`, `sessions.keep`, `sessions.archive`, `sessions.unarchive` | `id`, and the new name or `false` | `{}` |
| `sessions.delete` | `id`, `confirm?` | Without `confirm`, what would go and what stays, with a token. With that token, `{}` |

| Notification | When |
|---|---|
| `sessions.changed` | After `sessions.watch`, as above |
| `sessions.moved` | `handle`, `id`, and `cwd` of a session that moved into a worktree |
| `sessions.ended` | `handle` and `how`: `ended` when it was stopped or had nothing to do, and `crashed` when its host is gone without a word. `problem` is the last warning before the end, if one came. The handle is closed then |

- **Looking at a session does not start it.** An app shows a stored one with `sessions.read`, and
  calls `sessions.open` when the owner does something with it or when it runs already.
- **`as` is `surface` or `preview`**, `surface` when left out. Only a surface counts as somebody
  being there. An app that answers from a notification, or shows a session that the owner is not in
  front of, opens it as a preview, so `session.on_ask_detached` keeps its meaning.
- **`sessions.present` changes that later**, and says whether the owner has the session in view. A
  change to `preview` is leaving, as with `/detach`.
- **`on_lost: "detach"`** makes an app that disappears count as detached, whatever
  `session.on_disconnect` says.

- **`mcp_servers`** are servers for this session's host only, by the rules for [servers from an editor](editors.md#mcp-servers-from-the-editor).
  Each has a `name` and either `command`, `args`, and `env`, or `type` (`http` or `sse`), `url`, and `headers`. In a session that runs, they replace the ones sent before once no turn runs.

**`needs` is a question the app has to ask first.** The app shows it and calls `sessions.open` again
with the reply in `answers`:

| `needs` | Holds | Reply |
|---|---|---|
| `trust` | The project's root, why it is asked, the files and keys that need trust, and a digest of them | `trust`: `accept`, with the `digest`. A digest that no longer matches asks again. `false` follows `trust.deny_behavior`: the session is not opened, or opens without the project's config and says so |
| `provider` | That no model is configured | None. The app sets one up with `providers.*` |
| `stop_old` | A host too old to talk to, its version, and what it is doing | `stop_old`: `true` |
| `locked` | The process that holds the session, when it is not a host | None |

For the [Mac app](mac-app.md):

- **`new` takes `chat: true`** in place of `cwd`, for a session [in a folder of its
  own](../adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md). A row of `sessions.list` says
  `chat`, which `session.created` gains, until the session is moved.
- **`sessions.make_project`** takes the `id` of a chat, `path`, `name?`, and `git`, and answers `{}`. It makes the
  folder `path`, copies the chat's files without following a link, runs `git init` there when `git` is `true`, [moves the
  session](starting-sessions.md#moving-a-session), and then deletes the chat's folder. An app that has it open gets
  `sessions.moved` with the same `id`.
  - It is refused with `busy` while a turn or job runs, and with `exists` when there is something at `path`. A path in the
    Servo home is refused too.
  - Until the move is in the log nothing has changed for the chat, and a failure removes the folder that was made.
  - The project is trusted, unless a copied file is one that trust covers. Then the next start asks, as for
    any project.
- **`sessions.pin`** takes `id` and `true` or `false`, and a row says `pinned`. It is only for
  showing: `keep` is what protects a session from [trimming](storage.md). It is kept beside the log, as
  `keep` is, so pinning does not count as using a session.
- **`sessions.fork`** takes `id`, `turn?`, `files?` (`turn` or `now`), and `here?`, and answers the new `id`, its `cwd`, `branch`, and
  which `files` it has. When the files differ and `files` is left out it makes nothing, and answers `changed`: each path with
  its lines, or why the files of that turn are not known. This is the question of [`/fork`](fork-worktrees.md#which-files-it-starts-with).
- **`sessions.take`** takes the `id` of a fork. It answers the `files` it would bring, each with its lines and whether it `fits`, the
  `branch`, and a token when all fit. With that token as `confirm` it brings them, and is refused with `changed` when the files are no longer
  those. `undo: true` reverses the last one. A row of `sessions.list` says `fork_of`.
- **`sessions.export`** takes `id`, `format` (`markdown` or `json`), `thinking?`, and `out`, a file that does not exist, and answers its
  size. It writes what `servo session export` does.
- **A row has `root`**, by which surfaces group: the main checkout of its repository, as in the
  [sessions screen](sessions-screen.md), or its folder.
- **`sessions.card`** takes `id`, and answers what [the card about a session](mac-app.md#a-card-about-a-session) needs beyond its row: `text`, the start
  of the last answer or message with `from` (`user` or `assistant`), `model`, `effort`, `context` as a percentage, `cost`, `changes` {`files`,
  `added`, `removed`}, and `jobs`, how many run. What is not known is left out. It reads the log, starts no host, and does not mark the session as seen.
- **A row has `source`**: `app`, `terminal`, `run`, or `automation`, which `session.created` gains too. It
  is left out for a session that was made before.

### About workspaces

A workspace is such a `root` with what the owner calls it.

| Method | Params | Answer |
|---|---|---|
| `workspaces.list` | none | Each project of a stored session, and each that was named: `root`, `name`, `icon`, `color`, `trusted`, for the main checkout as it is now, and `missing` when the folder is gone. A worktree is still asked about on its own |
| `workspaces.set` | `root`, and `name?`, `icon?`, `color?`, `hidden?`. `null` goes back to the default. A hidden one is left out of the list, with its sessions, until a session is started there | `{}` |

- **`workspaces.create`** takes `path`, `name?`, and `git`, and answers `root`. It makes the folder, runs `git init`
  there when `git` is `true`, without a commit, and trusts it, since it is empty. It refuses what
  `sessions.make_project` refuses.
- **`workspaces.pulls`** takes `root` and answers `pulls`, the newest one of each branch: `branch`, `number`, `title`,
  `state` (`draft`, `open`, `merged`, or `closed`), and `url`. The [`github` plugin](github.md#pull-requests-by-branch) looks them up. It is empty when
  the plugin is inactive there. The answer also has `repository`, as `owner/name`, and with no pull requests `why`: `off`, `untrusted`,
  `no_repository`, `signed_out`, `not_visible` for one that GitHub does not show to this sign-in, or `failed` with the `reason`.
- **They are kept in `~/.servo/workspaces.json`**, by root, as `grants.json` is. `icon` and `color` are
  names from fixed lists. An unknown one is shown as the default and kept as it is.
- **The file joins the [protected paths](executors.md)**, so that no sandboxed command can give a folder
  the name of another.
- **`workspaces.changed`** follows a change to every process that called `workspaces.list`.

### About files

These read a workspace for the owner, also before a session exists. They ask no trust,
because nothing of the project runs or reaches a model.

| Method | Params | Answer |
|---|---|---|
| `folders.open` | `path`, which the owner chose in the app | `root`, good for the calls below in this process |
| `files.list` | `root`, `path?`, `after?` | One folder's `entries`, at most 1,000, folders first, and `more`. Each has `name`, `kind` (`file`, `folder`, or `link`), `bytes`, and `ignored` or `denied` when it is |
| `files.find` | `root`, `text`, `limit?` (100) | Paths that match, best first, without ignored ones |
| `files.read` | `root`, `path` | `text`, `lines`, and `sha256`, for UTF-8 text of at most 4 MiB. Otherwise `kind` and `bytes`, with `data` for a picture of at most 32 MiB |
| `files.watch` | `root`, `paths`, the open folders and file, at most 200. Each call replaces the last | Then `files.changed` with those that changed, within a second |

- **`root` has to be the root of a listed workspace, one of its worktrees, or a folder from
  `folders.open`.** A worktree counts only when its own `.git` points back at the repository, since a
  repository can name any folder as its worktree.
- **Nothing outside `root` is read.** All four open each folder on the way from `root` one at a time and
  through no link. A link is listed and not followed.
- **What an attachment [may not name](terminal-attachments.md#which-paths-may-be-read) is `denied`** and
  cannot be read here either. The opened file is what is checked. Without a session the list is that of
  the owner's config, with the project's own `sandbox.read_deny` added, which can only deny more.
- **No `git` runs**, since a repository's config can name a program for it to start. Servo reads the
  ignore files itself.
- **It writes nothing.**

### About a session's records

What [`/inspect`](surfaces.md) shows, for a session that runs and for one that is stored.
It starts no host.

| Method | Params | Answer |
|---|---|---|
| `inspect.open` | `id` | `inspect`, a handle, with the `views`, the `rows` with the time and cost of each, and the totals, in the form of a page of type `browser` |
| `inspect.read` | `inspect`, `row`, `sheet` (`details`, `records`, `request`, `request_body`, `review`, or `review_body`) | `parts`, as from `page.detail` |
| `inspect.find` | `inspect`, `text` | `rows` |
| `inspect.close` | `inspect` | `{}` |

It shows what was committed when it was opened. A process has at most 8 open, and closing a session
closes none.

### Voice

[Voice input](voice.md) for a surface that is not the terminal. It belongs to this process
and to no session.

| Method | Params | Answer |
|---|---|---|
| `voice.status` | none | `ready`, `not_installed` with the files, their sizes, sources, and licenses, `in_use`, or `off` when the plugin is |
| `voice.install`, `voice.remove` | none | `{}` when done, with `voice.progress` on the way |
| `voice.start` | none | `{}`. Then `voice.text` with `settled`, which is added to, and `pending`, which is replaced, and `voice.level` at most 20 times a second |
| `voice.stop`, `voice.cancel` | none | `stop` settles the last words first. `cancel` drops them |

`voice.ended` says why a recording ended, the time limit and a refused microphone included. Audio stays
in the helper, which has to gain the level that `voice.level` reports.

**It is only for an app on the same machine.** `voice.*` is refused with `not_available` unless `hello`
had `local_voice: true`, and always when `SSH_CONNECTION` is set. [`servo web`](web.md) never says it and
refuses these calls from a page, so a phone that is signed in cannot turn on this machine's microphone.
`voice.start` is for a person's click or key only.

### About GitHub

[Signing in](github.md#signing-in) from an app. Each is refused with `not_available` when the `github` plugin is off.

| Method | Params | Answer |
|---|---|---|
| `github.status` | none | `via`: `servo`, `gh`, or `none`; the `login` when there is one; and `choose_url`, where the owner picks repositories |
| `github.sign_in` | none | `code`, `url`, and `expires_at`. The app shows the code and opens `url`. A second call ends the first |
| `github.cancel`, `github.sign_out` | none | `{}` |

- **`github.signed_in`** follows a sign-in, with the `login`, or with `failed`: `expired`, `denied`, or `unreachable`.
- **`url` is always `https://github.com/login/device`.** Servo refuses any other address from the answer.
- **No token is in an answer, an event, or a log.**

### About agents

The [definitions](subagents.md#definition-files) of the owner and of a project, for a settings page.

| Method | Params | Answer |
|---|---|---|
| `agents.list` | `cwd?` | Each definition that would be found there: `name`, `description`, `model`, `read_only`, `worktree`, `limits`, `path`, and whether it is the owner's or the project's |
| `agents.read` | `path` from the list | The same with its `instructions` and a `hash` |
| `agents.write` | `name`, the fields above, `instructions`, `scope` as in [`config.set`](#about-servo), and the `hash` read, or none for a new one | Its `path` |
| `agents.delete` | `path`, `hash` | `{}` |

- **Only files directly in `~/.servo/agents/`, or in the `.servo/agents/` of a trusted project, are written or deleted.** A
  project's are part of what its trust covers, so a write keeps the trust as `config.set` does, and only when it was in order before.
- **A field that is not among the params stays in the file** as it is. A `hash` that no longer fits is refused with
  `changed`, and so is a new one whose name exists there.
- **No sandboxed command can write the owner's agents**, since the [sandbox](executors.md) denies writes to the whole Servo home.

### About Servo

Each takes `cwd` or `handle` where the answer depends on the project.

| Method | What it does |
|---|---|
| `config.list`, `config.get`, `config.set`, `config.unset` | As `/config`, with each value's source and when a change applies |
| `providers.list`, `providers.presets`, `providers.add`, `providers.remove`, `providers.test`, `models.list` | As [provider setup](provider-setup.md). A key in `providers.add` goes to the keychain, and is in no log and no answer |
| `prompts.list`, `prompts.add` | The prompt history that the terminal shares |
| `usage` | As `servo usage --json` |
| `storage`, `storage.trim` | As [`servo storage`](storage.md) |
| `doctor` | As `servo doctor --json` |
| `changelog` | The releases up to this version, each with its `version`, `date`, and entries: `kind`, `headline`, `text`, and `breaking` |

**`config.set` and `config.unset` take `scope`**, `user` when left out, or `project` for the `.servo.json` at the
project's root. That one:

- **is refused with `untrusted`** for a project that is not trusted, and with the usual config error for a key that a
  project may not set or a value that is looser than the owner's. Nothing is written then.
- **keeps the project trusted.** Servo compares the project's digest with the trusted one just before it writes, and
  stores the new digest only when its own change is all that differs. Otherwise the next start asks, as after any edit.
  This is for an owner who edits in an app. A write by a command in a session still ends trust
  ([ADR-0109](../adr/0109-an-edit-in-an-app-keeps-trust.md)).
- **approves an MCP server** that it adds or changes, for that exact definition.

## The conversation as blocks

A session's log says what happened: a request was sent, a command ended, an agent reported. What a
person reads is something else: a reply, commands that belong together, a note that a turn was
stopped and why. The rules between the two move from the terminal into the host, so every surface
shows the same conversation.

| Method or notification | Holds |
|---|---|
| `session.view.open` | `limit?` (200 blocks). Answers the newest `blocks`, whether there are `older` and `newer` ones, the messages that wait in `queue` and `unsent`, and a `position`, the last event |
| `session.view.history` | One of `before`, `after`, or `around`, as in `sessions.read`, or none for the newest, and `limit?`, at most 1,000. Refused before `session.view.open` |
| `session.view.block` | One block, whole. A block with an ID that is known replaces it |
| `session.view.text` | A block's `id`, the `part` it adds to (`markdown`, `command`, or the `output`'s `end`), and what to `add`, while something is being written |
| `session.view.removed` | The `id` of a block that is not part of the conversation after all: a reply that is asked for again, or a command that never started |
| `session.view.queue` | The messages that wait now, as in the answer to `session.view.open` |

| Field of every block | Meaning |
|---|---|
| `id` | `<seq>.<place>`: the event that starts it, and its place among the blocks that this event starts. For a reply, a thought, and a command that event is the request. It is the same live, after a resume, and when read from the log. `around` also takes a `seq` alone |
| `order` | A number that says where it stands. It never changes. Numbers can have gaps |
| `kind`, `turn`, `at` | What it is, its turn, and when it began |
| `state` | `live` or `done`. A `done` one can still change, such as the `counts` of a command |
| `seq` | The first and last event it was made from, once they are in the log. An inspector finds the events with it |
| `text` | A plain line that says what it is. A surface that does not know a `kind` shows this |
| `folds`, `counts` | Whether it may be folded together with its neighbors, and what it adds to their one line, such as 1 command |

| Kind | Holds |
|---|---|
| `user` | What the owner sent: its `message`, files, skills and agents by name, and whether it steered |
| `outside` | A message that is not the owner's, and who sent it. It is never drawn as the owner's words |
| `skill` | A skill that the agent loaded, by name |
| `reply` | Markdown, and in `cut` why it stops short, when it does |
| `thought` | Markdown, the time it took, and its tokens |
| `command` | The description, the command, its folder and shell, its state in `ran` (`writing`, `waiting`, `running`, `ok`, `failed`, `stopped`, `refused`, or `job` when it goes on in the background), exit code, time, the first and last lines of its output, whether there is more, and the Servo commands it ran. `problem` says why it was refused or could not start |
| `shell` | A `!` command, as `command` |
| `agent` | An agent that ended, how, and what it said. One that starts is in the `counts` of the command that started it |
| `hook` | What a hook gave the model, and which hook |
| `question` | The request's ID, what is asked, the choices, and later how it ended: `answered`, `declined`, or `cancelled`. Not what the owner answered, which the [log does not hold](protocols.md#event-schema) |
| `permission`, `sandbox` | The request's ID, what is asked, the agent and shell behind it, and later the answer. Who gave it is `user`, `policy`, or `hook` |
| `note` | A change of model, effort, mode, or name, a compaction, a wake, a restore, with a line of text |
| `warning`, `failure` | The text, its hint, and whether it can be tried again |
| `turn_end` | How the turn ended and what stopped it, its time and tokens, and the messages it answered. The cost is that of those messages in `spending` |

- **The host goes through the whole log when a client opens the view** and keeps an index of the blocks, not the blocks, because
  how an agent ended or what a call was can be far back. A page is made from the log when it is
  asked for, by the same rules. The index is at most 100 bytes for each block, and is gone when the client leaves. A session
  that nobody views as blocks keeps none.
- **An answer to `session.view.history` stands among the changes**: it has all that was told before it, and
  what is told after it applies to it.
- **A client that falls behind** is told each block that changed meanwhile, whole. It loses nothing and has nothing to ask for.
- **How much a running command printed** (`bytes` and `lines`) is as of the last whole block. The pieces do not
  say it.
- **An agent's own conversation** is still only given as events, with `open`.
- **A change to a block that a client has not loaded is ignored** by the client: its `order` is
  before the oldest it has. The block arrives as it is then when the client pages back.
- **Folding is the surface's.** Neighbors that say `folds` become one line, made from their
  `counts`. When one fails, its `folds` turns false and the fold closes up around it. A surface that
  shows everything ignores both fields, and `tui.transcript_verbosity` stays the terminal's setting.
- **Blocks carry meaning and no layout**: Markdown as written, never colors, widths, or marks. Each
  surface draws them its own way. [DESIGN](../DESIGN.md) stays the terminal's.
- **What a slash command shows is not a block.** The line and what `ui.print` gave belong to the
  client that typed it, which puts them after the newest block it had. They are gone when it opens
  the session again, as today.
- **A waiting message is not a block either.** It is in the queue, and becomes one when a turn reads
  it.
- **Changes are sent as hunks**: each file with its status and its lines, each line with its kind
  and its old and new number. [`/diff`](visibility.md) uses the same form for every view.
- **The raw events stay available** with `session.open`, for the inspector and for scripts.
- **The terminal will use blocks too**, through the `view` method of the session's handle in the SDK,
  which a session in the same process has as well. So `/btw` is covered. Until the terminal has
  moved, both ways exist, and they share the lines of text that say what something was (`sdk/src/telling.rs`).

## What the session connection gains

| Call | Why |
|---|---|
| `output.read` | A command's full output, in ranges. The terminal reads the file itself today |
| `blob.read` | An attached file or an image, to show it |
| `present` | Whether the client is a surface or a preview, whether the owner has it in view, and what its loss means. The terminal reports its focus with it |
| `send_id?` in `send` and `steer` | An ID the client made, kept in the log. A second message with it is not sent, and gets the answer of the first |
| `excerpts?` in `send` and `steer` | [Lines of a file](terminal-attachments.md#lines-of-a-file) that the owner selected |
| `budget.set` | `cost`, what this session and its agents may cost in all, or `null` for none. It takes the place of `budgeting.limits.cost` for this session, and its log keeps it for a resume. Only a surface can call it, never the agent |
| `warnings` in the answer to `open` | What startup had to say |

It has the rest already: `complete` finishes files and the arguments of slash commands, `changes.*` and `spending.*` answer
what changed and what it cost, and `ui.progress` says how far something is.

A surface that shows every slash command implements `ui.print`, `ui.warn`, `ui.ask`, `ui.pick`,
`ui.page`, `ui.aside`, `ui.switch`, `ui.submit`, and `ui.progress`.

The [canvases](canvases.md#how-it-fits-together) add calls of their own to the session connection, a block of the kind
`canvas`, and for the [browser](browser.md#how-it-is-held-to-this) `wants` in the rows of `sessions.watch` and
`browser.proxy`. They come with `F68` and `F164`.

## Security

- **`servo rpc` is the owner.** It can approve commands, read every session, and change config. It
  accepts only what comes over its own input, and opens no port.
- **An app that lets others in has to guard the door itself**, as the [web interface](web.md) does.
- **Text is redacted before it leaves a host**, and a key can be set and never read back. A picture
  or a PDF is sent as it is, since redaction never reads a file.
- **Limits**: 64 sessions open at once, 16 calls waiting for each. Past that a call fails with
  `too_many`. `interrupt`, `answer`, `slash.cancel`, `sessions.stop`, and `sessions.close` are never
  refused for this.

## Failure modes

| What happens | What the app sees |
|---|---|
| A host crashes | `sessions.ended` with the reason. The app offers to open it again |
| The app is slow | Pieces of text are dropped and the block is sent whole later, by the rule for a [slow client](detached-sessions.md#the-connection) |
| A line that is not JSON, or is too long | An error answer, and `servo rpc` ends with exit code `2` |
| The protocol numbers differ | `hello` answers with both versions, and everything but `bye` is refused |
| Servo's home is not known | `servo rpc` ends with exit code `2` and the reason on standard error |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| `servo rpc` started to `hello` answered | p95 at most 100 ms | End-to-end test |
| The newest 200 of 5,000 stored sessions, with what runs | p95 at most 150 ms, as the [sessions screen](sessions-screen.md) needs | Criterion bench |
| `sessions.read` of the newest 200 blocks of 10,000 messages, first time | p95 at most 300 ms | Criterion bench |
| `sessions.open` of the same session, its host started | p95 at most 600 ms | End-to-end test |
| Added to each piece of a reply, against the session connection alone | p95 at most 2 ms | Criterion bench |
| Memory with 10 sessions open and no app that lags | At most 60 MB, the hosts left out. A slow app adds up to 8 MiB in all, and past that no host is read | End-to-end test |

Measured so far, with the benches in `core/benches/sessions.rs`: listing stored sessions (`sessions/5k_list`), and reading one.
On Linux, a session of 10,000 messages in 2,500 turns takes 185 ms the first time (`sessions/10k_messages_read`) and 3 ms for each page after that (`sessions/10k_messages_page`).
On Linux, 5,000 sessions take 87 ms the first time and 30 ms after that (`sessions/5k_list_again`), without what runs. A
process that lists again keeps an index in memory and reads only the sessions whose files changed. On macOS, where 1,000
sessions took 132 ms, neither is measured yet.

`servo rpc` answers `hello` about 10 ms after it is started, in a debug build on Linux. A piece of a reply takes 79 µs through it and 63 µs
without it (`connection/piece_passed_on` and `connection/piece` in `core/benches/connection.rs`), so it adds 16 µs. The other rows are not
measured yet.

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F157`.

| Area | Cases |
|---|---|
| Process | `bye`, a closed input, and a kill, each with a turn running; two apps and a terminal on one session; refused for the agent; over a pipe that is slow |
| Sessions | List, watch, read, open, new, close, stop; a first prompt that moves the session, with calls under way; an answer from a preview leaves `on_ask_detached` running; each `needs` and its reply; a project that changes between the question and the reply; a delete with an old token; an archived session |
| Forks and exports | Each answer of `sessions.fork`; `sessions.take` shown, confirmed, refused after a change, and undone; an `out` that exists |
| Workspaces | Named, renamed, and back; two processes; an unknown icon; a folder that is gone; a command that tries to write the file |
| Files | A folder of 100,000; ignored and denied; a link out, and a file swapped for one while it is read; a root that nobody chose; not UTF-8; watching while Git switches a branch |
| Records | Each sheet against the terminal's `/inspect`; a session that runs; a hash that does not match |
| Voice | Each status; two processes; the helper killed; a closed input while it records |
| Servo | Each method against the command it stands for, with the same result; a key that is in no log |
| Blocks | Every kind; a fold whose first, middle, and last member fails; a block replaced, loaded and not; the same IDs live, after a resume, and read from the log; a call that is still being written; paging both ways and around a search result, with an agent that started 5,000 messages back; an unknown kind; the recorded sessions through the terminal's own code and through blocks, with the same result |
| Types | Swift and TypeScript types generated and compiled; every recorded message decoded in both; an unknown event, block, and field |
| Limits | The 65th session; the 17th call, and an interrupt after it; a line of more than 1 MiB; a slow reader |

## Decisions

| Decision | Why |
|---|---|
| One command, `servo rpc`, for everything an app needs | The owner's choice, in place of one command that opens a session and another that watches them |
| Standard input and output, not a socket or a port | Nothing to find, guard, or clean up, and it works through SSH |
| It passes session messages on unread | One contract for a session. A new call needs no change here |
| Files are read by this process, not by an app | One set of rules for what may be read, on this machine and over SSH |
| Folding is left to each surface | A group that Servo made would split and change its ID whenever a member failed |
| A stored session is read without starting it | A click should not start a process or ask about trust |
| A client that views blocks has an index of its own | There is hardly ever more than one, and a shared one would be kept for sessions that nobody views |
| Blocks are made in the host | The rules were in the terminal only, and three more surfaces would each have their own version |
| Blocks carry a plain line of text | A new kind does not break an app that is a version behind |
| The block rules live in core and their types in the SDK | The SDK is MIT and holds what plugins need. The rules are Servo's own |

## Out of scope

- **A public, stable API for other people's programs.** The protocol is for Servo's own apps until a
  version says otherwise. Scripts have `servo run` and `servo session send`.
- **Serving a network port.** That is the [web interface](web.md).
