---
type: Technical Spec
title: Messages between sessions
description: "The session command: how one session asks, messages, and waits for another, the & mention, whose limits hold after a message, and how an exchange ends."
tags: [spec, tech, sessions, tui, permissions]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# Messages between sessions

**Status**: Built. The owner approved the [mock](https://claude.ai/artifact/4jU8UmfVXCrRCFr3vFPuii) and most of the [texts for the model](#what-the-model-reads) on 2026-12-31 · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F231`) · **Decision**: [ADR-0172](../adr/0172-sessions-can-ask-and-message-each-other.md)

Two sessions of one project often need something from each other: a decision that one of them made, or word that a shared type has changed. The model of
one can ask another session, send it a message, and wait for it. An [agent](subagents.md) works for the session that started it. These sessions are equals, which the owner started.

## The `session` command

```
session ls [--all]
session ask <id> "<question>" [--all]
session send <id> "<message>" [--all]
wake <id>
```

| Command | What it does |
|---|---|
| `session ls` | Lists the other sessions of this project: ID, title, branch, state, and how many tokens the conversation has. The state is `working`, `needs the user`, `idle`, or `saved`. At most 30, newest activity first, with how many older ones there are |
| `session ask` | Prints an answer from what the other session knows. That session isn't interrupted, and its model doesn't see the question |
| `session send` | Puts a message into a session that is open. It is read before the next model request, or starts a turn when the session is idle |
| [`wake <id>`](#waiting-for-a-session) | Starts a turn here once that session is finished |

- **The project is the boundary.** It is the repository with all its worktrees, or the folder where there is no repository. `--all` lists the sessions of every project, with their folders in place of the branch. `ask`, `send`, and `wake` refuse a session of another
  project without it, unless the owner [named that session](#naming-a-session). `wake` takes `--all` beside an ID for this.
- **An ID** can be cut to a start of at least 4 characters that only one session has. `ls` prints at least 6. An ID that fits several is refused with the sessions it fits. A session ID begins with `0` and a job's number never does, so `wake` takes both in one line, such as `wake 2 01K3TA`. Each session and the jobs together are a wake of their own.
- **Not listed, and refused by ID:** the session itself, agents, runs of [automations](automations.md), [archived sessions](session-library.md), and sessions that have [this turned off](#settings).
- **Who has the command:** a session that the owner can write in. Agents don't, because they answer the session that started them. Neither do runs of automations, which may act on a stranger's text, nor `servo run`, which has nobody to watch an exchange.
- **A run of an automation inside an owner's session** gets `session` and `wake <id>` refused. A message to that session is refused until the run is over, and what a wake brings waits until then. Such a run may act on a stranger's text, and may be [held offline](automations.md#security) for it.
- **`servo session send` stays refused** from a model's `bash` call, because it [speaks as the owner](detached-sessions.md#sending-from-a-script). `session send` never does.
- **Exit codes:** `0`, `2` for bad usage, and `1` for an unknown ID, a refusal, or a failure.

### Asking

- **A copy answers.** It is made in memory, as for [`/btw`](sessions.md), from the other conversation up to its last settled point. It can run no command, and nothing of it is kept.
- **The command waits** and prints the answer. Like any command that takes long, it [becomes a job](agent-loop.md) after a while.
- **An open session** makes the copy in its own process, on its own model.
- **For a saved one the asking process makes it** and starts no host, so the session stays saved and none of its hooks run. It takes the system prompt, the model, and the conversation from the log, and the provider from the config of the session that asks. Of that folder only the read rules are read, from a config that is trusted. No plugin or hook of it is loaded.
  When the provider isn't set up any more, the command fails and says so.
- **The cost counts in the session that asks**, in its budget and in `/cost`, as a [side request](usage-records.md#side-questions-and-titles). It reads the whole conversation, cheap while the provider has that cached and at full price when it doesn't. The help says so, and `ls` shows the size.
- **An open session whose host can't answer** is read from its log too: one that has just gone, and one of a Servo that speaks another protocol.
- **It ends.** The copy gets one request, and one more when it called a tool in place of answering. Unlike the owner's own side questions, each is refused once a limit of the asking session is reached. A question that is given up while an open session answers it is heard out, so that its cost counts.
- **It opens no closed file.** The command is refused when that session's folder is closed to this one by a rule or `sandbox.read_deny`, or when this session has a read rule that the other hasn't, because the answer could quote what the rule closes. Rules are compared as they are written, and a stricter verdict there is enough. The paths count only for a session that a sandbox confines, for as long as it ran, so one that ran without a sandbox can't be asked by one that has closed paths. A saved session's limits are those of the config, never what the session that asks was started with. `ls` leaves out a session in a closed folder.
- **The other session gets a quiet row** with the question, which its model never reads. A saved one gets none.

### Sending

- **It arrives as an [`outside.message`](detached-sessions.md#sending-from-a-script)** from `session:<id>`, so everything in the table there holds for it: names in it are plain text, hooks are told where it came from, and it is never the owner's words.
- **It is in the other log before the command exits `0`.** It is never sent twice.
- **It joins a turn that runs**, as `--steer` does. While a question waits there, it waits behind the question and never answers it.
- **The owner can drop it** in the other session for as long as it waits. After a restart they decide whether it is sent after all, and the limits hold until then.
- **A saved session is refused** in the first version, with `session ask` named as what works.
- **At most 8,000 characters.** More belongs in a file or a commit that the message names.
- **A read-only session can't send**, because the other session could write for it.

## Waiting for a session

[`wake <id>`](wakes.md) takes a session where it takes a job or an agent.

- **It fires when the session is [finished](detached-sessions.md#what-counts-as-running)**, was stopped, or has crashed. The turn gets how it ended and its last reply, cut to 8,000 characters, as text from that session. That reply is a message like any other: it brings [that session's limits](#whose-limits-hold) and [counts](#how-an-exchange-ends). Where the limits can't hold, the count is used up, the other session is read-only, or the reply could quote a file that is closed to this session, the turn says so in place of the reply.
- **It doesn't fire while that session waits for the owner.** The row above the prompt says who needs them, and the key for the sessions list is beside it or below the prompt.
- **A session that is finished already**, or is only saved, is told of at once, and no wake is armed.
- **Two sessions never wait for each other.** `wake` is refused with exit `1` when the other one waits for this one, also through a third. Neither could finish. Each session says in its [host file](detached-sessions.md) what it waits for before it follows the waits of the others, so of several that arm at once one sees them all. The one that armed last gives way, and with the same time the one with the later ID.
- **The other session shows who waits for it.** The wait doesn't keep its host open, but it does that of the session that waits, which is at work until the wake has fired.
- **A wake on the same session again** takes the place of the one before.
- `all` and `any` never cover sessions. `--within` works, and `--on-output` and `--only` don't.

## Naming a session

The owner types `&` in the prompt field, and a list titled `Sessions` opens. Letters filter by title or ID. The last row, `Look in all projects`, widens it.

- **A pick writes `&"Rate limiter"`.** When two sessions have the title, or it holds a quote, the pick writes `&01K3TA`.
- **The message goes to the session it is typed in**, with a note that tells its model which session is meant and what it can do. Servo sends nothing by itself ([ADR-0146](../adr/0146-the-model-or-the-user-acts.md)).
- **Only a typed `&` counts**, at the start of a word, as for [`@`](agent-mentions.md#what-name-means). One that fits no session is ordinary text without a warning, since `&` is common: `&&`, `R&D`, and `a & b` open nothing.
- **An ID** is 4 to 26 letters and digits, the first of them a `0`, as every session's ID begins. A title is what the quotes hold, on one line.
- **The name is looked up when the turn starts**, first in the project and only then in the others. Up to 5 sessions that have the title are all named to the model. A title of a session elsewhere needs no `--all` in the message, and the line that the model is given has it.
- It is a third sign of [`NameSource`](plugin-system.md#other-contribution-traits), after `@` and `#`, with a source in core (`core/src/others/naming.rs`).

## Whose limits hold

A model wrote the message, perhaps after reading something hostile. So these rules are code, and none depends on a model noticing anything.

- **It approves nothing.** It can't answer a question. The [reviewer](auto-permissions.md#what-the-reviewer-sees) of `auto` is told that another session wrote, and not what.
- **The stricter session wins** in the session that got the message. Otherwise one in `auto` could have one in `all` do what it was refused.

  | Limit | What holds |
  |---|---|
  | Permission mode | The stricter of the two: `manual`, then `auto`, then `all` |
  | Rules | The `ask`, `flag`, and `deny` entries of both, each read from its own checkout. The sender's `allow` entries never count |
  | Approvals for the session | None from before the message, ports included, and none of the sender's |
  | What the owner said | Nothing from before the message counts for the reviewer as asked for, in either session. So an old "push it when it's green" excuses nothing |
  | Sandbox | A session without one refuses what a session with one writes, since it can't get one while it runs. A path that is closed to the sender has to be closed to both, or the message is refused |
  | Network | Off when the sender has it off, is held offline, or may reach fewer hosts. `fetch`, `search`, and MCP calls follow this too |
  | Read-only | When either is |

- **It begins when the session takes the message in**, also when the model reads it later. It ends with the first message that the owner types once the model has the other session's words. The task of an automation that runs in the session doesn't end it, and neither does a message that the owner sent before. The text stays in the conversation after that, as anything the model has read does.
- **It holds for every agent of the session**, also those that run already, from their next command. [Claude Code and Codex](program-agents.md) can't be held, so starting or messaging one is refused.
- **A job that runs keeps its sandbox.** A Servo command that it calls is decided by the new limits.
- **It is passed on.** A session that is held to another's limits sends with those limits, so a chain of sessions loosens nothing.
- **Limits that can't be held refuse the message.** The sender is told.
- **The owner sees it.** A line names the mode in force and why, and the status line shows it until they write.
- **An answer to `ask` changes no limits.** The session chose the question, and reads the answer as the output of a command.

## How an exchange ends

Each message can start a turn, so two sessions could answer each other for as long as nobody looks. **After 20 messages between two sessions without a word from the owner in either, the next is refused** and both models are told to ask the owner. The owner's next message in either starts the count anew.

- The session that would get the message counts, from its own log, in both directions. The sender says when its owner last wrote, so a word in either session counts. When the two have different limits, the lower one holds.
- A last reply that a wake brings counts as a message. Questions have the same limit for each session that is asked, counted in the log of the one that asks.
- Each pair of sessions has its own count, so a ring of sessions ends too, only later.
- Budgets and limits of each session hold as always.

## Settings

Both keys are under [`experimental`](config.md) until the release that ships them, and only the owner's config can set them there. After that a project can make them stricter, and never looser.

| Key | Default | Meaning |
|---|---|---|
| `session_messages` | `on` | `on`: the model sends when it sees a reason to. `named`: it sends only to a session that the owner named with `&` in their latest message, and `ls`, `ask`, and `wake` work as with `on`. `off`: no `session` command, no `&` list, and no wake for a session. Such a session isn't listed to others, can't be asked, and refuses messages |
| `session_message_limit` | `20` | Messages between two sessions without the owner, from 1 to 1,000 |

In the permission mode `manual`, `ask` and `send` ask first, with the whole text and the other session's title. With anything else on the line, the question shows the line. `ls` and `wake` don't. In `auto` neither is reviewed, [as `agent send` isn't](auto-permissions.md). Every command that comes of a message is, in the session that runs it and under both sessions' limits.

## What the owner sees

The [mock](https://claude.ai/artifact/4jU8UmfVXCrRCFr3vFPuii) has each screen from both sides.

- **`&` is the mark of a session**, in a color of its own: a new role `Session` in [DESIGN](../DESIGN.md), pink, `#f08bb8` on dark and `#a8326f` on light.
- **A message** stands under the other session's title, `& Billing export: …`. It folds like output.
- **A sent message and a question** are ordinary command blocks. A session that was asked has a quiet row.
- **A wake that fired** has the note `Servo continued after Rate limiter finished`.
- **Titles are the owner's or a model's words**, so they are cleaned for display and never shown as Servo's.

## What the model reads

The summary, the help, the list, and what the copy is asked are in `core/src/others/`. The owner approved them word for word, so a change goes to them, and so it is for what follows.

For a session named with `&`, after the message:

```text
The user's message names these sessions:
- &"Rate limiter" is session 01K3TA, which is working.
Ask what it knows with: session ask 01K3TA "<question>"
Tell it something with: session send 01K3TA "<message>"
Wait until it is done with: wake 01K3TA
```

A saved session `is saved and not open`, and the others `is idle` or `waits for the user`. The lines for `send` and `wake` are left out when every session is a saved one. With several sessions the lines say `one` for `it` and `<id>` for the ID, and with one of another project they end in `--all`.

A message has the delimiters of every `outside.message`. A wake that fired says `Session 01K3TA finished.`, `was stopped.`, or `ended with an error.`, and then has the last reply between the same delimiters. When the time of `--within` is up, it says `1h is up. Session 01K3TA is still at work.` or `waits for the user.` The title is left out of Servo's own lines, because a model may have written it.

## Contracts

- **On the [session connection](protocols.md#session-connection):** `session.ask {from, title, question, closed, again}` answers with how it ended, the text, and what its requests used. `closed` has the paths and rules that close files to a read in the session that asks, and `again` marks the one retry, which adds no second row. `session.tell {from, title, text, limits, owner_wrote, message_limit}` puts a message in. `session.wait {from, closed, at_once}` is answered once the session is finished, with `how`, and with its last `reply` and the limits it brings, or `left_out` and why. A client that leaves takes the wait back, and `at_once` only asks how things stand.
- **`limits`** has the mode, the entries with the checkout they are read from, whether the read-only list is on, the sandbox, the network, and the closed paths. It has no answers, no `allow` entries, and nothing that the owner said, all of which [`permissions.inherit`](protocols.md) does have. The host of the sender fills it in, never the model's command.
- **In the host file:** `waits_for`, a list of `{session, since}`.
- **In the log:** `session.held {from, title?, limits, instead_of?}` stands before the words that it is about, and `session.released {mode}` ends it, so the limits hold after a resume. `session.sent {to}` is what the count needs. `session.asked {from, title?, question, duration_ms, problem?}` is the quiet row, and `session.questioned {to}` counts a question. An older Servo keeps both without reading them, so they came without a new schema version. `session.resumed` has the `executor`, which tells whether a sandbox confined the session from there on.
- **`WakeTrigger`** has the kind `session`, with the ID, the title, and `how`: `finished`, `stopped`, `failed`, or `working` when the time was up.
- **`session` is a command of core**, as `wake` is. It adds no crate.

## Security

The questions that [the security model](../SECURITY.md#when-a-change-touches-security) asks:

1. **Promises.** None changes. The rule about limits keeps "it reaches no more of the network than the owner allows" true across sessions. Without a sandbox, a command can edit another session's log, as today.
2. **New text.** A model's words from another session, on the side that isn't trusted. Each session redacts what it sends and what it gets. A saved session's log was redacted as it was written.
3. **Questions.** None by default. `manual` asks, as it does before an agent starts.
4. **Nobody there.** The limits hold, a question waits, and an exchange ends after 20 messages.

An answer or a message carries text from one project to another with `--all`. A command can already read other sessions' logs, unless a path is closed to it, and [`ask` and `ls` hold to that](#asking).

## Left out

- **Messages to a saved session**, and sessions on another computer over [SSH](detached-sessions.md). Later.
- **Broadcasts, shared task lists, and roles.** Agents and workflows cover work that one session splits.
- **Reading another transcript whole.** It would fill the context of the one that reads. `ask` returns what is needed.
- **Servo warning of conflicting edits by itself.**

## Testing

| Area | Cases |
|---|---|
| Finding | This project with a worktree; `--all`; a start that fits two; itself, an agent, an automation's run, also inside an owner's session, and a session with `off` or in a closed folder |
| Asking | A read rule that only one has; a copy that calls tools; a session at work, idle, waiting, and saved; nothing said yet; its provider gone; stopped while it waits; a secret in the answer; the budget of the asker |
| Sending | At work, idle, with a question open, and saved; dropped; too long; the host ends before the answer; `@`, `/`, and `&` in the text |
| Limits | Each row, in both directions; an old request of the owner in either; a chain of three; a resume; the owner writes before the message is shown and after; a running agent, job, and Claude Code; two allowlists; a sandbox that can't start |
| Ending | The 21st message; the owner writes in one and in the other; different limits; the 21st question; three sessions in a ring, which end after 20 for each pair |
| Waking | A strict session's last reply in a loose one; two armed at once; a host that crashes; finished before and after; stopped; crashed; waits for the owner; two that wait for each other, and three; beside a job |
| Settings | Each value on each side; a project that loosens and one that tightens; `named` with a turn that a message started |
| `&` | A title with a quote and one that two sessions have; pasted; `&&`, `R&D`; another project; a session gone by the time it is sent |
