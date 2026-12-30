---
type: Technical Spec
title: Handoff
description: "The planned /handoff: how a long session hands its work to a fresh one, with a starting message that the owner edits before it is sent."
tags: [spec, tech, tui, sessions]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Handoff

**Status**: Proposed, nothing built. The owner approved the command on 2026-12-30, not yet this design or its texts · **Owner**: @brandonburrus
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
/handoff [what the next session should do]
```

1. Servo asks the session's own model to write the message. The [activity line](../DESIGN.md) says `Writing the handoff`, and `Esc` stops it with nothing changed.
2. A new session opens in the same folder or worktree, on the same model, effort, and permission mode. Its prompt field holds the message, and one line above it says where it came from.
3. The owner edits it and presses `Enter`. Until then nothing is sent, and a session that was left without sending is [not kept](detached-sessions.md).

Without words, the message is about what is left to do. The screens are in the [mock](https://claude.ai/artifact/MBMRvSo7UbddHbSbo45PC4).

- **The earlier session stays** as after `/new`: it is saved, it is in `/sessions`, and what runs in it goes on there. A line names jobs and agents that stay behind, because the new session can't see them.
- **What doesn't come along**: approvals given for the session, its goal, its budget's use, its pins, and its attachments. Limits of the config apply afresh.
- **Refused** while a turn runs, in a session with no finished turn, and from an agent. A message that is already in the prompt field stays in the earlier session.
- **`/sessions` and `/inspect` show the link** in both directions. `session.created` gets an optional `handed_off_from`, and the earlier log is not changed.
- **Everywhere.** `servo rpc` gets `session.handoff`, which answers with the text, so the Mac app and the web show the same draft in their field. An editor over ACP doesn't offer it, because it can't put text in the field.

## Writing the message

It is a side request, as a `/btw` question is: an ephemeral fork on the session's model. It is offered the same tools, which keeps the cache, and every call is refused. The provider has the conversation in its cache, so it costs little more than its answer. A smaller model would
have to read all of it anew. It counts in `/cost` as `Handoff`, and in the session's budget.

The proposed text for the model, all of it new:

```text
The user is moving to a new session that knows nothing about this one. Write the first
message for it, as the user would write it.

Next: {what the user typed, or "whatever is still left to do here"}

Say what the goal is, what is done, what was decided and why, and what failed and should not
be tried again. Name the files that matter by path. Leave out everything the next step
doesn't need. Say what is unfinished or untested. End with the task.

Answer with the message only.
```

The new session's model reads what the owner sends as a user message, and is told nothing else, so it can't take the earlier session for something it can open.

**The draft is not the owner's word for a permission.** A model wrote it, and text from a web page or a file could have found its way in. The log says which message began as a draft. The [reviewer](auto-permissions.md) of
`auto` gets only what the owner typed after `/handoff` as theirs, as it leaves out the text of an MCP prompt today. So "push it when it is done" in a draft permits nothing.

- At most 2,000 tokens are asked for. A reply that is cut off is shown with a line that says so.
- Known secrets are taken out, as from every request and reply.
- When the model fails, the line says why, and the owner is where they were. `/handoff` again tries once more. A [backup model](provider-setup.md#backup-models) is used as in a turn.
- When the conversation is too long for the model, the request is made from the view that compaction would leave.

## Left out

- **Servo suggesting or starting a handoff.** The owner acts ([ADR-0146](../adr/0146-the-model-or-the-user-acts.md)).
- **A `handoff` command for the model.** An agent already does work apart from the conversation.
- **Reading the earlier session from the new one**, which is out of scope for [every session](session-library.md#out-of-scope).
- **A handoff to another harness.** The owner can copy the text out of the field.

## Tests

With and without words; stopped while writing; a failed and a cut off reply; left without sending; jobs and an agent that still run; a worktree; a secret in the conversation; the link in both sessions; the draft over `servo rpc`.
