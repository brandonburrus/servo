---
type: Technical Spec
title: Agent mentions
description: "The @agent mention in the prompt field: what counts as one, and the note that tells the main session, which does the delegating, about the agents a message names."
tags: [spec, tech, tui, agents]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# Agent mentions

**Status**: Built. The owner approved the [decisions](#decisions) on 2026-12-26 and 2026-12-27, and a mock of the [prompt field](#in-the-prompt-field) on 2026-12-27 · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F178`) · **Builds on**: [Subagents](subagents.md), [names in a message](sessions.md#names-in-a-message)

`@reviewer` in the prompt field names an agent for the main session, which does the delegating: it starts or
messages the agent when its part is due. `@` names agents and files, as `/` names commands and skills.

## Examples

`reviewer` and `tester` are [definitions](subagents.md#definition-files). Every line goes to the main session.

| Line | What it asks for |
|---|---|
| `@reviewer check the parser` | A reviewer with that task, or a message to the one that is running |
| `@reviewer` | A reviewer, with a task the main session takes from the conversation |
| `fix the parser, then have @reviewer check it` | A reviewer once the fix is done |
| `@reviewer check the parser and @tester run the tests` | One agent of each, with its part |
| `@reviewer check the parser @reviewer check the lexer` | Two reviewers |
| `@./reviewer is out of date` | The file `reviewer`, never the agent |

## What `@name` means

- **It is the name of a definition the session can use**, one that `agent start --agent`
  takes. An agent
  started without a definition has only a label, often one a model chose, so it is not matched by it
  and is reached through `/agents`.
- **The whole word has to match**, in the same case. Punctuation that ends the word is the sentence's, as
  for a file, and is taken off first, so `@reviewer, check it` names the reviewer. A quoted mention (`@"..."`) and one with a `/` or a `.` in the name are always files.
- **The agent wins over a file of the same name**, and `@./name` means the file.
- **Only a typed `@` counts**, as for a file: not one that was pasted, not on a line that starts with `/`
  or `!`, not in a conversation opened from `/agents`, and not in the task of `servo run`.
- **A name that matches no agent is a file mention**, so a misspelled agent is sent as typed to the main
  session with the warning a missing file gives.
- With the `agents` plugin off, `max_depth` at `0`, or a project that is not trusted, the agents that
  are then missing are not matched, and `@` names files only.

## What the main session is told

The model gets the line exactly as typed. With it goes one developer message, written by Servo, which
names each agent mentioned and what is running:

```
The owner's message names these agents, and you do the delegating. Give each the part of the message meant for it, when that part is due, with what it needs to know from this conversation. If the message has no task for one, take the task from the conversation, or ask the owner when there is none.
- @reviewer: none is running. Start a new one with: agent start --agent reviewer "<task>"
- @tester: agent 2 is running. To go on with its work, message it with: agent send 2 "<message>". Start a new one with: agent start --agent tester "<task>"
```

- **The line is an ordinary message**: it waits or steers while a turn runs, runs the `user_message` hooks, can carry
  attached files, and names the session.
- The note holds only definition names, IDs, and states, and no words from a definition or a model.
- **The first agent-mention note in a conversation also carries the `agent start` help** (planned with `S942`): a separate quiet harness (`developer`) message holds the `agent start` help page, so the model has its options without asking. It is sent once while it stays in context, also across a resume; when a compaction or a context edit has dropped it, the next note sends it again. It is harness-authored text and agrees with the note's rule.
- It is written when the message is delivered, right after it, also when it joins a running turn. So a
  line that waited names what is running then, and a line that was taken back leaves no note.
- An agent that the line names more than once has one line in the note, which also says how often, and that the owner
  wants that many separate agents.
- A queued agent counts as running, and one that has ended does not. With several, the line lists each ID. Whether to message
  one or start another is the model's choice. A definition that cannot start because its model is unknown says so.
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
- **`Enter` locks a name in** with a space after it, and the next one sends the line. A name that starts a longer one,
  as `echo` does `echo2`, keeps the [list](../DESIGN.md#completion-list) open.

## Contracts

The session decides what a mention means, because a terminal can be a
[client of a session in another process](detached-sessions.md#the-connection).

- **The `agents` plugin is a [`NameSource`](plugin-system.md#other-contribution-traits) for `@`**
  ([mention.rs](../../plugins/agents/src/mention.rs)). `holds` knows the definitions, `note` writes the note
  that [the main session is told](#what-the-main-session-is-told). It starts nothing. Core knows
  nothing of definitions.
- **A surface marks an agent mention as it marks a file**, in `Input::expand`, and the session tells them apart.
- **A row of `complete` has `kind: "agent"`** when it is an agent. That is also how the field knows that a whole name is
  one. Which are running, and from which definition, the field reads from the session's agents and its log.
- **`agent.directed {id, label, started, text}`** in the main session's log records what the owner did with `/agents`, written when
  the agent has the words. The record adds nothing to the conversation where it stands, because a reply may be under way.
- **`agent.directions {msg_id, content, directed}`** tells the model of the records whose `seq` are in `directed`, as one
  `user` message with a part for each, right after a `developer.message` that names the agents. Both are written before the next
  request. A record that no `agent.directions` names has not been read yet, also after a crash. It is an event of its own, so that nothing
  that looks for what the owner told this session finds the words in it.
- **`developer.message` has `quiet`** when only the model needs it, as for both kinds of note here, so a surface shows no line for it.

These events are in version 10 of the event schema.

## Testing

[End-to-end tests](../../testing/e2e/tests/tui/mentions.rs) cover every row, and are the acceptance test for `F178`. The terminal in them is a client of a session in another process.

| Area | Cases |
|---|---|
| To the main session | A mention at the start, in the middle, and alone; two agents; one agent twice; two running; the note names what runs at delivery, after a wait in the queue and when steered; a line taken back leaves none; the first note carries the `agent start` help, a resume does not repeat it, and the next note after a compaction dropped it does |
| Names | A file with an agent's name and `@./name`; a quoted name; ending punctuation; another case; a misspelled name; a pasted `@`; a `/` and a `!` line; a conversation with an agent; `servo run`; a label that is no definition; the plugin off; an untrusted project |
| Recovery | `/agents`: a crash after an agent was started or told something and before the next request: the model is told once, after the resume; one while a reply is under way does not change what was already sent |
| Field | Agents before files; the top edge; a running agent's row; the color of an agent, a file, and a half-typed name; a name that starts a longer one; a client in another process |

## Decisions

| Decision | Why |
|---|---|
| The main session always does the delegating, also for a line that starts with one agent | The owner writes `@reviewer review this`, or only `@reviewer`, and the session knows what `this` is. A line straight to the agent was built first and dropped when the owner tried it |
| Two mentions of one agent ask for two agents | It is what the owner expects of naming it twice |
| The agent wins over a file of its name | Few files have such a name, and `@./name` still reaches them |
| Agent mentions are purple, file mentions blue, and a paste gray lavender | Both mentions start with `@`, and the color tells them apart. A paste had the same purple |
| What the owner tells an agent with `/agents` reaches the main session in the `user` role | Pasted text must not gain developer authority |

## Out of scope

- **Agents that a sub-agent started.** The note does not list them, and the owner messages those from `/agents`.
- **Options in a mention**, such as a model or a worktree. The definition sets them, or `/agents start` does.
- **Mentions in what a model writes.**
