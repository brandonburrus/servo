---
type: Technical Spec
title: servo rpc
description: "The planned servo rpc command: one process that an app in any language starts and talks to, for every session, the conversation as finished blocks, and what an app would otherwise read from Servo's files."
tags: [spec, tech, protocol, surfaces]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# servo rpc

**Status**: Draft for review, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F157`) · **Decisions**: [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

The [session connection](protocols.md#session-connection) lets another process drive one session. An app
needs more than that: it has to find sessions, start them, ask about trust, and turn a session's events into
the conversation a person sees. Today all of that is Rust code in the command line and the terminal's crate.
A Mac app, a web interface, and a Linux app would each write it again.

`servo rpc` does it once. An app starts it, writes requests to its input, and reads answers and events from its
output. It never opens a socket, tests a lock, or reads a file of Servo's.

```
app  <-- JSON-RPC over stdin and stdout -->  servo rpc  <-- session connection -->  a host for each session
```

## The process

- **One `servo rpc` serves a whole app**, with any number of sessions. It holds no session itself. Each runs in
  its own [host](detached-sessions.md), so a `servo rpc` that crashes stops no work. The app starts another and
  opens the same sessions again.
- **It is a client like any other.** The terminal and an app can have one session open at once.
- **When its input ends** after `bye`, the app left on purpose, as with `/detach`. Without `bye`, each open
  session treats it as a [lost terminal](detached-sessions.md#when-the-terminal-is-lost).
- **Standard error is for people**: one line for a fatal problem. Nothing there is part of the protocol.
- **Over SSH** it works the same: `ssh host servo rpc`. That is how `F137` is meant to attach. A file path in an
  answer is then a path on that machine.
- **Refused for the agent** (`SERVO_BASH`), since whoever holds it can approve commands.

## Messages

JSON-RPC 2.0, one message on each line, with the line and piece limits of the
[session connection](protocols.md#session-connection). Both sides can call. The first call is `hello`:

```json
{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol":1,"client":{"name":"servo-mac","version":"0.15.0"}}}
{"jsonrpc":"2.0","id":1,"result":{"protocol":1,"version":"0.15.0","home":"/Users/me/.servo"}}
```

- **The number changes only when it must**, by the rule of
  [versions and updates](detached-sessions.md#versions-and-updates). It is apart from the session connection's.
- **A session's own calls keep their names and shapes**, with `session.` in front and the session named in
  `params`: `session.send`, `session.interrupt`, `session.answer`. So do the calls a host makes to its client:
  `ui.ask`, `ui.pick`, and the rest arrive with `session`. `servo rpc` passes both on without reading them.
- **The types are generated for other languages** from the schema that is checked in today. For that the schema
  gains a name for each event and block, the side that calls each method, and the envelope and error shapes.

### About sessions

| Method | Params | Answer |
|---|---|---|
| `sessions.list` | `cwd?`, `archived?`, `after?`, `limit?` (200) | `sessions`, `more`. Each has what `servo session ls --json` gives, and `state`, `line`, `agents`, and `since` when it runs |
| `sessions.watch` | none | `sessions` that run now. Then a `sessions.changed` notification with those that `changed` and the IDs `removed`, within 2 seconds of a change |
| `sessions.open` | `id`, or `new` {`cwd`, `model?`, `effort?`, `mode?`, `worktree?`}, and `answers?` | `session`, `warnings`, or `needs` |
| `sessions.close` | `session` | `{}`. Leaves it running, as `/detach` does |
| `sessions.stop` | `session` | `{}` |
| `sessions.search` | as `servo session search` | The same results |
| `sessions.archive`, `sessions.unarchive`, `sessions.keep` | `id` | `{}` |
| `sessions.delete` | `id`, `confirm?` | Without `confirm`, what would go and what stays, with a token. With that token, `{}` |

**`needs` is a question the app has to ask first.** The app shows it and calls `sessions.open` again with the
reply in `answers`:

| `needs` | Holds | Reply |
|---|---|---|
| `trust` | The project's root, the files that ask for trust, and a digest of them | `trust`: `true` or `false`, with the digest. A digest that no longer matches asks again |
| `provider` | That no model is configured | None. The app sets one up with `providers.*` |
| `stop_old` | A host too old to talk to, its version, and what it is doing | `stop_old`: `true` |
| `locked` | The process that holds the session, when it is not a host | None |

### About Servo

| Method | What it does |
|---|---|
| `config.list`, `config.get`, `config.set`, `config.unset` | As `/config`, with each value's source and when a change applies |
| `providers.list`, `providers.presets`, `providers.add`, `providers.remove`, `providers.test`, `models.list` | As [provider setup](provider-setup.md). A key in `providers.add` goes to the keychain, and is in no log and no answer |
| `prompts.list`, `prompts.add` | The prompt history that the terminal shares |
| `usage` | As `servo usage --json` |
| `storage`, `storage.trim` | As [`servo storage`](storage.md) |
| `doctor` | As `servo doctor --json` |

## The conversation as blocks

A session's log says what happened: a request was sent, a command ended, an agent reported. What a person reads
is something else: a reply, three commands folded into one line, a note that a turn was stopped and why. The
rules between the two move from the terminal into the host, so every surface shows the same conversation.

| Method or notification | Holds |
|---|---|
| `session.view.open` | `limit?` (200 blocks). Answers the newest `blocks`, `more`, and a `position` |
| `session.view.history` | `before` (a block's ID), `limit?` |
| `view.block` | One block, whole. A block with an ID that is known replaces it |
| `view.text` | A block's ID and text to add to it, while a reply or an output is being written |
| `view.gone` | IDs that are no longer part of the conversation, as after a message was taken back |

Every block has `id`, `kind`, `turn`, `state` (`live` or `done`), `at`, and the `seq` of the first and last event
it was made from, which is how an inspector finds the events behind it.

| Kind | Holds |
|---|---|
| `user` | What the owner sent: its text, files, skills by name, whether it steered, and where it came from |
| `reply` | Markdown, and how it ended when that was not the ordinary way |
| `thought` | Markdown, the time it took, and its tokens |
| `command` | The description, the command, its folder and shell, state, exit code, time, the first and last lines of its output, and whether there is more. An MCP call has the server and tool, and a Servo command its name |
| `group` | The IDs of the commands, thoughts, and skills that belong together, and one line that sums them up |
| `shell` | A `!` command, as `command` |
| `agents` | Agents that started or ended, with how each ended and what it said |
| `question`, `permission`, `sandbox` | What is asked, the choices, and later the answer and who gave it |
| `note` | A change of model, effort, mode, or name, a compaction, a wake, a restore, with a line of text |
| `warning`, `failure` | The text, its hint, and whether it can be tried again |
| `turn_end` | How the turn ended, its time, tokens, and cost |

- **Blocks carry meaning and no layout**: Markdown as written, never colors, widths, or marks. Each surface draws
  them its own way. [DESIGN](../DESIGN.md) stays the terminal's.
- **`group` leaves the choice to the surface.** Every member is sent too, so one that shows everything ignores
  groups. `tui.transcript_verbosity` stays the terminal's setting.
- **Every block has `text`**, a plain line that says what it is. A surface that does not know a `kind` shows that.
- **Changes are sent as hunks**: each file with its status and its lines, each line with its kind and its old and
  new number. [`/diff`](visibility.md) uses the same form for every view.
- **The raw events stay available** with `session.open`, for the inspector and for scripts.
- **The terminal uses blocks too** once it is a client of a host. Until then both exist, and one set of recorded
  sessions is run through both and has to agree.

## What the session connection gains

| Call | Why |
|---|---|
| `complete` | Finishes an `@` file, a skill, a slash command, and a command's arguments. Files and skills were planned for `F136` |
| `output.read` | A command's full output, in ranges. The terminal reads the file itself today |
| `blob.read` | An attached file or an image, to show it |
| `ui.progress` | What a long slash command such as `/compact` is doing. It is dropped today |
| `warnings` in the answer to `open` | What startup had to say |
| `view.*` | The blocks above |

A surface that shows every slash command implements `ui.print`, `ui.warn`, `ui.ask`, `ui.pick`, `ui.page`,
`ui.aside`, `ui.switch`, `ui.submit`, and `ui.progress`.

## Security

- **`servo rpc` is the owner.** It can approve commands, read every session, and change config. It accepts only what
  comes over its own input, and opens no port.
- **An app that lets others in has to guard the door itself**, as the web interface does (`F71`).
- **Nothing it answers holds a secret**: text is redacted before it leaves a host, and a key can be set and never
  read back.
- **Limits**: 64 sessions open at once, 16 calls waiting for each session. Past that a call is refused and can be
  tried again.

## Failure modes

| What happens | What the app sees |
|---|---|
| A host crashes | `session.ended` with the reason. The app offers to open it again |
| The app is slow | Pieces of text are dropped and the block is sent whole later, by the rule for a [slow client](detached-sessions.md#the-connection) |
| A line that is not JSON, or is too long | An error answer, and `servo rpc` ends with exit code `2` |
| The protocol numbers differ | `hello` answers with both versions, and everything but `bye` is refused |
| Servo's home cannot be read | `hello` fails with the reason |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| `servo rpc` started to `hello` answered | p95 at most 100 ms | End-to-end test |
| `sessions.list` with 2,000 stored sessions | p95 at most 300 ms | Criterion bench |
| Opening a stored session of 10,000 messages to its newest 200 blocks | p95 at most 400 ms, the host's start included | End-to-end test |
| Added to each piece of a reply, against the session connection alone | p95 at most 2 ms | Criterion bench |
| Memory with 10 sessions open | At most 40 MB, the hosts left out | End-to-end test |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F157`.

| Area | Cases |
|---|---|
| Process | `bye`, a closed input, and a kill, each with a turn running; two apps and a terminal on one session; refused for the agent; over a pipe that is slow |
| Sessions | List, watch, open, new, close, stop; each `needs` and its reply; a project that changes between the question and the reply; a delete with an old token; an archived session |
| Servo | Each method against the command it stands for, with the same result; a key that is in no log |
| Blocks | Every kind; a group that grows; a block replaced; a message taken back; history across a compaction and a resume; an unknown kind; the recorded sessions through the terminal's own code and through blocks, with the same result |
| Types | Swift and TypeScript types generated and compiled; every recorded message decoded in both; an unknown event, block, and field |
| Limits | The 65th session; the 17th call; a line of more than 1 MiB; a slow reader |

## Decisions

| Decision | Why |
|---|---|
| One command, `servo rpc`, for everything an app needs | The owner's choice, in place of one command that opens a session and another that watches them |
| Standard input and output, not a socket or a port | Nothing to find, guard, or clean up, and it works through SSH |
| It passes session messages on unread | One contract for a session. A new call needs no change here |
| Blocks are made in the host | The rules were in the terminal only, and three more surfaces would each have their own version |
| Blocks carry a plain line of text | A new kind does not break an app that is a version behind |
| The block rules live in core and their types in the SDK | The SDK is MIT and holds what plugins need. The rules are Servo's own |

## Out of scope

- **A public, stable API for other people's programs.** The protocol is for Servo's own apps until a version says
  otherwise. Scripts have `servo run` and `servo session send`.
- **Serving a network port.** That is the web interface (`F71`).
