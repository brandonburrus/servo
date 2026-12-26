---
type: Technical Spec
title: Agent mentions
description: "The planned @agent mention in the prompt field: a line that starts with one agent goes straight to it, and any other line goes to the main session with a note naming the agents."
tags: [spec, tech, tui, agents]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# Agent mentions

**Status**: Draft for the owner's review, nothing built. The owner decided [which lines go direct](#which-lines-go-direct); the rest is proposed, and the [open questions](#open-questions) are theirs to settle · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F178`) · **Builds on**: [Subagents](subagents.md), [names in a message](sessions.md#names-in-a-message)

Today the owner opens `/agents` to message an agent, or types `/agents start --agent reviewer <task>`
to start one. `@reviewer <task>` does both from the prompt field. `@` then names agents and files, as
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
| `@./reviewer is out of date` | The file `reviewer`, never the agent |

## Which lines go direct

A line goes **direct** to an agent when both hold:

1. It starts with an agent mention, blanks aside.
2. That is the only agent mention in it. Files do not count. The same agent named twice does.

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
  are then missing are not matched, and `@` works as it does today.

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
  message says only which agent was started or messaged, and the owner's words follow in the `user` role:
  a line can hold a pasted page, which must not arrive with developer authority. `/agents` puts the words
  in the developer message today, and changes with this. The agent's answer [arrives](subagents.md#results)
  like any other.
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
- A queued agent counts as running. With several, the line lists each ID. A definition that cannot start,
  because its model is unknown for example, says why.
- The agents the model starts are its own. They follow every rule of the
  [`agent` command](subagents.md#the-agent-command), including the question that the `manual`
  permission mode asks.

## In the prompt field

- **The list `@` opens holds agents and files.** Agents whose name starts with what was typed come first,
  then files in today's order. Its top edge reads `Agents and files`, or `Files` when there are no agents.
- **An agent's row** has its name, and at the right its description, or `running · agent 3`.
- **The field shows where the line will go before `Enter`**: to an agent, which one and whether it starts,
  or to the main session. The owner reviews a mock of this and of the rows before it is built.

## What it needs

The session decides what a mention means, because a terminal can be a
[client of a session in another process](detached-sessions.md#the-connection). The contracts are to be
proposed to the owner before they are built:

- A way for the `agents` plugin to give the session its names and the note's words, so core knows nothing
  of definitions.
  [GitHub mentions](../roadmap/open/e05-plugins.md) (`F95`) need the same for `#123`, so one contribution
  should serve both.
- Agents in `SessionOps::complete`, marked apart from files.
- A message to an agent only if it is still at work. `/agents send` continues one that has ended.
- A record in the main session's log of a direct line.
- An answer to a sent line that says which agent took it, also over a connection.

It is built after image attachments (`S229`), which change how `@` is read.

## Open questions

| Question | Proposed | The other choice |
|---|---|---|
| Does "a single mention" count agents only? | Yes: `@reviewer check @src/parser.rs` goes direct | Any second `@`, a file's too, sends the line to the main session |
| What does a direct line do when that agent already runs? | It messages the running one, and with two or more running the main session decides | It always starts a new one, and messages stay in `/agents` |
| Who wins when a file has an agent's name? | The agent, and `@./name` is the file | The file, and the agent is reached through `/agents` |
| What is the main session told of a direct line? | The full line, at its next request | Only that an agent was started or messaged, so its context stays smaller |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F178`.

| Area | Cases |
|---|---|
| Direct | None, one, and two running; one queued; one that ended; while the main turn runs; a file in the line; no words after the name; a refused start; an attached file; an agent that ends as the line is sent; a resume; pasted text stays out of the developer message; the main session's model gets no request, and is told at its next one |
| To the main session | A mention in the middle; two agents; one agent twice; the note names what runs at delivery, after a wait in the queue and when steered; a line taken back leaves none |
| Names | A file with an agent's name and `@./name`; a quoted name; ending punctuation; another case; a misspelled name; a pasted `@`; a `/` and a `!` line; a conversation with an agent; `servo run`; a label that is no definition; the plugin off; an untrusted project |
| Field | Agents before files; the top edge; a running agent's row; where the line goes, before `Enter`; a client in another process |

## Out of scope

- **Agents that a sub-agent started.** The owner messages those from `/agents`.
- **Options in a mention**, such as a model or a worktree. The definition sets them, or `/agents start` does.
- **Mentions in what a model writes.**
