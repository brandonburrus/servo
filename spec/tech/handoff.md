---
type: Technical Spec
title: Handoff
description: "How a long session hands its work to a fresh one, an agent, or a workflow, with a starting message that the owner edits before it is sent."
tags: [spec, tech, tui, sessions]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Handoff

**Status**: Built. The owner approved the screens and the text for the model on 2026-12-30 · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F217`)

A long session costs more with each message and loses its thread. Compaction keeps it going with a summary that nobody reads first. `/handoff` starts a fresh session
instead, with a first message that says what matters for the next step, and the owner reads and edits it before it is sent.

| | `/compact` | `/fork` | `/handoff` |
|---|---|---|---|
| Conversation | The same, shortened | A copy | None: one message |
| Good for | Going on with the same work | Trying another way | The next piece of work |
| Who checks the text | Nobody | | The owner, before it is sent |

## The command

```
/handoff [@agent | /workflow] [what comes next]
```

1. Servo asks the session's own model to write the message. The [activity line](../DESIGN.md) says `Writing the handoff`, and `Esc` stops it with nothing changed.
2. The prompt field holds the message. It counts as pasted, so a `!`, `/`, or `@` that the model wrote does nothing, and what the owner types into it works as always. One line above it says where it came from, and one says [who gets it](#who-gets-it): a new session on the same model, unless the owner chooses otherwise.
3. The owner edits it and presses `Enter`. Until then nothing is sent and no session, agent, or workflow is started. `Esc` goes back and drops the message.

Without words, the message is about what is left to do.

### Who gets it

`Tab` opens a list. Naming an agent or a workflow in the command chooses it from the start, and the owner still reads the message first.

| Choice | What happens |
|---|---|
| A new session | The owner carries on there, in the same folder or worktree and permission mode, on this session's model and effort or on another of the models that `/model` offers. `←` and `→` change the effort |
| An [agent](subagents.md) | The message is its task, as with `/agents start`. The owner stays in this session, and the report comes back here. The effort of the definition can be changed for this one |
| A [workflow](workflows.md) | The message fills its one required text input, or the one the owner picks. The usual form asks for the others. It runs from this session |

- **A workflow with no text input** is in the list and can't be chosen, with the reason.
- **Nothing is remembered.** Each handoff begins with a new session on the same model.
- **The model that writes the message is told who gets it**, by one line: `It goes to: {a new session | the agent <name>: <its description> | the workflow <name>: <its description>}`. Choosing somebody else afterwards does not write it anew.

### Around it

The screens are in the [mock](https://claude.ai/artifact/MBMRvSo7UbddHbSbo45PC4).

- **With a new session, the earlier one stays** as after `/new`: it is saved, it is in `/sessions`, and what runs in it goes on there. A line names jobs and agents that stay behind, because the new session can't see them. The new session gets no worktree of its own, whatever `worktree.auto` says.
- **Files** that the owner attaches to the message go to a new session. For an agent or a workflow the message is refused and stays in the field.
- **A message that can't be sent** stays in the field, with the reason above it.
- **What doesn't come along**: approvals given for the session, its goal, its budget's use, its pins, and its attachments. Limits of the config apply afresh. A [plan](plans.md#handing-a-plan-off) that is worked on does come along, with its files and tasks.
- **Refused** while a turn runs, in a session with no finished turn, and from an agent. A message that is already in the prompt field stays in the earlier session.
- **`/sessions` and `/inspect` show the link** in both directions. `session.created` has an optional `handed_off_from`, and the earlier log is not changed. A fork has none.
- **Everywhere.** `session.handoff` answers with the text over the [session connection](protocols.md#session-connection) and `servo rpc`, and `session.handoff.stop` stops it, so the Mac app and the web can show the same draft in their field. An editor over ACP doesn't offer it, because it can't put text in the field.

## Writing the message

It is a side request, as a `/btw` question is: an ephemeral fork on the session's model. It is offered the same tools, which keeps the cache, and every call is refused. The provider has the conversation in its cache, so it costs little more than its answer. A smaller model would
have to read all of it anew. `/cost` and the session's budget count it [as they do a side question](usage-records.md#side-questions-and-titles).

The text for the model, which the owner approved word for word:

```text
The user is handing work to someone who knows nothing about this session. Write the
message for them, as the user would write it.

It goes to: {a new session, or the agent or workflow with its description}
Next: {what the user typed, or "whatever is still left to do here"}

Say what the goal is, what is done, what was decided and why, and what failed and should not
be tried again. Name the files that matter by path. Leave out everything the next step
doesn't need. Say what is unfinished or untested. End with the task.

Answer with the message only, in at most 1,000 words. No command can be run for it.
```

The new session's model reads what the owner sends as a user message, and is told nothing else, so it can't take the earlier session for something it can open.

**The draft is not the owner's word for a permission.** A model wrote it, and text from a web page or a file could have found its way in. `user.message` says which message began as a draft with `drafted`, and its `typed` is then what the owner typed after `/handoff`. Every screen, search, and export shows the whole message. The [reviewer](auto-permissions.md) of
`auto` gets only what the owner typed after `/handoff` as theirs, as it leaves out the text of an MCP prompt today. So "push it when it is done" in a draft permits nothing.

- The text asks for at most 1,000 words, and the request has the output limit of a turn. A reply that is cut off is shown with a line that says so.
- Known secrets are taken out, as from every request and reply.
- When the model fails, the line says why, and the owner is where they were. `/handoff` again tries once more. A [backup model](provider-setup.md#backup-models) is used as in a turn.
- The request holds what the session's next one would. When that is too long for the model, the line says so, and `/compact` makes room.

## Left out

- **Servo suggesting or starting a handoff.** The owner acts ([ADR-0146](../adr/0146-the-model-or-the-user-acts.md)).
- **A `handoff` command for the model.** An agent already does work apart from the conversation.
- **Reading the earlier session from the new one**, which is out of scope for [every session](session-library.md#out-of-scope). [`session ask`](session-messages.md#asking) asks it a question.
- **A handoff to another harness**, except to [`@claude-code` and `@codex`](program-agents.md) once they are agents. They take no model or effort. For others the owner can copy the text out of the field.

## Tests

[Writing it](../../core/src/aside/tests/handoff.rs), [the draft and the list](../../plugins/tui/src/handoff/tests.rs), [the command](../../plugins/tui/src/frontend/slow/handoff.rs), and
[the real program](../../testing/e2e/tests/tui/handoff.rs), also [over the connection](../../testing/e2e/tests/connection.rs). They cover: with and without words; stopped while writing; a failed and a cut off reply; left without sending; jobs and an agent that still run; another model and effort; an agent and a workflow, named in the command and chosen in the list; a workflow without a text input; a secret in the conversation; and the link in both sessions.
