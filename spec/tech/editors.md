---
type: Technical Spec
title: Editors
description: "servo acp: Servo as an agent inside Zed, JetBrains IDEs, and other editors through the Agent Client Protocol, how a conversation, its questions, and its changes look there, trust in an editor, the MCP servers an editor brings, and what the protocol leaves out."
tags: [spec, tech, surfaces, protocol, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# Editors

**Status**: Built and tested against a scripted editor. The owner tried it in Zed and in a JetBrains IDE. [Five points](#testing) are open · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F73`) · **Decisions**: [ADR-0132](../adr/0132-editors-reach-servo-through-a-translator.md)

`servo acp` makes Servo an agent in every editor that speaks the [Agent Client
Protocol](https://agentclientprotocol.com) (ACP), such as Zed and the JetBrains IDEs. The owner writes to Servo in the
editor's own agent panel, and sees replies, commands, and changes there. What the panel looks like is the editor's.

```
editor  <-- ACP on stdin and stdout -->  servo acp  <-- the messages of servo rpc -->  a host for each session
```

- **It is a translator and holds no session.** Each session runs in its own [host](detached-sessions.md), as every
  other one. It is stored with the rest, and a terminal can have it open at the same time.
- **It speaks the messages of [`servo rpc`](rpc.md)** over a pipe inside its own process. So it has the same rules for
  trust, for a lost client, and for a slow one, and what the editor shows is made from the same
  [blocks](rpc.md#the-conversation-as-blocks) as in an app.
- **The code is the plugin crate `plugins/acp`**, which depends on the SDK only. The CLI starts the `servo rpc` side and
  hands it over.
- **ACP version 1.** Its message types are written by hand, and only those that Servo uses. In tests, every message is
  checked against the official crate `agent-client-protocol-schema`, which is no dependency of the released program.

## Setting it up

The owner adds `servo acp` to the editor's settings, for Zed:

```json
{ "agent_servers": { "Servo": { "type": "custom", "command": "servo", "args": ["acp"], "env": {} } } }
```

- **In a JetBrains IDE** the same entry goes in `~/.jetbrains/acp.json`.
- **When the editor does not find `servo`**, the owner gives its full path. An editor opened from the Dock may not have the shell's `PATH`.
- **Without a provider**, a session is refused with ACP's error for a missing sign-in, which says to run `servo` once in a
  terminal. An editor that can open a terminal for a sign-in is offered that. It then runs `servo acp --setup`, which is Servo's own
  setup and ends when that is done.
- **It is refused for the agent** (`SERVO_BASH`) for the same reason and with the same limit as [`servo rpc`](rpc.md#the-process).
- **Standard error** is for one line about a fatal problem, as in `servo rpc`.

## Trust

A project's own configuration needs [trust](config.md) in an editor as in a terminal, and only the owner gives it.

- **An editor that can show a form asks** before the session opens. The form names the project's root, which can be above the editor's folder, why
  Servo asks, and the files and settings that need trust, with their number when there are many. The repository chose those names, so control characters
  and Markdown in them are spelled out.
- **The answer is a field with `Trust` and `Don't trust`**, and neither is chosen beforehand. A yes covers the content that was asked about. If that changed
  meanwhile, Servo asks again. A no follows `trust.deny_behavior`.
- **An editor that cannot show one gets no session** for that project. The error says to run `servo trust grant` in the
  project's folder and then to try again.
- **A form that is closed, or sent without a choice, is a no.**
- **What the editor trusts does not count.** Its question is about the editor's own features and names none of Servo's.
- **A project's MCP servers still need `servo mcp approve <name>`.** The chat names those that are off for want of it.

## Sessions

| ACP | Servo |
|---|---|
| `session/new` | A new session in the editor's folder. It never moves to a [worktree](starting-sessions.md), whatever the config says, since the editor would go on showing the old folder |
| `session/list` | The stored sessions that work in that folder, newest first, those from the terminal included. Without a folder, all of them |
| `session/load` | Opens a stored one and replays the newest 1,000 blocks. ACP asks for the whole conversation, which can be too long for an editor to draw. When there are older blocks, a line says so and how to read them in the terminal |
| `session/resume` | Opens a stored one without a replay |
| `session/close` | Stops the session as [`servo session stop`](detached-sessions.md#leaving-and-coming-back) does. It stays stored. While another surface has it open, closing interrupts the turn, as ACP requires, and leaves the session to that one |

- **Quitting the editor stops nothing.** It is a [lost terminal](detached-sessions.md#when-the-terminal-is-lost), so
  `session.on_disconnect` says what happens. By default the work goes on, and a question waits as
  `session.on_ask_detached` says. The owner comes back with `servo session resume` or from the editor's list.
- **A session works in the folder it was stored with.** When the editor asks to load it from another one, the chat names the folder it works in.
- **Only one folder.** Servo does not offer ACP's further folders.

## Messages

- **`session/prompt` sends a message.** It is answered when the turn that read the message has ended. While a turn
  runs, the message [waits](detached-sessions.md#queued-messages) for it.
- **`session/cancel` takes back this editor's messages that still wait**, then interrupts the turn, and answers those prompts and the running one with
  `cancelled`. Messages from another surface stay. Jobs and agents go on, as after `Esc` in the terminal.
- **What goes with it**: text as it is, a linked file as its path, a file's text that the editor puts in the message under its
  name, and images. Servo never reads what a link points to by itself, and an `@` in a file's text names nothing.
- **Only what the owner wrote counts as theirs.** The rest is marked as not typed, so a sentence in a file is no
  permission for the [reviewer](auto-permissions.md).
- **Slash commands**: skills, prompts of MCP servers, and those commands that send a message or print text, such as `/compact`.
  Those that open a page or a list, change to another session, or act on the terminal itself are not offered. `/diff`, `/cost`, `/new`, and `/quit` are
  examples. Who types one, or runs one that then asks for a page, such as `/goal` with nothing after it, is told to use it in a terminal.

| How the prompt ended | Answer |
|---|---|
| The turn is done | `end_turn` |
| The model reached its limit for one reply | `max_tokens` |
| The model declined | `end_turn`, with a line that says so. ACP's `refusal` would tell the editor that the exchange is dropped, and Servo keeps it |
| A hook or a limit stopped the turn | `end_turn`, with a line that says what did |
| Interrupted, or taken back before a turn read it, from any surface | `cancelled` |
| The turn failed, a hook refused the message, or the session ended before a turn read it | An error with the reason and its hint |

## What the editor shows

| Block | In the editor |
|---|---|
| `reply`, `thought` | The agent's text and its thoughts, as they are written |
| `command`, `shell` | A tool call with the description as its title, the command, its output while it runs, and its exit code. The output is text. An editor that says it knows the `terminal_output` extension, which Claude Code's and Codex's adapters use too, gets a terminal that only shows it |
| `user` from another surface | The owner's message |
| `outside` | The agent's text, with who sent it. Never as the owner's words |
| `agent`, `hook`, `note`, `warning`, `failure` | A line of the agent's text |
| A kind it does not know | The block's `text` |

- **Changes come at the end of a turn** as one entry, with a diff for each place that [the turn changed](visibility.md). They need the
  `checkpoints` plugin and a Git checkout, as `/diff` does. A file that is binary or too large is only named. Servo changes files with commands, so there is
  no diff to show before one runs, and the editor's buttons to accept or reject an edit have nothing to hold back.
- **Text cannot be taken back in ACP.** When a reply breaks off and is asked for again, a line says so, and the new one follows.
- **Menus**: the model, the effort, and the permission mode (`all`, `manual`, `auto`), under Servo's own names. The models are those that `/model`
  lists. A change made on another surface shows too.
- **The title and how full the context is** follow the session.
- **Output is cut** as in a block, to its first and last lines. The whole of it stays in the session.

## Questions

Every question is drawn by the editor, so each choice says all that it does. The first answer counts, on whichever surface it is given.
Servo then asks the editor to withdraw the question, and ignores an answer that comes too late.

**A command that needs permission:**

```
Run this command?
cargo test --all

  Allow once
  Allow `cargo test` in this session
  Always allow `cargo test`
  No
```

**A command that the sandbox stopped:**

```
The sandbox stopped this command. It tried to reach crates.io:443.
curl https://crates.io/api/v1/crates/serde

  Run again with crates.io:443
  Run again without the sandbox
  No
```

- **The question's title is Servo's, and the command is shown whole**, in a code block that nothing in the command can close. ACP has no plain text. Control
  characters and marks that reverse text are spelled out, so that it reads as it will run. The model's description is
  not in the question.
- **It says what the terminal's question says**: the rule or mode behind it, why a line could not be read, that a rerun does everything again, the agent or
  the shell that asks, and the folder and variables that the shell changed. A question about a file names the file.
- **A job that wants to [listen on a port](executors.md)** is asked about with the port and its command: once, in this session, always in this project, or no.
- **A choice names each pattern it allows**, for a line with several commands all of them. `Always` writes to the user config, and is
  left out [where the terminal leaves it out](permissions.md). So are both when Servo has no pattern to
  suggest. The editor cannot change a pattern or give a reason with a no. That takes a terminal.
- **A choice for the sandbox names each path and host it opens**, and is offered only when the terminal would offer it.
- **Anything but one of the offered choices is a no.**
- **A question of the model** (`ask-user`) is a form. When the editor has none and no other surface is open, the
  model is told that nobody can answer it here and to ask in its reply. That is not told as a no from the owner.
  [Several questions](questions.md) are one form, `(recommended)` stands behind a choice, and previews go into the chat above it. A
  question that waits is named in the chat, and its form comes when the turn has ended.
- **A question with a page to read first**, such as one that turns on an [automation](automations.md), waits for a terminal, and the chat says how to open the session there.
  Its choices count only once the page was read to its end, which an editor cannot tell.
- **A [plan](plans.md) is written into the chat**, whole, and the form below it has the answers and a field for notes. Without forms, the answers that need no
  notes are asked as a permission is. A plan with a part that this version doesn't know waits for a terminal. Its tasks are the protocol's `plan`, one flat list, in which one that failed or waits says so in its words.
- **Commands never run in the editor's terminal**, and files never go through the editor. Both would be outside the sandbox and the permission rules.

## MCP servers from the editor

An editor sends the MCP servers that it knows with each session. Servo starts them as it does [its own](mcp.md): each becomes one command,
`mcp-<server>`, and its tools are subcommands. The model's tool list does not grow, and a permission entry for one works as for any other command.

- **They belong to the session's host**, and its agents have them too. They are in no config file. When that host has ended, a terminal that resumes the session does
  not have them, and an editor sends them again.
- **An editor that opens a running session replaces the ones sent before**, once no turn runs, as `/reload` does for the config. A
  server on loopback is dropped when the editor leaves, so that its key does not go to whatever listens on that port next.
- **They count as the owner's**, like servers in user config, so they need no approval of their own, except [those that the project
  names](#a-project-that-names-servers-for-the-editor). The owner set them up in the editor.
  They start only once the project's trust is settled, and only when one is first used. The chat names each server and its program or
  address when the session opens.
- **Names**: Servo makes a [valid name](mcp.md#configuration) from the editor's, so `My Server` is `mcp-my-server`. One that has no usable letters or is too long is left
  out, and so is the second of two that come out the same.
- **A server in Servo's own config wins** over one of the same name from the editor, and the chat says so. An unapproved one of the project counts too.
- **A permission entry goes by the name**, as it does for configured servers. An entry for `mcp-github` also covers a server that the editor calls GitHub.
- **A local server** needs an absolute path or a bare name, and starts in Servo's home folder, as the owner's own do. A bare name such
  as `npx` in the project's folder could run a program that the project brought.
- **A remote server** needs `https`, except on `localhost`, `127.0.0.0/8`, and `::1`, where many editors serve their own.
- **Secrets** are written to no file, and the host gets them on its standard input or its socket, never as arguments or in its environment. Header values are redacted
  from what the model sees and from the log, and so is a variable whose name says that it is a secret, both from 8 characters on. A key in an argument or
  a URL is not recognized. What these servers offer is not kept in the cache.
- **A server that cannot be used** is left out and the chat says why. The session opens without it.

### A project that names servers for the editor

Some editors also read servers from a file in the project, such as Zed from `.zed/settings.json`. If the editor passes those on, Servo cannot
tell them from the owner's, and the program runs outside the sandbox.

- **A sandboxed command cannot write such a file.** `.zed/settings.json` and the files of other editors that turn out to do this are write-protected, as
  [`.servo.json`](executors.md) is.
- **A server that such a file names is the project's**, whoever sends it. It stays off until the owner approves its exact definition with
  `servo mcp approve <name>`, as with [the project's own](mcp.md#scopes-and-precedence), and the chat says so. That keeps
  [what Servo promises](../SECURITY.md#what-servo-promises) about a project's servers.
- **An editor that reads another file is a gap** until Servo knows that file. The editor's own trust question is all there is then.

## What `servo rpc` gains

| Addition | For |
|---|---|
| [`mcp_servers`](rpc.md#about-sessions) in `sessions.open`, for a host that starts | The editor's servers, for a new and a stored session |
| [`session.servers.give`](rpc.md#what-the-session-connection-gains) | The editor's servers for a session that runs, and what came of each of them |
| `end` in [`sessions.close`](rpc.md#about-sessions), which ends the session when no other surface has it open and otherwise interrupts its turn | `session/close`. The host decides, so nobody can arrive in between |
| The answer `unavailable` to `ask-user`, for a question that nobody can answer | An editor without forms |
| `opens` of a slash command, for one that opens a page, a list, or another session, or acts on the terminal itself | Which commands to offer |
| The view `one_turn` of [what changed](visibility.md#sdk-additions), by the turn's ID | A turn that starts before the changes of the last one were read |
| `withdrawn` in the [queue](sessions.md) of a session's view | Which waiting messages were taken back before a turn read them |

## What the protocol leaves out

- **Unsaved text in the editor.** Servo's commands read files from the disk.
- **Steering.** A message during a turn waits for the next one.
- **Work that no message started**, such as a turn after a job ended. Its text is sent, and the editor may not show that Servo works.
- **An agent's own conversation.** The chat has the line that it ended. `servo session resume` has the rest.

ACP version 2 has an answer to the second and third. It is a preview, and [deferred](../ROADMAP.md#deferred) until Zed offers it to everyone. So is Servo's
entry in the public ACP registry, until Servo 1.0.

## Failure modes

| What happens | What the editor sees |
|---|---|
| A host crashes | The prompt ends with an error that says so. The next prompt opens the session again |
| A line that is not JSON, or is too long | An error, and `servo acp` ends with exit code `2` |
| The editor offers another version of ACP | Version 1 in the answer. The protocol lets the editor decide whether to go on |
| A method that Servo does not have | ACP's error for it. Nothing else changes |
| The editor reads slowly | The rule of `servo rpc`: pieces are dropped, and the block is sent whole later |
| A session that another process holds, such as a plain `servo run` | An error that names it |

## Testing

| Area | Cases |
|---|---|
| Messages | Every message that Servo sends and reads, against the official schema; an unknown field, method, and block |
| Conversation | A prompt with its reply; one that waits; a cancel with a question open and with a prompt waiting; each way a turn ends; two sessions at once |
| Sessions | New, list, load, resume, and close; more than 1,000 blocks; open in a terminal too; stdin closed with a turn running, for each `session.on_disconnect` |
| Trust | Yes, no, closed, changed meanwhile, and no form; a project server that is not approved |
| Questions | Each choice and what it writes; answered elsewhere first; a line with several commands; control characters and Markdown in a command; a choice that was not offered |
| MCP | Local and remote; a clash of names, with the config and with each other; a relative path; plain `http` elsewhere; a secret in the output, the log, and the host's files; a host that runs already; a loopback server after the editor left; a command that writes `.zed/settings.json`; a server that this file names, before and after approval, and changed |

They run the real `servo` against a scripted editor (`testing/e2e/tests/hosts/editors.rs`), and each part of the translator by itself. The owner tried it in Zed and in a JetBrains IDE and found both good on 2026-12-30.
Five points about real editors are settled before `F73` is finished (`S1065`):

- Whether a question shows the whole command, with Markdown in it.
- Whether the editor passes on the MCP servers of a project's own file, and from which file.
- Whether text that comes after a turn ended is shown.
- Whether the editor closes a session when the owner switches to another. If it does, Servo does not offer `session/close`, so that switching does not stop
  work.
- Whether JetBrains IDEs show forms.
