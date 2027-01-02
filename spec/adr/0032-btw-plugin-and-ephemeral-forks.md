---
type: Architecture Decision Record
title: "ADR-0032: Side questions are a published plugin over an ephemeral fork and an aside box"
description: Ship F55 as servo-agent-plugin-btw, a published crate, asking an in-memory fork that keeps the tool schema and refuses every call, and showing the answer through a new aside seam instead of the conversation.
tags: [spec, adr, plugins, sessions, frontends]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-19T00:00:00Z" }
---

# ADR-0032: Side questions are a published plugin over an ephemeral fork and an aside box

**Status**: Accepted
**Date**: 2026-12-19
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md)
**Amended by**: [ADR-0100](0100-a-side-question-outlives-its-sidebar.md) · [ADR-0115](0115-every-request-leaves-a-usage-record.md) · [ADR-0192](0192-what-servo-asks-for-itself-is-kept.md)

## Context

`/btw` (`F55`) asks the model a question about the conversation without adding to
it. It has to work while a turn is running, because that is when a person has the
question, and it must leave nothing behind: no message in the transcript, no record
in the log, no session in a listing. [ADR-0003](0003-fixed-loop-drivable-sessions.md)
promised that this feature, like subagents, would need no change to the loop.

Five constraints meet here:

- A session is owned by its actor task. While a turn runs the actor serves only
  calls that need nothing from the session, so a handle cannot build a request from
  the session's private state.
- A request is built in one place, `Session::round`: the prompt, the context
  policy's view, the tool schema, the parameters, the effort, the redaction pass,
  and the attachments. A second builder would drift from it.
- A provider's prompt cache reads the longest prefix two requests share, and the
  tool schema is part of that prefix. A side question that drops the schema pays
  for the whole transcript again.
- The only log-free model call today is the session title, which is one request
  with its own prompt and no transcript. A side question needs the transcript.
- A plugin the CLI links must be published
  ([ADR-0013](0013-publish-the-secrets-plugin.md)).

## Decision

### A removable, published plugin

`servo-agent-plugin-btw` (plugin id `btw`) registers `/btw <question>` and nothing
else. It depends only on `servo-agent-sdk`. The CLI links it, so it joins the
published set, under the `servo-agent` prefix and
FSL-1.1-MIT with a `LICENSE.md`.
[ADR-0042](0042-published-set-from-manifests.md) derives its membership and
order from the manifests, placing it before `servo-agent`; the release skill
checks it in the sparse index with the rest of the derived published set.
Disabling the plugin removes `/btw`.

### The question is asked of an ephemeral fork

`SessionHandle::ephemeral_fork` is a defaulted SDK method that refuses. The core
handle answers with a second, in-memory session built from the events the session
has committed, cut at the last point a new message can follow: a call still
running, and the reply that announced it, are left out, because a transcript that
ends in an unanswered call is invalid on the wire. It runs the same prompt, tool
schema, model, parameters, effort, and context policy the session has now, behind
the inherited redaction boundary, so what it sends is the session's next request
with one more user message.

The fork has no hooks, no commands, no dispatcher, no summarizer title, and no log:
its events and blobs are in memory (reads of existing blobs fall through to the
session's store), and it ends when the last handle on it drops, which cancels an
answer still in flight. It works while a turn is running; the session publishes
what a fork needs into a cell its handle reads, the way it already publishes its
context and its model. A session with nothing committed refuses, because there is
nothing to fork.

There is no `ForkSpec`. The planned `ephemeral: false` would duplicate
`SessionManager::fork`, a fork that runs tools would need on-disk shims and so
would not be ephemeral, and nothing needs `at_seq`. The method is named for what it
makes so that the plugin fork of a stored session (`S246`) keeps the name `fork`.

### The tool schema stays and every call is refused

The fork is offered the session's tool schema and refuses any call the model makes
anyway, with the answer a session with its tools disabled already gives ("tools are
disabled in this session; reply in text"), and the loop goes on so the model then
answers in text. Nothing runs. The question is framed as a side question that
cannot run commands, so a call is rare. Keeping the schema is what keeps the
provider's cache covering the transcript.

### The answer is shown apart from the conversation

`FrontendServices::aside(title, reply)` is a defaulted SDK method. A surface that
can float a box returns at once and owns the `reply` future: the conversation
keeps drawing, the box shows a pending state and then the answer or the error, and
closing the box before the answer lands drops the future, which drops the fork.
The default waits and prints the answer under its title, for a surface with
nowhere to float one. The terminal surface draws a centred box in the picker's
language that closes with a key and leaves the view as it was.

Leaving the view as it was also needs the line that asked to stay off it, so
`SlashCommand::echoed` is a third defaulted SDK method: `true` for every command,
`false` for `/btw`. The line is still kept in the prompt history, because recall
is the person's own record on their own machine and the model never reads it.

### Side requests are not recorded

The fork's requests are not in the session's log, so they are not replayable and
not counted by usage or telemetry. The budgeting plugin
([ADR-0029](0029-publish-the-budgeting-plugin.md)) is a pair of hooks over the
session's own log, and the fork runs no hooks, so a spend limit neither counts a
side question nor stops one. Each is one request a person asked for, carrying the
conversation, so the limit is a guardrail with one more documented hole, listed
with the others in the budgets concept page. A budget that must cover them is a
later change to the fork, not to the loop.

### The box's keys are rows of the keymap

Every key the terminal answers is a row of one table (`F93`), so the aside box is
a keymap context of its own: closing, scrolling a row
or a page, and the ends are actions with default keys, `keybinds.json` can move
all of them but Esc and Ctrl+C, `/keybinds` lists them, and the status row and the
box's top edge name the keys it answers to.

## Alternatives Considered

### A log-free request on the handle, shown with `print`

One more handle method that sends a single request, as the title does.

- **Why rejected:** it needs a second request builder that must be kept in step
  with `Session::round`, and what `print` shows stays in the view for the rest of
  the session.

### A tool-free child session

`spawn(ChildSpec::new(..).without_tools())`, as `/compact` does.

- **Why rejected:** a child has a log directory, and the parent's log records
  `child.spawned` with the question in its spec, so the exchange would persist.

### Omit the tool schema

- **Why rejected:** the request diverges from the cached prefix at the tool
  definitions, so every side question bills the whole transcript uncached.

### `fork(ForkSpec)` as the spec sketched

- **Why rejected:** see the decision above: two of its three fields have no caller.

### Wait for the answer inside the command

- **Why rejected:** the terminal awaits a slash command in place of its event loop,
  so the running turn would stop drawing until the answer landed. `aside` hands the
  future to the surface instead.

## Consequences

- **Easier:** any frontend can show an answer apart from the conversation, and the
  ephemeral fork is a seam later features can reuse. The `/btw` plugin needed no
  change to the loop's control flow: core gained a fork constructor and a flag that
  refuses calls, which is the evidence `spec/product/open-questions.md` asked for.
- **Harder:** every published crate moves in step at each release. A fork runs no hooks,
  so a `ModelRequest` hook that rewrote the session's last request leaves the fork's
  prefix different and costs a cache miss, not a wrong answer. The box is modal:
  typing into the prompt waits until it closes. A fork has no round cap, so a model
  that answers every refused call with another call is refused without end until
  the box is closed; capping refused rounds in the fork is the upgrade. A fork holds
  its session's store weakly so it never keeps the session's directory open, and so
  cannot read the session's blobs once the session is gone.

## Related

[ADR-0003](0003-fixed-loop-drivable-sessions.md) · [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0019](0019-model-managed-context-by-edits-and-priority-selection.md) · [ADR-0028](0028-worktree-plugin.md)
