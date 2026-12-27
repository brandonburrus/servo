---
type: Technical Spec
title: Agent mentions
description: "The @agent mention in the prompt field: a line that starts with one agent goes straight to it, and any other line goes to the main session with a note naming the agents."
tags: [spec, tech, tui, agents]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# Agent mentions

**Status**: Built. The owner approved the [decisions](#decisions) on 2026-12-26 and a mock of the [prompt field](#in-the-prompt-field) on 2026-12-27 · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F178`) · **Builds on**: [Subagents](subagents.md), [names in a message](sessions.md#names-in-a-message)

`@reviewer <task>` in the prompt field starts an agent or messages the one at work, as
`/agents start --agent reviewer <task>` and `/agents send` do. `@` names agents and files, as
`/` names commands and skills.

## Examples

`reviewer` and `tester` are [definitions](subagents.md#definition-files).

| Line | What happens |
|---|---|
| `@reviewer check the parser` | No reviewer is running: one starts, with the task `check the parser` |
| The same line while one reviewer runs | That agent gets `check the parser` as a message |
| `@reviewer check @src/parser.rs` | Direct, since only one *agent* is named. The path stays in the task as typed |
| `fix the parser, then have @reviewer check it` | To the main session, which starts the reviewer when the fix is done |
| `@reviewer check the parser and @tester run the tests` | To the main session, which gives each agent its part |
| `@reviewer check the parser @reviewer check the lexer` | To the main session, which starts two reviewers |
| `@./reviewer is out of date` | The file `reviewer`, never the agent |

## Which lines go direct

A line goes **direct** to an agent when both hold:

1. It starts with an agent mention, blanks aside.
2. That is the only agent mention in it. Files do not count. A second mention of the same agent does.

**Every other line that mentions an agent goes to the main session**, which starts or messages the
agents. In a line with several mentions, or one in the middle, Servo cannot tell which words are
meant for which agent, and the main session can.

## What `@name` means

- **It is the name of a definition the session can use**, one that `agent start --agent`
  takes. An agent
  started without a definition has only a label, often one a model chose, so it is not matched by it
  and is reached through `/agents`.
- **The whole word has to match**, in the same case. Punctuation that ends the word is the sentence's, as
  for a file, and is taken off first: `@reviewer, check it` gives the agent `check it`. A quoted mention (`@"..."`) and one with a `/` or a `.` in the name are always files.
- **The agent wins over a file of the same name**, and `@./name` means the file.
- **Only a typed `@` counts**, as for a file: not one that was pasted, not on a line that starts with `/`
  or `!`, not in a conversation opened from `/agents`, and not in the task of `servo run`.
- **A name that matches no agent is a file mention**, so a misspelled agent is sent as typed to the main
  session with the warning a missing file gives.
- With the `agents` plugin off, `max_depth` at `0`, or a project that is not trusted, the agents that
  are then missing are not matched, and `@` names files only.

## A direct line

The words after the mention are the task or the message. No request is made to the main session's
model, and a turn that is running goes on.

| Agents of this definition, started by this session | What the line does |
|---|---|
| None queued or running | Starts one, as `/agents start --agent <name> <task>` does. One that has ended is not continued |
| One queued or running | Messages it, as `/agents send <id> <message>` does |
| Two or more | Goes to the main session instead, with the note below |

- **It does not wait for the main session's turn**, whichever of steer or queue `Enter` would do there.
- **The transcript shows the line and one row**: `Started agent 3 (reviewer)` or `Told agent 3 (reviewer)`,
  with the agent's label. The main session's log records both, so they are there after a resume and in
  every terminal.
- **The main session is told at its next request**, as it is for `/agents`. That starts no turn. A developer
  message says only which agent was started or messaged, and the owner's line follows in the `user` role, as typed:
  it can hold a pasted page, which must not arrive with developer authority. What they type in `/agents`
  is told the same way. When the next request is for a message of the owner's, all of this comes ahead of it.
  The agent's answer [arrives](subagents.md#results) like any other.
- **It is not a message to the main session.** That session's `user_message` hooks do not see it, as they do
  not see one from `/agents`, and it neither names the session nor moves it to a worktree.
- **An agent that ends just before the line reaches it** is not continued: a new one starts.
- **An agent gets words only**, as from `/agents`. A path in the line is not read into it, and the agent
  can open the file itself. A skill named in it is not loaded.
- **What cannot be done leaves the line in the field**, with the reason: a mention with no words after
  it, a start or message that is refused, or a line that holds an
  [attached file](terminal-attachments.md#the-placeholder), which an agent cannot be sent.

To start a second agent of a definition while one runs, use `/agents start` or ask the main session.

## A line for the main session

The model gets the line exactly as typed. With it goes one developer message, written by Servo, which
names each agent mentioned and what is running:

```
The owner's message names these agents. Give each the part of the message meant for it, when that part is due.
- @reviewer: none is running. Start one with: agent start --agent reviewer "<task>"
- @tester: agent 2 is running. Message it with: agent send 2 "<message>"
```

- It holds only definition names, IDs, and states, and no words from a definition or a model.
- It is written when the message is delivered, right after it, also when it joins a running turn. So a
  line that waited names what is running then, and a line that was taken back leaves no note.
- An agent that the line names more than once has one line in the note, which also says how often, and that the owner
  wants that many separate agents.
- A queued agent counts as running. With several, the line lists each ID. A definition that cannot start
  because its model is unknown says so.
- The agents the model starts are its own. They follow every rule of the
  [`agent` command](subagents.md#the-agent-command), including the question that the `manual`
  permission mode asks.

## In the prompt field

- **The list `@` opens holds agents and files.** Agents whose name starts with what was typed come first,
  then files in the order they have without agents. Its top edge names what it holds, such as `Agents and files`.
- **An agent mention is purple and a file mention stays blue**, in the field, on a row of the list, and in
  the sent line. The purple is the role [`Agent`](../DESIGN.md#colors). A mention turns purple once its
  whole name matches an agent, so the color says what `@reviewer` means before it is sent. Pasted text, which had this
  purple, is a gray lavender, as the owner chose.
- **An agent's row** has its name, and at the right its description, or `running · agent 3`.
- **The words before the arrow say where a line that names an agent will go**: `Start reviewer`, `Tell agent 3`, or
  `Main session`, and `Steer main session` or `Queue for main session` while a turn runs and the terminal tells the two keys apart. The
  arrow is purple when an agent gets the line. A line that names none has the words it always had.
- **A line that is refused stays**, with the reason above the status line until the next edit.

## Contracts

The session decides what a mention means, because a terminal can be a
[client of a session in another process](detached-sessions.md#the-connection).

- **The `agents` plugin is a [`NameSource`](plugin-system.md#other-contribution-traits) for `@`**
  ([mention.rs](../../plugins/agents/src/mention.rs)). `holds` knows the definitions, `note` writes the note
  of [a line for the main session](#a-line-for-the-main-session), and `direct` starts or messages the agent. Core knows
  nothing of definitions.
- **A surface marks an agent mention as it marks a file**, in `Input::expand`, and the session tells them apart.
- **`SessionDriver::direct(input) -> Result<Option<DirectLine>>`**, and `direct` on the
  [connection](protocols.md#session-connection), which takes `text`, `expand`, and whether `files` go with the line:

  ```json
  {"method": "direct", "params": {"text": "@reviewer check the parser", "expand": [{"start": 0, "end": 9}]}}
  {"result": {"agent": {"id": "3", "label": "reviewer", "started": true}}}
  ```

  Without `agent` in the answer nothing was done, and the surface sends the line with `send` or `steer`. `notes` has what
  the owner should know about the start, such as that nothing holds the agent to reading.
  An error leaves the line in the field. A surface calls it only for a line that starts with an `@` name, and
  `servo run` and `servo session send` never do.
- **`ChildHandle::send_if_working(message) -> Result<Option<AgentSent>>`** messages an agent that is queued or working, and
  answers `None` for one that has ended. `send` would continue it.
- **A row of `complete` has `kind: "agent"`** when it is an agent. That is also how the field knows that a whole name is
  one. Which are running, and from which definition, the field reads from the session's agents and its log.
- **`agent.directed {id, label, started, text, line?}`** in the main session's log, written when the agent has the words. `line`
  is what was typed in the prompt field, and the transcript draws it with the row below it. The record adds nothing to
  the conversation where it stands, because a reply may be under way. `/agents` writes the same records, without `line`.
- **`agent.directions {msg_id, content, directed}`** tells the model of the records whose `seq` are in `directed`, as one
  `user` message with a part for each, right after a `developer.message` that names the agents. Both are written before the next
  request. A record that no `agent.directions` names has not been read yet, also after a crash. It is an event of its own, so that nothing
  that looks for what the owner told this session finds the words in it.
- **`developer.message` has `quiet`** when only the model needs it, as for both kinds of note here, so a surface shows no line for it.

These events are in version 10 of the event schema, and `direct` in version 3 of the session protocol.

## Testing

[End-to-end tests](../../testing/e2e/tests/tui/mentions.rs) cover every row, except for an agent that ends as the line is
sent, which a test cannot time and the [plugin's own tests](../../plugins/agents/src/mention/tests.rs) cover. They are the
acceptance test for `F178`. The terminal in them is a client of a session in another process.

| Area | Cases |
|---|---|
| Direct | None, one, and two running; one queued; one that ended; while the main turn runs; a file in the line; no words after the name; a refused start; an attached file; an agent that ends as the line is sent; a resume; pasted text stays out of the developer message; the main session's model gets no request, and is told at its next one |
| To the main session | A mention in the middle; two agents; one agent twice; the note names what runs at delivery, after a wait in the queue and when steered; a line taken back leaves none |
| Names | A file with an agent's name and `@./name`; a quoted name; ending punctuation; another case; a misspelled name; a pasted `@`; a `/` and a `!` line; a conversation with an agent; `servo run`; a label that is no definition; the plugin off; an untrusted project |
| Recovery | A crash after a direct line and before the next request: the model is told once, after the resume; one while a reply is under way does not change what was already sent |
| Field | Agents before files; the top edge; a running agent's row; the color of an agent, a file, and a half-typed name; where the line goes, before `Enter`; a client in another process |

## Decisions

| Decision | Why |
|---|---|
| Only a line that starts with an agent and has no other agent mention goes direct | In any other line it is unclear which words are meant for which agent. That includes the same agent twice, where the owner expects two agents |
| Files do not count as a second mention | Only one agent is named, so all the words are for it |
| One running agent is messaged, not started again, and with two or more the main session decides | The owner is most often steering the agent at work, and Servo should not guess between two |
| The agent wins over a file of its name | Few files have such a name, and `@./name` still reaches them |
| Agent mentions are purple, file mentions blue, and a paste gray lavender | Both mentions start with `@`, and the color tells them apart. A paste had the same purple |
| The main session gets the full line, with the owner's words in the `user` role, and `/agents` changes to match | It has to know what was asked, and pasted text must not gain developer authority |

## Out of scope

- **Agents that a sub-agent started.** The owner messages those from `/agents`.
- **Options in a mention**, such as a model or a worktree. The definition sets them, or `/agents start` does.
- **Mentions in what a model writes.**
