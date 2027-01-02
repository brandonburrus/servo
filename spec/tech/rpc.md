---
type: Technical Spec
title: servo rpc
description: "The servo rpc command: one process that an app in any language starts and talks to, for every session, the conversation as finished blocks, and what an app would otherwise read from Servo's files."
tags: [spec, tech, protocol, surfaces]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# servo rpc

**Status**: Approved by the owner on 2026-12-24 and, as changed since, on 2026-12-27. Built · **Owner**: @brandonburrus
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

All of this page, unless a line says otherwise. TypeScript types are generated from it. The types are in `protocol/src/rpc.rs`, and those of the blocks in
`protocol/src/view.rs`. The rules that make blocks are in `core/src/view/fold.rs`.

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
- **[Over SSH](#over-ssh)** it works the same: `ssh host servo rpc`. A file path in an answer is then a
  path on that machine, and hosts get the environment of that login. A shell can print something
  before `servo rpc` starts, so a client skips up to 64 KiB before the answer to `hello`.
- **Refused for the agent** (`SERVO_BASH`), since whoever holds it can approve commands. That is a
  guardrail, as a command can unset the variable. What holds a command back is the sandbox.

## Messages

JSON-RPC 2.0, one message on each line, with the line and piece limits of the
[session connection](protocols.md#session-connection). Both sides can call. The first call is `hello`:

```json
{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol":1,"client":{"name":"servo-mac","version":"0.15.0"}}}
{"jsonrpc":"2.0","id":1,"result":{"protocol":1,"version":"0.15.0","home":"/Users/me/.servo","user_home":"/Users/me","session_protocol":7}}
```

- **The number changes only when it must**, by the rule of [versions and
  updates](detached-sessions.md#versions-and-updates). It is apart from the session connection's,
  which `session_protocol` gives.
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
  `not_open`, `too_many`, `needs_changed`, `not_available`, `not_found`, `denied`, `untrusted`, `changed`, `busy`, or `exists`.
- **The types for TypeScript are generated** from the schemas that the SDK's tests hold to the code, into one file of the
  [Mac app](mac-app.md), `app/page/src/servo-protocol.ts`. `task app:types` writes it with
  `scripts/app-types.py`, and `Lint` fails when it is stale. The schemas say which side sends each method. An event, a block,
  or any other form is named after its own type and the word that tells it apart, such as `BlockTurnEnd`.
- **An app does not refuse what is newer than it**: a word, a form, or a method that it doesn't know. The types have
  no value for it, so a `switch` needs a `default`. An app ignores a new field. A block of a new kind still has its `text`.

### About sessions

| Method | Params | Answer |
|---|---|---|
| `sessions.list` | `cwd?`, `archived?`, `after?`, `limit?` (200) | `sessions`, `more`, and `warnings`. Each has the `meta` of the session, its `branch`, the branches that hold its work as `worked`, `archived`, `kept`, `ended`, what its work came to until the owner has seen it, and, when it runs, `running` with `state`, `line`, `agents`, `surfaces`, `since`, `event`, the last [notification](visibility.md#notifications) that came due while no surface had it in view, and `attended`, whether any surface has it in view |
| `sessions.watch` | none | `sessions` that run now, with `ended` on one that rests with no surface, as in `sessions.list`. Then a `sessions.changed` notification with those that `changed` and the IDs `removed`, within 2 seconds of a change |
| `sessions.read` | `id`, and `before?`, `after?`, or `around?` (a block's ID, or a `seq` from a search), `limit?` | `blocks`, `older`, and `newer`, as [below](#the-conversation-as-blocks), from the log of the session. It starts no host, asks no trust, and runs nothing. What the log of a session that nobody has open leaves unfinished is shown as stopped |
| `sessions.events` | `id`, `around?` (a `seq` from a search) | `events`, the newest ones or those around it, and whether there are `more`. For a surface that draws events itself, as the terminal does [over SSH](#over-ssh). It starts no host |
| `sessions.blob` | `id`, `blob`, `offset?` | A part of a file that was sent in the session, as `blob.read` answers it, from the store. It starts no host |
| `sessions.changes` | `id`, `calls` | `sets`, what each of these commands changed, as [`changes.commands`](visibility.md#sdk-additions) has it, from the checkpoints of the session. It starts no host and writes nothing |
| `sessions.file_changes` | `id`, `file`, one of those, and `around?` | What `changes.file` answers |
| `sessions.open` | `id`, or `new` {`cwd` or `chat: true`, `model?`, `effort?`, `mode?`, `worktree?`, `base?`}, `as?`, `browser?`, `on_lost?`, `reopens?`, `mcp_servers?`, `agent?`, and `answers?` | `opened` {`handle`, `id`, `warnings`, `notes`}, or `needs`, whose `kind` is one of those below |
| `folders.list` | `path?` | The `folders` inside one, at most 1,000, and which are repositories. Without a path, the listed projects and the home folder. It lists no files, no hidden folders, and nothing in a folder that may not be read. For an app that cannot show the system's own dialog, such as the [web interface](web.md) |
| `sessions.present` | `handle`, `as`, `in_view` | `{}` |
| `sessions.tell` | `on` | `{}`. While it is on, and until this process ends, the app tells the owner what running sessions want of them, and [hosts show no notification of the system](detached-sessions.md#while-nobody-is-attached). `event` of `sessions.watch` has what to tell |
| `sessions.close` | `handle`, `end?`, `delete?` | `{}`. Leaves it running, as `/detach` does. With `end`, it ends when no other surface has it open, and otherwise only its turn is interrupted. With `delete` too, it is deleted once it has ended |
| `sessions.stop` | `id` | `{}` |
| `sessions.search` | `text`, `project?`, `since?`, `limit?` (50) | `sessions`, each with its row as `session`, its `matches`, and how many `more`, and the `skipped`. Another search ends the one before, which answers what it found with `cut: true` |
| `sessions.rename` | `id`, `name` | `title`, the name as it is kept |
| `sessions.seen` | `id` | `{}`. Its row has no `ended` any more |
| `sessions.keep`, `sessions.archive` | `id`, and `kept` or `archived` | `changed`, which is `false` when it was so already |
| `sessions.deletion` | `id` | What would go with the session and what stays. It changes nothing |
| `sessions.delete` | `agreed`, that answer as it was shown | What is `left` for the next start and what a hook `kept`. Refused with `changed` when something else would go now |

| Notification | When |
|---|---|
| `sessions.changed` | After `sessions.watch`, as above |
| `sessions.moved` | `handle`, `id`, and `cwd` of a session that moved into a worktree, or of a chat that became a project, whose `id` stays the same |
| `sessions.ended` | `handle` and `how`: `ended` when it was stopped or had nothing to do, and `crashed` when its host is gone without a word. `problem` is the last warning before the end, if one came. The handle is closed then |

- **Looking at a session does not start it.** An app shows a stored one with `sessions.read`, and
  calls `sessions.open` when the owner does something with it or when it runs already.
- **`as` is `surface` or `preview`**, `surface` when left out. Only a surface counts as somebody
  being there. An app that answers from a notification, or shows a session that the owner is not in
  front of, opens it as a preview, so `session.on_ask_detached` keeps its meaning.
- **`sessions.present` changes that later**, and says whether the owner has the session in view. A
  change to `preview` is leaving, as with `/detach`. A surface that never says has it in view.
- **`reopens: true`** says that the app opens the session again when it is needed, so that its host can
  [end](detached-sessions.md#what-holds-a-session) while nobody has it in view. The app then hears
  `session.ended`.
- **`on_lost: "detach"`** makes an app that disappears count as detached, whatever
  `session.on_disconnect` says.

- **`agent`** describes the [agent of a program](agent-sdk.md#what-servo-rpc-gains), which the session is then, with nothing of the owner's setup. It is for the SDK, and no app sends it.
- **`mcp_servers`** are servers for this session's host only, by the rules for [servers from an editor](editors.md#mcp-servers-from-the-editor).
  Each has a `name` and a `transport`: `stdio` with `command`, `args`, and `env`, or `http` or `sse` with `url` and `headers`. They are for a host that starts for this. A session that runs takes them with
  [`session.servers.give`](#what-the-session-connection-gains).

**`needs` is a question the app has to ask first.** The app shows it and calls `sessions.open` again
with the reply in `answers`:

| `needs` | Holds | Reply |
|---|---|---|
| `trust` | The project's root, why it is asked, the files and keys that need trust, and a digest of them | `trust`: `accept`, with the `digest`. A digest that no longer matches asks again. `false` follows `trust.deny_behavior`: the session is not opened, or opens without the project's config and says so |
| `provider` | That no model is configured | None. The app sets one up with `providers.*` |
| `stop_old` | A host too old to talk to, its version, and what it is doing | `stop_old`: `true` |
| `locked` | The process that holds the session, when it is not a host | None |

Also for the [Mac app](mac-app.md):

- **`new` takes `chat: true`** in place of `cwd`, for a session [in a folder of its
  own](../adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md), `app/chats/<id>` of the Servo home. A row of `sessions.list` says
  `chat` until the session is moved. No question about trust is asked, no `worktree` is made, and `workspaces.list` leaves it out.
  A session that is started in a chat's folder, as with `/new` in a terminal, is a chat with a folder of its own.
- **`sessions.make_project`** takes the `id` of a chat, `path`, `name?`, and `git`, and answers `{}`. It makes the
  folder `path`, copies the chat's files without following a link, runs `git init` there when `git` is `true`, [moves the
  session](starting-sessions.md#moving-a-session), and then deletes the chat's folder. An app that has it open gets
  `sessions.moved` with the same `id`.
  - It is refused with `invalid` while the chat has no message yet, with `busy` while a turn or job runs, and with
    `exists` when there is something at `path`. A path in the
    Servo home is refused too.
  - Until the move is in the log nothing has changed for the chat, and a failure removes the folder that was made.
  - The project is trusted, unless a copied file is one that trust covers. Then the next start asks, as for
    any project.
- **`sessions.pin`** takes `id` and `pinned`, and a row says `pinned`. It is only for
  showing: `keep` is what protects a session from [trimming](storage.md). It is kept beside the log, as
  `keep` is, so pinning does not count as using a session.
- **`worked`** names the [branches whose pull requests are the session's](github.md#the-branches-of-a-session), the last one last. `branch` is only what its folder is on now. What
  `sessions.watch` tells of has it too.
- **`sessions.started_from`** takes `id` and the `branch` of the pull request that the session was started from, which is then in `worked`. Only the app knows it, and the session has to be stored.
- **`base` of `new`** is the branch that a new worktree starts from, in place of the one that the project is on. It is refused with
  `invalid` when the session gets no new worktree.
- **`sessions.move_to_worktree`** takes the `id` of a stored session, and answers the `root` of its new worktree, the `cwd` in it, its `branch`,
  and `notes`. The worktree starts at the same commit and gets [what is not committed](fork-worktrees.md), the session goes on there under the same `id`, and the folder that it leaves
  stays as it is. An app that has it open gets `sessions.moved`. It is refused with `busy` while a turn or job runs, and with `invalid` for a chat,
  for a session that is in a worktree of its own already, and for one without a message. After a failure nothing has changed.
- **`sessions.fork`** takes `id`, `turn?`, `files?` (`turn` or `now`), and `here?`. The answer's `kind` is `made`, with the new `id`, its `worktree`,
  `branch`, which `files` it has, and `notes`, or `choose`. That comes when the files differ and `files` is left out: nothing is made, and it
  has what `changed`, each path with its lines, or why the files of that turn are `unknown`. This is the question of [`/fork`](fork-worktrees.md#which-files-it-starts-with).
- **`sessions.fork_changes`** takes the `id` of a fork. It answers the `files` that are new in it, each with its lines, the `misfits`, which
  keep all of it from being taken, what is `left_out`, the `branch`, where they go `to`, and `seen`, a token. `sessions.fork_file` takes
  `id`, `seen`, and a `path`, and answers how that file differs.
- **`sessions.take`** takes `id` and `seen` and brings those files. It is refused with `changed` when they are no longer
  the same. `sessions.untake` puts the last ones back. A row of `sessions.list` says `forked_from`.
- **`sessions.export`** takes `id`, `format` (`markdown` or `json`), `thinking?`, and `out?`, a path where there is no
  file, and answers `path` and `bytes`. It goes to the `exports` of the Servo home when `out` is not absolute, and without `out` it is named after the title there. It writes what `servo session export` does.
- **A row has `root`**, by which surfaces group: the main checkout of its repository, as in the
  [sessions screen](sessions-screen.md), or its folder.
- **`sessions.card`** takes `id`, and answers what [the card about a session](mac-app.md#a-card-about-a-session) needs beyond its row: `text` {`from`, `text`}, the start
  of the last answer or message with who said it (`user` or `assistant`), `model` as `provider/model`, `effort`, `context` as a percentage, `cost`, `changes` {`files`,
  `added`, `removed`}, and `jobs`, how many run. What is not known is left out, and `changes` is only known of a session that runs. It counts the files that a command of the session is known to have changed, not what others did in the same folder. What a running command changes counts once it ends. It reads the log, asks the host if there is one, starts none, and does not mark the session as seen.
- **A row has `source`**: `app`, `terminal`, `run`, or `automation`, from the session's `session.created`. It
  is left out for a session that was made before.

### About workspaces

A workspace is such a `root` with what the owner calls it.

| Method | Params | Answer |
|---|---|---|
| `workspaces.list` | none | Each project of a stored session, and each that was named or made, the last used first: `root`, `name`, `icon`, `color`, `trusted`, and `missing` when the folder is gone. `warnings` says why the names could not be read |
| `workspaces.set` | `root`, and `name?`, `icon?`, `color?`, `hidden?`. An empty string goes back to the default, and what is left out stays. The project is one of the list, or a folder that this connection opened with `folders.open` | `{}` |
| `workspaces.create` | `path`, `name?`, and `git` | `root` |

- **`trusted` says that the main checkout has a grant**, not that nothing changed there since, which would take a walk
  of the whole project. `sessions.open` still asks when something did, and about a worktree on its own.
- **A hidden one is left out of the list, with its sessions**, until a session is started there. `sessions.list` still has
  one that runs, and all of them for a `cwd`.
- **A folder that is gone** belongs to the repository that it was in, as a removed worktree does, or stands for itself.
- **`workspaces.create`** makes the folder, runs `git init` there when `git` is `true`, without a commit, and trusts it, since
  it is empty. It refuses what is there already with `exists`, and a path in the Servo home or in a folder that may not be read with `denied`.
  Without `git` it refuses a path inside a repository, since the trust would be for that repository.
- **`workspaces.branches`** takes `folder` and `changes`. It answers the `root` that the calls [about files](#about-files) take, whether there is a `repository`,
  whether the checkout is a `linked` worktree, the `current` branch, and the other `branches`, the newest commit first, each with its `name`, `age`, and whether it
  is only `remote`. One that another worktree is on is left out, and `worktrees` has the `path` and `branch` of each such worktree that is there. With `changes` it also has how many files are `changed`, for a trusted project.
- **`workspaces.switch`** takes `folder` and `branch`, and `new` to make it first. It answers what `workspaces.branches` does. A new branch keeps what is not committed, and a switch is refused
  when something is not. It is refused with `untrusted` for a project that is not trusted, since its hooks run, and with `busy` while a session is at work in that checkout.
- **`workspaces.changes`** takes `folder`, and answers what is not committed there as `changes` does in a session for that [view](visibility.md#diff), so that an app can show it before a session begins. **`workspaces.file_changes`** takes
  the `folder`, one `file` of that answer, and `around`, and answers what `changes.file` does. Both are refused with `untrusted` for a project that is not trusted, and with `invalid` outside of a repository.
- **`workspaces.named`** takes `folder` and at most 200 `names`, and answers the `root` of the project and those that were `found`, each with its `name` and the `thing` that it `is`: a `file` or `folder` with its `path` from the top, a `commit` with its `id`, `title`, `author`, `at`, and how many `files` and lines it `changed`,
  which is missing when git can't say it within 5 seconds, or a `branch` with the `title` and `at` of its last commit, and whether it is `current`, `local`, and `pushed`. A path counts from `folder` or from the top, or is the end of the path of only one file that git doesn't ignore, in a project of at most 20,000 files and folders. What may not be read and what is outside the project is not found. It takes no trust, since it runs
  nothing of the repository, fetches nothing, and reads no file that its config names.
- **`workspaces.references`** takes `root` and the `typed` digits, and answers what `complete` does in a session for a `#`, for a message that starts one. It answers at once with
  what is known, and an app asks again while `reading` is there. A project that is not trusted has none.
- **`workspaces.pulls`** takes `root` and answers `pulls`, the newest one of each branch: `branch`, `number`, `title`,
  `state` (`draft`, `open`, `merged`, or `closed`), and `url`. An answer is kept for 5 minutes, and `refresh` asks again before that. The [`github` plugin](github.md#pull-requests-by-branch) looks them up. It is empty when
  the plugin is inactive there. The answer also has `repository`, as `owner/name`, and with no pull requests `why`: `off`, `untrusted`,
  `no_repository`, `signed_out`, `not_visible` for one that GitHub does not show to this sign-in, or `failed` with the `reason`.
- **`pulls.list`** takes `root` and answers `pulls`, the open ones, at most 100, the one that changed last first. Each has `number`, `title`, `state`, `url`, `branch`, `fork` for one from another repository,
  `base`, `author`, `updated_at`, `comments`, `checks` (how many `passed`, `failed`, and `running`, with the `name` and start of each that failed or runs), and `asks_me`, whether it waits for a review of this login by its name. A request to a team does not count. `more` says that there are others,
  and `repository`, `why`, and `reason` are those of `workspaces.pulls`.
- **`pulls.read`** takes `root` and `number` and answers one of them, whatever its state, [with the rest](github.md#one-pull-request): its text, commits, checks, reviews, comments, files, and artifacts.
  Neither call changes anything at GitHub. Both keep an answer for 1 minute, and ask again before that with `refresh`.
- **`pulls.choices`** takes `root` and answers `people`, the logins that can be asked for a review, and `labels`, or `why` and `reason`. Teams are left out, since the sign-in may not list them.
- **`pulls.change`** takes `root`, `number`, and any of `text`, `label` and `unlabel`, `ask` and `unask`, and `state`, which makes it `draft`, `open`, or `closed`. One that is merged is refused with `invalid`, and a closed one that becomes a draft is open for a moment. `text` has the new text and `was`, the one that it was made from. It is refused with `changed` when
  GitHub has another text now, and with `invalid` when what the owner saw was cut or had something hidden, since saving it would lose that.
  A refusal names the parts that were done before it, and the same call can be made again.
- **`pulls.log`** takes `root` and the `job` of a check, and answers the last 256 KiB of its log without times and colors, the `step` that failed, and `failed_line`. It goes through the redactor.
- **`pulls.face`** takes `root` and a `login` that one of these answers named, and answers the picture of that person as `data_b64` and `media_type`, or neither when there is [none to show](github.md#pictures-of-people).
- **`pulls.rerun`** takes `root` and `job`, and has GitHub Actions run it again.
- **These write with the [sign-in that auto-merge uses](auto-merge.md#logins)**, for a trusted project, and only what the owner pressed ([ADR-0166](../adr/0166-the-app-changes-pull-requests-for-the-owner.md)).
- **Workspaces are kept in `~/.servo/workspaces.json`**, by root, with the fields of a later version kept. `icon` and `color` are
  names that only the app knows, of at most 40 letters, digits, dots, and dashes. It shows the default for one that it doesn't know.
- **No sandboxed command can [write the file](executors.md#macos-containment)**, so that none can give a folder
  the name of another.
- **`workspaces.changed`** follows a change of a name, a look, or a grant to every process that called `workspaces.list`, within
  2 seconds. A session that starts in a new project is told of by `sessions.changed`, whose rows have `root` too.

### About files

These read a workspace for the owner, and save what they edit in it, also before a session exists. They ask no trust,
because nothing of the project runs or reaches a model.

| Method | Params | Answer |
|---|---|---|
| `folders.open` | `path`, which the owner chose in the app | `root`, good for the calls below in this process |
| `folders.trust` | `path`, and the owner's `answer` to what the call before asked | `needs`, as [`sessions.open`](#about-sessions) has it for `trust`. Without it, a session there does not ask. It opens none, so the [first start](mac-app.md#how-it-looks-and-moves) can ask before there is a model |
| `files.list` | `root`, `path?`, `after?` | One folder's `entries`, at most 1,000, folders first, and `more`. Each has `name`, `kind` (`file`, `folder`, or `link`), `bytes`, and `ignored` or `denied` when it is. `after` is the name that the last page ended with |
| `files.find` | `root`, `text`, `by_name?`, `ignored?` | At most 100 `paths` that match, best first, without hidden and ignored ones. With `by_name` they are files alone, hidden ones too, and a match in the name comes before one in the folders. With `ignored` what git ignores comes after the rest, and is named in `ignored` again |
| `files.attach` | `folder`, `path` | A file for a message, as `name`, `path`, and the `content` that `files.read` has. The path is absolute, begins with `~/`, or starts at `folder`, where the session works or would. It answers for any file that its owner names, since the app is theirs, but not for one that [may not be read](terminal-attachments.md#which-paths-may-be-read), and it opens nothing else to the app. A text from outside the folder goes with a message as [lines](terminal-attachments.md#lines-of-a-file), because a session reads none from there. `path` is from the folder on when the file is in it |
| `files.read` | `root`, `path` | `kind` and `bytes`. For a `text`, UTF-8 of at most 4 MiB, also `text`, `lines`, and `sha256`. For a `picture` of at most 32 MiB, `data_b64`, `media_type`, and `sha256`. Else it is `large` or `other` |
| `files.write` | `root`, `path`, `text` of at most 4 MiB, `sha256?` | Saves what the owner edited and answers its new `sha256`. The one given is that of the text that was edited: when the file has another by now, it stays as it is and the answer is `changed`. Without one there may be no file yet. The whole text takes the place of the file at once, with the same permissions |
| `files.watch` | `root`, `paths`, the open folders and file, at most 200. Each call replaces the last | Then `files.changed` with those that changed, within a second. No `paths` ends it |

- **`root` has to be the root of a listed workspace, a folder from `folders.open`, or a worktree of
  either.** A worktree counts only when its own `.git` points back at the repository, since a
  repository can name any folder as its worktree. Any other is refused with `denied`.
- **Nothing outside `root` is read or written.** All of them open each folder on the way, from the top of the disk, one at a time and
  through no link. A link is listed and not followed.
- **What an attachment [may not name](terminal-attachments.md#which-paths-may-be-read) is `denied`** and
  cannot be read or written here either. The opened file is what is checked. Without a session the list is that of
  the owner's config, with the project's own `sandbox.read_deny` added, which can only deny more. When that config cannot be
  read, nothing of the project can.
- **No `git` runs**, since a repository's config can name a program for it to start. Servo reads the
  ignore files itself: those of each folder on the way, `.git/info/exclude`, and the owner's own.
- **It writes nothing.**

### Scripts

What a person can run in a project, for an app that has terminals. Servo reads the files as text, runs nothing of the project, and never starts a script itself. They ask no trust for that reason.

| Method | Params | Answer |
|---|---|---|
| `scripts.list` | `root` | `scripts`, at most 1,000 from the 100 files nearest to the top. Each has its `name`, the `command` to type in `folder`, one line on what it `does`, and the `file` that names it |
| `scripts.set` | `root`, `was?`, `script?` with `name` and `command` | `{}`. It writes one into `.servo/scripts.json` in place of `was`, and without `script` it takes `was` out. A name that is there already, and a file that it can't read, are refused with `invalid` |
| `scripts.try` | `address` of `http` or `https` on this computer, or `invalid` | Whether a server `answers` there within 30 seconds, and whether what it has is a web `page`. It follows no redirect to another computer |

- **The files** are `.servo/scripts.json`, `package.json` (with the package manager of its lock file), `deno.json`, Taskfiles, Makefiles, justfiles, `mise.toml` and the files in `mise-tasks`, `pyproject.toml` (Poe, PDM, Hatch, taskipy, and pixi), `pixi.toml`, `composer.json`,
  the aliases of `.cargo/config.toml`, `Makefile.toml`, `Procfile`, `.github/github-app.yml`, `.conductor/settings.toml`, `.codex/environments`, and the `tasks.json` of VS Code and Zed. Those that Git ignores are left out.
- **A command with characters that can't be seen is left out**, or that turn the order of what is shown, because something else would run than what the owner reads.
- **What only a program can say is left out**, such as the tasks of Gradle, Rake, or nox, since listing them runs code of the project.

### About a session's records

What [`/inspect`](surfaces.md) shows, for a session that runs and for one that is stored.
It starts no host.

| Method | Params | Answer |
|---|---|---|
| `inspect.open` | `id` | `inspect`, a handle, with the `views`, the `rows` with the time and cost of each, and the totals, in the form of a page of type `browser`. The `id` of a command's row ends in `:` and its `call_id` |
| `inspect.read` | `inspect`, `row`, `sheet` (`details`, `records`, `request`, `request_body`, `review`, or `review_body`) | `parts`, as from `page.detail` |
| `inspect.find` | `inspect`, `text` | `rows` |
| `inspect.close` | `inspect` | `{}` |

It shows what was committed when it was opened. The view `Permissions` has each command that was let run, with who did: `You`, `Reviewer`, `Rule`, `Read only`,
`Project edit`, or `Mode`. The terminal's lists only those that somebody was asked about. A process has at most 8 open, and closing a session
closes none.

### Voice

[Voice input](voice.md) for a surface that is not the terminal. It belongs to this process
and to no session.

| Method | Params | Answer |
|---|---|---|
| `voice.status` | none | `state`: `ready`, `not_installed` with the `files`, their sizes, sources, and licenses, `installing` with how far it is, `in_use` by another Servo, `off` when the plugin is, or `unsupported` on a machine without a speech program. `ready` and `in_use` have `holds` when `voice.record` is `hold` |
| `voice.install`, `voice.remove` | none | `{}` when done, with `voice.progress` on the way to installed. The app shows the files and asks the person first |
| `voice.start` | none | `{}`. Then `voice.text` with `settled`, which is added to, and `pending`, which is replaced, and `voice.level`, from 0 to 100 in even steps of decibels, at most 20 times a second, with `loading` until the model can recognize |
| `voice.stop`, `voice.cancel` | none | `stop` settles the last words first. `cancel` drops them, and stops a download, which goes on from there next time |

`voice.warning` says what the person should know while it goes on, a microphone that gives only silence and the
time limit included. `voice.ended` comes last, with the `problem` when the recording could not go on. A process has
one recording at a time and refuses another with `busy`. The settings are read again at each start. Audio stays in
the helper, which reports how loud it is only to `servo rpc`.

**It is only for an app on the same machine.** `voice.*` is refused with `not_available` unless `hello`
had `local_voice: true`, and always when `SSH_CONNECTION` is set. [`servo web`](web.md)
refuses these calls from every page, so a phone that is signed in cannot turn on this machine's microphone.
`voice.start` is for a person's click or key only.

### About GitHub

[Signing in](github.md#signing-in) from an app. Each is refused with `not_available` when the `github` plugin is off.

| Method | Params | Answer |
|---|---|---|
| `github.status` | none | `via`: `servo`, `gh`, or `none`; the `login` when it is known; and `choose_url`, where the owner picks repositories |
| `github.sign_in` | none | `code`, `url`, and `expires_in` in seconds. The app shows the code and opens `url`. A second call ends the first |
| `github.cancel`, `github.sign_out` | none | `{}` |

- **`github.signed_in`** follows a sign-in, with the `login`, or with `failed`: `expired`, `denied`, `unreachable`, or `not_kept`, and the `reason` in words. One that was cancelled, or ended by another, says nothing.
- **`url` is always `https://github.com/login/device`.** Servo refuses any other address from the answer. Beside the code the app tells the owner to enter only one that it shows, since anybody
  can start a sign-in in Servo's name.
- **No sign-in without a place for it.** `github.sign_in` looks at the secret store first, and is refused with `not_available` and the reason.
- **No token is in an answer, an event, or a log.**

### The browser

For an app that has a [browser](browser.md#how-it-is-held-to-this), whose requests all go through a proxy in this process.

| Method | Takes | Answers |
|---|---|---|
| `browser.proxy` | A profile: `project`, or a `server` of a `session`, such as `localhost:5173`. What it may reach: `allow`, `deny`, and the `ports` of the session's jobs, each with its `pid`. `address?`, where an earlier process had the proxy | The name of the `profile`, the `address` of the proxy, which is the same for all, and the `password` by which it knows the profile |
| `browser.keep` | `id`, a session, and what to have `kept`: its `tabs`, each with its `id`, `address`, `title?`, `is_shared?`, `is_driven?`, and `is_shown?`, how many `names` its pages gave, and how many tabs it `opened` | Nothing. The tabs of sessions that are gone are dropped |
| `browser.tabs` | `id` | What was kept, or nothing |
| `browser.lend` | `on` | `{}`. While it is on, and until this process ends, the app has a browser for sessions that it does not have open. One whose command [waits for it](browser.md#which-sessions-have-it) has `wants_browser` in its row of `sessions.watch` |
| `browser.take` | `id?`, a session, the `file` that Chromium wrote below `~/.servo/browser/downloads`, and the `name` that it should have | The `path` that it has now, in the session's `tmp/downloads`, or in the owner's `~/Downloads` without an `id` |
| `browser.projects` | `projects`, the folders of some, and `without?`, sessions that are about to be deleted | For each: the name of its `profile`, `bytes` and how much of them are `cache_bytes`, the `sites` that the owner allowed with `since`, what `config` says of sites with its `file`, the hosts with `cookies`, and `is_unused` when the project has no session but those of `without` |
| `browser.forget` | `project`, `site` | Nothing. The browser asks again before it opens the site, in the project's worktrees too |
| `browser.clear` | `project` | Nothing. The project has [a new profile](browser.md#profiles) from then on, and the old one is deleted |

A second call for a profile takes the place of the first, and its password stays. `browser.refused` says that a page of a `profile` was kept
from a `site`, and `why`: `not_allowed`, `denied`, `nearby`, `not_the_job`, or `chromium`. It comes once for each site, until what the profile may reach changes.

### About agents

The [definitions](subagents.md#definition-files) of the owner and of a project, for a settings page.

| Method | Params | Answer |
|---|---|---|
| `agents.list` | `cwd?` | Each definition that would be found there: `name`, `description`, `model`, `effort`, `read_only`, `worktree`, `limits`, `path`, `scope`, and whether it is `editable` over this connection. `programs` names Claude Code and Codex where they can be agents, each with its `description`. `warnings` names the files that could not be read |
| `agents.read` | `path` from the list, `cwd?` | The same as `agent`, with its `instructions` and a `hash` |
| `agents.write` | `name`, the fields above, `instructions`, `scope` as in [`config.set`](#about-servo), and the `hash` read, or none for a new one | Its `path` and new `hash` |
| `agents.delete` | `path`, `hash`, `cwd?` | `{}` |

- **Only files directly in `~/.servo/agents/`, or in the `.servo/agents/` of a trusted project, are written or deleted.** A
  project's are part of what its trust covers, so a write keeps the trust as `config.set` does, and only when it was in order before.
- **A field that is not among the params stays in the file** as it is, and so do comments and the order. The result is read again before it
  is written, and a file where one field cannot be changed by itself is refused as `invalid`.
- **No link is followed** to write or delete, which is `denied`.
- **A `hash`** that no longer fits is refused with
  `changed`, and so is a new one whose name exists there.
- **No sandboxed command can write the owner's agents**, since the [sandbox](executors.md) denies writes to the whole Servo home.

### About skills

The skills of the owner and of a project, for a settings page.

| Method | Params | Answer |
|---|---|---|
| `skills.list` | `cwd?` | Each skill that would be found there: `name`, `description`, `argument_hint`, who `starts` it (`both`, `owner`, `model`, or `nobody`), `path`, `scope`, and whether it is `editable` over this connection. `warnings` names the files that could not be read |
| `skills.read` | `path` from the list, `cwd?` | The same as `skill`, with its `instructions` and a `hash` |
| `skills.write` | `name`, the fields above, `instructions`, `scope` as in [`config.set`](#about-servo), and the `hash` read, or none for a new one | Its `path` and new `hash` |
| `skills.delete` | `path`, `hash`, `cwd?` | `{}` |

The rules are [those for agents](#about-agents), for `~/.servo/skills/<name>/SKILL.md` and the `.servo/skills/` of a trusted project. Deleting one
removes its `SKILL.md`, and the folder only when nothing else is in it.

`themes.list` has the `folder` of the owner's [theme files](config.md#themes) and the `themes` that change an app's colors: the built-in ones with high contrast, and each
file. Each has its `name`, whether it is `light`, its `path`, and the `page`, `roles`, `code`, and `app` colors that it sets, where a part's color is named like `sidebar.text`. A file that can't be used has an `error` in their place.

### About Agent Plugins and MCP servers

For the settings of an app, over the functions that [`servo plugin`](agent-plugins.md) and [`servo mcp`](mcp.md) use. It
follows their rules, and only names what the terminal can do already. A session that runs has a change after `/reload`.

| Method | Params | Answer |
|---|---|---|
| `packages.list` | none | Each Agent Plugin: name, version, source, commit, whether it is on, what it brings, what was left out and why, the variables it may see, and what waits for the owner: an update, or files that changed |
| `packages.find` | `source`, `name?` of one in a list, and `cwd?` for a folder | `one`, with what the owner would approve and `seen`, a token for exactly that, or `several`, a list to look through. It fetches and runs nothing |
| `packages.find_update` | `name`, `latest?` | `current`, `held`, `too_young`, or `ready`, with `seen` and what differs from the installed version |
| `packages.approve` | `seen`, `variables?` that it may read, and `install_packages?`, whether npm and Bun may be used | `{}`. A token is good once, for the last 8 that were found, and in the same process. Any other is refused with `changed` |
| `packages.set`, `packages.remove` | `name`, and one `setting` of it, or `saved`, whether what its programs saved goes too | `{}` |
| `mcp.list` | `cwd?` | Each server: name, scope, file, whether it is on, waits for approval, or is overridden, whether a sign-in is kept, its definition, and its prompts and resources as last seen. It starts none and reads no secret. Tools are not kept, so they come from `mcp.check` |
| `mcp.check` | The `name` of a server, `definition?` for one that is not saved, `cwd?` | `ready` with its tools, prompts, and resources, or `needs_sign_in`, `needs_approval`, or `failed`, with the problem. It takes 10 seconds at most and saves nothing |
| `mcp.save` | `name`, `definition`, `replace?`, and `scope` with `cwd` as in [`config.set`](#about-servo) | As for `config.set`. One that is there is refused without `replace` |
| `mcp.remove` | `name`, `scope`, `cwd?` | `warning?`, when something of it stays in the keychain |
| `mcp.sign_in`, `mcp.cancel`, `mcp.sign_out` | `name`, `cwd?` | `url` for signing in, which the app opens on this machine. `mcp.signed_in` follows, or says why not |

- **`packages.approve`, `mcp.check`, and `mcp.save` let a program run outside the sandbox**, so an app calls them only for what the person has just seen and clicked.
- **A definition** is an entry of `mcp.servers` in the config. Under `env`, `headers`, and `oauth.client_secret` it also takes `{"given": value}`. The value goes to the
  keychain as `mcp-servers/<name>/<kind>/<key>`, never over another one, and the config gets the reference. It is in no log and no answer, a refusal of malformed parameters included.
  `mcp.check` gives it to the server and does not keep it.
- **What looks like a secret in a definition is hidden** in `mcp.list`. Sent back in the same place, it stays what it was. In another place it is refused.
- **Removing or replacing a server of the owner deletes the values that were given for it.** Those of a project's server stay, since another checkout can use them.
- **A project's server is only written while the project is trusted**, and stays approved for exactly that change. Saving one that waited for approval approves it.

### About widgets

The owner's [widgets](widgets.md), for a settings page. What they show in a session comes over [its connection](#what-the-session-connection-gains).

| Method | Params | Answer |
|---|---|---|
| `widgets.list` | none | Each one: `name`, `state` (`on`, `off`, `changed`, `new`, or `broken` with its `problem`), what it is about, its `place`, and the `facts` of its question. `unavailable?` says why none can run on this machine. It starts none |
| `widgets.look` | `name` | What the owner has to know before it is on: the `lines` of the question, the program or what changed in it as `sections`, and the `digest` of these files. It is tried first, without its sites |
| `widgets.turn_on` | `name`, `digest`, `without_messages?` | `{}`. Files that no longer have that digest are refused |
| `widgets.set` | `name`, `on?`, `place?` | `{}`. One that is new or changed is turned on only with `widgets.turn_on` |
| `widgets.remove` | `name` | `{}`. Its files and what it saved are deleted |

A change reaches every session that is open. None of these can be called from a command of the model, except `widgets.list`.

### About memories and reflection

What `/memory` and `/reflect` show and do, for all projects that an app has open at once. `cwds` are folders in them. One that is not trusted is passed over, and what comes from a session or a project has known secrets taken out.

| Call | It gets | It gives |
|---|---|---|
| `memories.list` | `cwds` | The `memories` of these projects and those for every project, each with its words, who saved it, when, whether it is `important`, and what it is now as `seen`. Beside them those that wait for the owner, as `waiting` |
| `memories.change` | `name`, `cwd?` or `everywhere`, `to`, `seen?` | `{}`. `to` is to `approve`, `decline`, `edit`, `mark`, `move`, `remove`, or `undo` it, or to have it `ask` once more. When `seen` is not what is there, nothing changes. `undo` with `learned` only takes back what reflection changed. Text with a secret that Servo knows is not saved, and a memory that holds one is not edited this way, since the app has it without the secret |
| `reflection.read` | `cwds` | The owner's settings, what today cost, the suggestions that wait and were accepted, how many come `later`, what changed in the memories, and the sessions that were read |
| `reflection.suggestion` | `cwd`, `id` | One with its exact change for each file, its evidence, the steps of a workflow, the [places](reflection.md#where-an-accepted-change-goes) it can go to, and what it is now as `seen` |
| `reflection.decide` | `cwd`, `id`, `decision`, `seen?` | Where it went, as `made`. `decision` is to `accept` it at a place, which needs `seen`, to `decline` or `edit` it, or to `take_back` what was decided |
| `reflection.pull` | `cwd`, `branch` | The pull request that Servo opened for the branch |
| `reflection.review` | `cwd`, `id`, `session` | `{}`. A session with the purpose `reflection-review` is about this suggestion now |

The settings are written with `config.set`. None of these can be called from a command of the model.

### About automations and workflows

The owner's [automations](automations.md), as `/automation` has them, and the [workflows](workflows.md) that a session could start.

| Call | It gets | It gives |
|---|---|---|
| `automations.list` | none | Each one: `name`, what it is `about`, `when` it runs, its `state` (`on`, `off`, `changed`, or `broken`), `why` it is off, the runs that work now, the `last` one, the `next` times, and what it cost `today`. Beside them what all of them cost today, and the limit |
| `automations.read` | `name` | One in full: its task or workflow, its scripts, its limits, the last runs, and the `facts` of its page without the parts that stand apart |
| `automations.of` | `session` | Which automation started a session, what set it off, and the title of what was found. Empty for one that the owner started |
| `automations.news` | none | How many runs ended since this was last asked, as `ran`, and how many of them are `unfinished`. It is told once, to an app or to a terminal that starts, whichever is first. Runs that the owner started do not count |
| `automations.look` | `name` | The page that the owner has to see before it is on, the hosts that it did not reach before, and the `digest` of all of it |
| `automations.turn_on` | `name`, `digest?` | What happens next, as a sentence. One that is not what was approved needs the digest of what was looked at |
| `automations.create` | `task`, `cwd`, `start`, `worktree?`, `cost_micros?`, `turn_on?` | The `name` of the new one. `start` is a time (`cron`, `every`, `once`), new commits of a branch (`git`), `files` that change, or something on `github`, in the repository of `cwd`. With `turn_on` it is approved as the owner filled it in, and the answer has what happens next in `says`, or in `trouble` why it is saved and not on |
| `automations.turn_off`, `automations.remove` | `name` | `{}` |
| `automations.run` | `name`, `past_limits?` | `started` with the session, or `full` with why, when a limit of the day is in the way |
| `automations.test` | `name`, `digest?` | What its checks find now, and which of it is new. It starts nothing. A script that is not approved needs the digest |
| `workflows.list` | `cwds?` | Each one of the owner and of these folders that are trusted: `name`, `about`, `inputs`, `limits`, its first `steps`, its `folder`, when it was last used, and what is wrong with its file |
| `workflows.read` | `name`, `cwd?` | One with the `plan` of its steps, its files, and its past runs |

A command of the model can list and read them, and none of the others. What is returned has secrets taken out. A workflow is started as the owner would type it, as `/<name>` in a session.

### About Servo

Each takes `cwd` where the answer depends on the project.

| Method | What it does |
|---|---|
| `config.list` | Every setting as `/config` has it: `about`, `kind`, `default`, what the owner's config has `set`, what it is `overridden` by, and when a change applies. A config of the project at `cwd` that cannot be read is in `warnings`, and one that is not trusted is left out |
| `config.app` | How much of a conversation the owner wants apps to show: `bash_verbosity` and `transcript_verbosity`. With `cwd`, also the `permission_mode` that a new session there starts in |
| `attention.read` | What waits for the owner without an open session: how many `memories` to approve, and how many `suggestions` of [reflection](reflection.md) for the project at `cwd`. What is turned off has none, and neither has a project that is not trusted |
| `config.set`, `config.unset` | Take a `key`, and a JSON `value` to set. Nothing is written that Servo would refuse to read |
| `providers.list`, `providers.presets`, `providers.check`, `providers.add`, `providers.set_key`, `providers.reviewers`, `providers.remove`, `providers.test` | As [provider setup](provider-setup.md). `check` tries a provider and saves nothing. `set_key` gives the configured provider `name` another `key`, and keeps it only once the provider takes it. `reviewers` lists the models that [could check commands](provider-setup.md#who-checks-commands), with who would receive them: for a `setup` that is not added yet, or beside the default model. The key is `"none"`, `{"env": name}`, or `{"given": key}`. A given key goes to the keychain, and is in no log and no answer, a refusal of malformed parameters included |
| `models.list`, `models.set_default` | Each provider's models, asked for again with `refresh`, and the model of new sessions, saved as `provider/model` with its effort. A provider that is not configured is refused |
| `prompts.list`, `prompts.add` | The prompt history that the terminal shares, at most 1,000, the newest last |
| `usage` | What sessions used, by day and model, for all of them or the project at `cwd`. It reads every log, so it can take seconds |
| `storage`, `storage.trim` | As [`servo storage`](storage.md). With `preview`, trimming removes nothing. A session is deleted whole only when `delete` names it |
| `doctor` | The checks of `servo doctor`, each with its `id`, `status`, `summary`, and `hint` |
| `changelog` | The releases up to this version, each with its `version`, `date`, and entries: `kind`, `headline`, `text`, and `breaking` |

What these save is the owner's config, whatever a project says. `providers.list` and `models.list` take a `cwd` to read the config as a
session in that folder does.

**`config.set` and `config.unset` take `scope`**, `user` when left out, or `project` for the `.servo.json` at the
project's root. That one:

- **is refused with `untrusted`** for a project that is not trusted, and with the usual config error for a key that a
  project may not set or a value that is looser than the owner's. Nothing is written then.
- **keeps the project trusted.** Servo compares the project's digest with the trusted one just before it writes, and
  stores the new digest only when its own change is all that differs. Otherwise the next start asks, as after any edit.
  This is for an owner who edits in an app. A write by a command in a session still ends trust
  ([ADR-0109](../adr/0109-an-edit-in-an-app-keeps-trust.md)).
- **approves an MCP server** that it adds or changes, for that exact definition. A change to a part of one that was not approved
  leaves it so, since the owner has not seen the rest.
- **takes the whole key path** of the setting, and is refused for a command that the model ran, as is `servo rpc` itself.

## The conversation as blocks

A session's log says what happened: a request was sent, a command ended, an agent reported. What a
person reads is something else: a reply, commands that belong together, a note that a turn was
stopped and why. The rules between the two move from the terminal into the host, so every surface
shows the same conversation.

| Method or notification | Holds |
|---|---|
| `session.view.open` | `limit?` (200 blocks). Answers the newest `blocks`, whether there are `older` and `newer` ones, the messages that wait in `queue` and `unsent`, the open questions before the first block in `waiting`, and a `position`, the last event |
| `session.view.history` | One of `before`, `after`, or `around`, as in `sessions.read`, or none for the newest, and `limit?`, at most 1,000. Refused before `session.view.open` |
| `session.view.block` | One block, whole. A block with an ID that is known replaces it |
| `session.view.text` | A block's `id`, the `part` it adds to (`markdown`, `command`, or the `output`'s `end`), and what to `add`, while something is being written |
| `session.view.removed` | The `id` of a block that is not part of the conversation after all: a reply that is asked for again, or a command that never started |
| `session.view.queue` | The messages that wait now, as in the answer to `session.view.open` |
| `session.view.plan` | How the [plan](plans.md) stands: its `state`, title, tasks, and files. The last one says `completed` or `ended`. A plan that is open is also `plan` in the answer to `session.view.open` |
| `session.view.close` | Nothing more is told, and `session.view.history` is refused again |
| `session.view.agent` | A change to the blocks of an agent that is open: its name as `agent`, and as `change` one of `block`, `text`, `removed`, and `queue` with what those hold |

| Field of every block | Meaning |
|---|---|
| `id` | `<seq>.<place>`: the event that starts it, and its place among the blocks that this event starts. For a reply, a thought, and a command that event is the request. It is the same live, after a resume, and when read from the log. `around` also takes a `seq` alone |
| `order` | A number that says where it stands. It never changes. Numbers can have gaps |
| `kind`, `turn`, `at` | What it is, its turn, and when it began |
| `state` | `live` or `done`. A `done` one can still change, such as the `counts` of a command |
| `seq` | The first and last event it was made from, once they are in the log. An inspector finds the events with it |
| `text` | A plain line that says what it is. A surface that does not know a `kind` shows this |
| `folds`, `counts` | Whether it may be folded together with its neighbors, and what it adds to their one line, such as 1 command. `counts.memories` says how many [memories](memory.md#in-the-transcript) were loaded, saved, and so on |

| Kind | Holds |
|---|---|
| `user` | What the owner sent: its `message`, the `files`, resources, and issues that it names, each with its `kind`, skills and agents by name, and whether it steered. For a slash command that started something, `command` says what and how it stands now, by its `kind`: `critic`, `auto_merge`, `goal`, or `workflow`. It has no `msg_id` when the command sent the model nothing. `handed_off` is what was typed after `/handoff`, on the message that it wrote |
| `outside` | A message that is not the owner's, and who sent it. It is never drawn as the owner's words |
| `skill` | A skill that the agent loaded, by name |
| `reply` | Markdown, and in `cut` why it stops short, when it does |
| `thought` | Markdown, the time it took, and its tokens |
| `command` | The description, the command, its folder and shell, its state in `ran` (`writing`, `waiting`, `running`, `ok`, `failed`, `stopped`, `refused`, or `job` when it goes on in the background), exit code, time, the first and last lines of its output, whether there is more, and the Servo commands it ran. `problem` says why it was refused or could not start |
| `shell` | A `!` command, as `command` |
| `agent` | An agent that ended, how, and what it said. One that starts is in the `counts` of the command that started it |
| `hook` | What a hook gave the model, and which hook |
| `question` | The request's ID, what is asked, a line of warning, the choices and whether they are all there is to answer, whether it takes an answer in the owner's `own_words` instead of one, the [page](automations.md#making-one) that has to be read first, the [questions asked together, the recommended choice, the previews, and whether it waits](questions.md), and later how it ended: `answered`, `declined`, `cancelled`, or `withdrawn`. Not what the owner answered, which the [log holds only for one that waited](protocols.md#event-schema) |
| `permission`, `sandbox` | The request's ID, what is asked, the agent and shell behind it, and later the answer. Who gave it is `user`, `policy`, or `hook` |
| `grant` | The request's ID, what a job asks for (`listen`, with its `ports` and `command`), the agent behind it, and later the answer and who gave it |
| `note` | A change of model, effort, mode, budget, or name, a compaction, a wake, a plan, a goal, a permission, a job, another session, or anything else, as `about` says, with a line of text. An app takes an `about` that it does not know as `other` |
| `warning`, `failure` | The text, its hint, and whether it can be tried again. A failure of the model has its `cause` too, which is the [`error_kind`](protocols.md#event-schema) of the log: `invalid_key`, `quota`, `rate_limit`, `overloaded`, `connect`, `context_length`, `no_model`, or another word that an app treats as unknown. With it come the `provider` and `model` it is about. A budget is no failure: the `turn_end` says in `stopped_by` that a `limit` stopped the turn |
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
- **An agent's own conversation** comes the same way: `session.view.open`, `session.view.history`, and `session.view.close` take
  an `agent`, by the name that `session.state` lists it by. Any number of them can be open beside the session's. An agent that
  has ended is read from its log. `session.agent.closed` says that nothing more changes, right after the answer for one that has
  ended. Its blocks can be read until the app closes them, and it is opened again when it is put back to work.
  A `user` block there is its task or a message to it, from the session that started it or from the owner.
  `session.output.read` takes the `agent` too, since `saved` is an event of that agent's log.
- **A change to an agent's blocks has a notification of its own**, since a block of the session can name an `agent` itself.
- **A change to a block that a client has not loaded is ignored** by the client: its `order` is
  before the oldest it has. The block arrives as it is then when the client pages back.
- **Folding is the surface's.** Neighbors that say `folds` become one line, made from their
  `counts`. When one fails, its `folds` turns false and the fold closes up around it. A surface that
  shows everything ignores both fields. `tui.transcript_verbosity` is the terminal's setting, and `app.transcript_verbosity` the apps'.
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
- **The terminal does not use blocks**, by [the owner's decision](../adr/0138-the-terminal-keeps-drawing-from-events.md). It draws what blocks leave out, such as the colors of a
  command's output and the output saved in a file, so it would read the events beside them, and it would not be faster. Both
  share the lines of text that say what something was (`protocol/src/telling.rs`), and a test on each side holds them to the same
  words for the logs of every release (`core/tests/fixtures/said`).

## What the session connection gains

| Call | Why |
|---|---|
| `output.read` | A command's full output, in ranges, up to the end of a line. `seq` is the `saved` of the block's output, which only one that is complete has. The terminal reads the file itself today |
| `blob.read` | An attached file or an image, to show it, in parts of 2 MiB |
| `present` | `as`, `surface` or `preview`, `in_view`, whether the owner has it in view, `on_lost?`, what its loss means, and `reopens?`, whether it opens the session again when the host has ended. A client that becomes a surface gives its `env` as in `hello`. The terminal reports its focus with it. An app calls `sessions.present`, which also reaches a session that took the place of this one |
| `send_id?` in `send` and `steer` | An ID the client made. A second message with it is not sent, and gets the answer of the first, also after the session was closed. The message has it as its `queue_id`, in the log, in the queue, and in its block. Its files have to be uploaded again |
| `turn.retry` | [Goes on with the newest turn](protocols.md#session-connection), which failed, from what the log has and without a new message, with the model and settings chosen by then. Refused with `busy` while a turn runs, and with `not_available` when the newest turn did not fail. To compact first, an app runs `/compact` with `slash.run` |
| `permission.covers` | Takes the `permission_id`, which `item` of it, and a `glob`. Answers whether the glob `covers` it, by the rules that will use it, or the `problem` with the glob. An app does not match globs itself |
| `answer` to a question with choices, in the owner's own words | `context` without a choice, where the question says `own_words`. The model hears that none was chosen, and the words |
| `excerpts?` in `send` and `steer` | [Lines of a file](terminal-attachments.md#lines-of-a-file) that the owner selected |
| `servers.give` | `servers`, the MCP servers of this client, in place of the ones given before. The answer has `waits` when a turn has to end first, and what came of each: its `command`, or why it is left out |
| `budget.set` | `cost`, what this session and its agents may cost in all, or `null` for none. It takes the place of `budgeting.limits.cost` for this session, and its log keeps it for a resume. Only a surface can call it, never the agent |
| `jobs.list`, `jobs.log`, `jobs.stop` | The commands that run in the background, the end of what one printed, and an end to it. The terminal has `/jobs` for the same, which is a page and shows a job and its log apart |
| `workflow.read`, `workflow.step`, `workflow.repair`, `workflow.stop`, `workflow.resume`, `workflow.save` | The newest run of a workflow in the session: its plan, each step and entry with how it stands, and what it cost, then one step in full. A failed step can run again or be skipped. `activity.workflow` says that one runs and where it is, and a `note` has `workflow` when it is a line about one |
| `widgets` in `hello`, `widget.press`, `widget.page` | Whether this client draws [widgets](widgets.md). It then hears what they show with each change, and can press a button. A page has only its title, its command, and a `version` there. `widget.page` reads its rows |
| `warnings` in the answer to `open` | What startup had to say. `sessions.open` gives the same ones for a session that it starts, so an app shows them once |

`output.read`, `blob.read`, `present`, `send_id`, `servers.give`, `turn.retry`, `permission.covers`, answers in the owner's own words, `excerpts`, `budget.set`, `jobs.*`, and `warnings` are built. It has the rest already: `complete` finishes files and the arguments of slash commands, `changes.*` and `spending.*` answer
what changed and what it cost, and `ui.progress` says how far something is.

A surface that shows every slash command implements `ui.print`, `ui.warn`, `ui.ask`, `ui.pick`,
`ui.page`, `ui.aside`, `ui.switch`, `ui.submit`, and `ui.progress`. One that can set up a provider also answers `ui.provider`.

A surface that shows [canvases](canvases.md#between-a-session-and-a-surface) says `canvases` when it opens a session, and answers
`canvas.draw` and `canvas.look`. A note about one has its name in `canvas`. It can show the [views of MCP servers](canvases.md#what-is-kept) too, which a note has as `mcp_view`.

## Over SSH

`servo --on <machine>` shows a session of another machine in the terminal of this one. The machine is
whatever `ssh` takes, so its config says who connects and how. There is no server, port, or login of
Servo's own, and both machines need Servo.

- **The terminal starts `ssh <machine>` with `servo rpc`** in a login shell, with `~/.local/bin` added to
  `PATH`, since a shell that is not one mostly finds neither `servo` nor a provider's key. `ssh` may ask
  for a passphrase before anything is drawn. `Ctrl+C` in the session does not reach it. Three minutes
  without an answer from the other Servo end the attempt.
- **The terminal keeps its own drawing.** It opens the session with `sessions.open`, takes what is said about
  it out of its handle, and gives it to the client of a session on this machine, unchanged. That client's
  `hello` is answered here, `present` and `leave` become `sessions.present` and `sessions.close`, and
  `sessions.moved` is told as the session's own switch to another.
- **Both have to speak alike.** The versions of both protocols are compared, and the message says which
  Servo to update. The version of Servo itself may differ.
- **What belongs to the terminal is this machine's:** the theme, `tui.*`, keys, the clipboard, voice input,
  notifications, and files that are pasted or attached. What may be attached follows the config here.
- **Everything else is the other machine's:** the folder, config, trust, permissions, keys of
  providers, and commands. A setting that is not the terminal's is written there. A folder is one there:
  a relative one starts at the home there, and one below the home here means the same below that one.
- **No path of the session is read here.** A folder with the same name can be on both machines. The end of a
  long output comes from the log, the branch from `workspaces.branches`, and a file of `/diff` opens in no
  editor.
- **A connection that is lost leaves the session**, as `/detach` does (`on_lost`). `ssh` notices one that
  is dead within 30 seconds.
- **The terminal then connects again by itself.** It says so above the prompt and counts down: 1 second, then
  twice as long each time, 30 at most. `Enter` tries at once. What was typed stays, and lines that wait are
  not sent before. The session is opened again by its ID and read as it is by then.
- **A try by itself asks for nothing** (`BatchMode`), since the terminal is being drawn on. If `ssh` would
  have asked, for a passphrase or about the machine's key, it says so and waits. `Enter` then gives the
  terminal to `ssh` for the question. `/detach` and `/quit` both leave the session running.
- **It stops trying** only when the machine answers and the session cannot be opened there, for example since
  its Servo is another one now. The terminal then ends with the reason.
- **`-r` opens the newest session there**, or one by its ID or title. `--cwd` starts one, and the project is
  trusted by the same question. `--fork`, `--agent`, `--read-only`, and `--simple` are refused, as are
  `/provider`, `/import`, and `/update`, which would act on this machine.
- **Without either it opens the list of the sessions there**, of every project, under `Sessions on <machine>`.
  `/sessions` over a session shows the same list as on that machine, with its project first. Search, preview,
  a new session, and everything else in the list act there, and so do `/usage` and `/storage`. An export is a
  file there, in the exports folder unless a path there is given. The list reads the projects from the
  rows, so a folder that is typed for a new session is only checked when it starts. If the connection is
  lost while there is only the list, that connects again too.
- **`servo session ls --on <machine>`** prints the sessions of every folder there, with `--running`,
  `--archived`, `--limit`, and `--json` as here. It is refused for the agent, as every use of `--on` is.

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
without it (`connection/piece_passed_on` and `connection/piece` in `core/benches/connection.rs`), so it adds 16 µs.
The other rows are not measured yet.

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F157`.

| Area | Cases |
|---|---|
| Process | `bye`, a closed input, and a kill, each with a turn running; two apps and a terminal on one session; refused for the agent; over a pipe that is slow |
| Sessions | List, watch, read, open, new, close, stop; a first prompt that moves the session, with calls under way; an answer from a preview leaves `on_ask_detached` running; each `needs` and its reply; a project that changes between the question and the reply; a delete with an old token; an archived session |
| Forks and exports | Each answer of `sessions.fork`; `sessions.take` shown, confirmed, refused after a change, and undone; an `out` that exists |
| Branches | Listed for a folder that may be read; switched and made; refused without trust, with changes, and while a session works there; a session moved with what is not committed |
| Workspaces | Named, renamed, and back; two processes; an unknown icon; a folder that is gone; a command that tries to write the file |
| Files | A folder of 100,000; ignored and denied; a link out, and a file swapped for one while it is read; a root that nobody chose; not UTF-8; watching while Git switches a branch |
| Records | Each sheet against the terminal's `/inspect`; a session that runs; a hash that does not match |
| Failures | Each `cause`; `turn.retry` after a fixed key, a restart, and a second failure, with every message in the log once; refused in each case |
| Voice | Each status; two processes; the helper killed; a closed input while it records |
| Pull requests | Each `why`; more than 100 open; one with no checks, 300 files, and a comment on a line that is gone; a number that does not exist; neither call sends a request that writes |
| Servo | Each method against the command it stands for, with the same result; a key that is in no log |
| Blocks | Every kind; a fold whose first, middle, and last member fails; a block replaced, loaded and not; the same IDs live, after a resume, and read from the log; a call that is still being written; paging both ways and around a search result, with an agent that started 5,000 messages back; an unknown kind; the recorded sessions through the terminal's own code and through blocks, with the same result |
| Types | `task app:test`: a sample of every form of every type, full and with only what is required, and a recorded conversation (`core/tests/fixtures/app/`), checked by TypeScript |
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
  version says otherwise. Scripts have `servo run` and `servo session send`. The [SDK for agents](agent-sdk.md) speaks it for a developer's program, with a few methods of its own.
- **Serving a network port.** That is the [web interface](web.md).
