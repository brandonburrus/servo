---
type: Architecture Decision Record
title: "ADR-0030: A person's shell command is a session call with its own events, folded to a user message"
description: A frontend can ask a live session to run a command for the person through the session's executor, outside any turn; the command and its output are committed as shell events and folded into the model's context as one user message.
tags: [spec, adr, protocol, sandbox]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-18T00:00:00Z" }
---

# ADR-0030: A person's shell command is a session call with its own events, folded to a user message

**Status**: Accepted
**Date**: 2026-12-18
**Deciders**: @brandonburrus
**Amends**: [ADR-0003](0003-fixed-loop-drivable-sessions.md) · [ADR-0018](0018-sandbox-escalation-in-the-tool-path.md)
**Amended by**: [ADR-0074](0074-person-commands-and-learned-secrets.md)

## Context

`F28` (slice `S294`) lets a person type `!command` in the composer and run it
without the model. The command has to run somewhere. The terminal could spawn it
itself, but then it would bypass the session's executor and sandbox, its output
would live only on the screen, and the model would not know what the person had
just done to the working tree. The person wants the model to see it.

The model-facing surface does not change ([ADR-0001](0001-single-bash-tool-progressive-disclosure.md)):
this is not a second tool, it is a call a frontend makes on a session, like `send`
or `reload`, and it does not touch the loop ([ADR-0003](0003-fixed-loop-drivable-sessions.md)).

## Decision

### A drivable call, idle only

`SessionHandle::run_shell(command) -> CallId` asks a live session to run `command`
for the person and returns as soon as it has started. It has a default body that
refuses, so a handle that does not drive a session (a command's own handle, a
child's, a test stub) keeps that refusal, and the driven handle also refuses a
caller running inside the session (`reached_itself`), so nothing the model started
can reach it.

It runs only when the session is idle: no turn running or queued, and no other
command of this kind running. A turn owns the transcript, and a message committed
in the middle of one would land between a call and its result. A `send` or `steer`
made while the command runs queues behind it, the way a `send` queues behind a
turn. `interrupt()` stops the command, `wait_idle` and every question that asks
whether the session is busy cover it, and ending the session stops it.

### Same executor, same rules as `bash`

The command goes through the shell manager a `bash` call uses, so the session's
executor and sandbox apply, with the same environment (the strip list,
`SESSION`, `TERM=dumb`, a null stdin), the same default timeout, and the same
saved output: a long result is spilled to `$SESSION/outputs/bash-<n>.txt` under
the counter a `bash` call uses, so the numbering never repeats and continues after
a resume, and the spill is redacted before it is written.

`SERVO_BASH=1` stays set. The marker says a command's output reaches the model,
and this command's output does, so the agent access rule holds: a person's
command cannot start an interactive surface any more than the model's can.

### Events

`shell.started` (committed) records the command, as redacted, and the timeout in
force. `shell.output` (transient, never in the log) carries the output as it
arrives. `shell.finished` (committed) records how it ended with the fields a
`tool.finished` has, less `shell_reset` and `cwd`, plus `command` and the `msg_id`
of the message it became. The command's id is `shell_<n>`, minted from the counter
messages, turns, and approvals share, so it is monotonic for the session and a
resume continues above every id the log holds.

### Folded to a user message, not a tool result

`shell.finished` folds to one `{role: "user"}` message at the log position of the
event:

```text
<shell command="ESCAPED">
<the header and output a tool.finished of the same outcome folds to>
</shell>
```

`shell.started` alone folds to nothing. The message has the id the event carries,
so it appears in a request's `message_ids` and `context.edit` can drop or
summarize it like any message.

It is not a tool message because a `tool.finished` folds to a `{role: "tool"}`
message paired with a call in an assistant message, and a provider rejects a result
with no call. A person's command has no call. Inventing an assistant message to
carry one would put words in the model's mouth, and spend a request to do it. A
user message is the truth: the person ran this and is telling the model.

What the person typed and what the command printed are both the model's input,
and the block is the only thing that says where they end, so neither can close it
early. The command goes in an attribute with `&`, `"`, `<`, `>` and line breaks
escaped, and the output has its `</shell` and `<shell` neutralized the way the
`context_files` block does, in any letter case, because a model does not read
tags the way a parser does and `</SHELL>` closes a block as well as `</shell>`.

### No hooks, redaction applied

It is not a model call, so `ToolBefore` and `ToolAfter` do not run: a hook that
vetoes or rewrites the model's commands has no business with the person's own, and
`ToolAfter` could change what the model reads about something the person did.
Mandatory host redaction does apply, to the command before it is recorded and to
the output before it is committed, shown, or read: the command runs as typed and
the log, the broadcast, and the model get the redacted copy. Live output goes
through the stream redactor, so a secret split across two reads is not shown by
the read that completes it; the spilled file is written with the redacted text.

### Escalation is reused

A refusal by the sandbox is handled by the path [ADR-0018](0018-sandbox-escalation-in-the-tool-path.md)
describes, with the command's id where a call's id would be: `approval.requested`
names `shell_<n>`, so a frontend raises the same approval box and resolves it the
same way, and an approved rerun is the one result the command has. Offering
`allow_unsandboxed` is consistent with that ADR because a person typed the command
and only a person can choose it. A session that nobody asks answers by the headless
policy.

### Recovery

A resume that finds a `shell.started` with no `shell.finished` closes it with a
`shell.finished` marked `interrupted`, whose output says what became of it: the
note a `bash` call gets, from the executor's verdict on the process group
([ADR-0008](0008-reconcile-an-orphaned-command.md),
[ADR-0009](0009-record-a-reaped-command-in-the-log.md)) or that the outcome is
unknown. An approval that command was waiting on is denied first, a plugin command
it was hosting is closed, and the message gets an id above everything the log used.
The repair is for the log as a whole and not for the last turn, because a command
is outside every turn.

## Alternatives Considered

- **The terminal spawns the command.** Rejected: it bypasses the executor and the
  sandbox, nothing is recorded, and the model cannot see what changed.
- **A synthetic assistant tool call and its result.** Rejected: it forges a model
  message, needs a call id the model never issued, and every consumer of
  `tool.*` assumes a model made the call.
- **`tool.*` events with a flag.** Rejected: spans, the fold's call pairing, and
  recovery all treat a `tool.started` as a model's call, so a flag would change the
  meaning of an event that is already stable.
- **Queue the command behind a running turn.** Rejected: the person is looking at
  a prompt that did not run it, and its result would land in a conversation that
  moved on. The frontend says so instead.
- **Keep the output out of the model's context.** Rejected by the owner: the point
  of running it in the session is that the model knows. `context.edit` removes it.

## Consequences

- The event schema grew by three types, so a log holding `shell.*` events cannot be
  opened by an older build: a line it cannot read marks the log corrupt. The same
  cost [ADR-0018](0018-sandbox-escalation-in-the-tool-path.md) accepted for approval
  events, and why the change is breaking.
- The model reads what a person ran, which counts against the window. The fold is
  deterministic, so a resume shows it exactly what the live session did.
- A command's output is untrusted text in a message with the person's authority.
  Escaping keeps it inside its block, and it is no more trusted than a `bash`
  result, but a surface should not suggest otherwise.
- A fork keeps the command with the turn it follows and copies its saved output.
- A command a person ran is not traced as a span, and it is logged by the local log
  like any other event.
- A frontend that wants `!` while a turn runs has to refuse it or hold it itself.

## Related

[Tech spec: Protocols](../tech/protocols.md#event-schema) ·
[Tech spec: Executors](../tech/executors.md#person-run-commands)
