---
type: Architecture Decision Record
title: "ADR-0018: Model-managed context is committed edits applied by an SDK policy, selected by manifest priority"
description: Context edits are committed events applied live and on replay by an SDK-owned policy, and the host selects the highest-priority registered policy so a wrapping plugin can outrank the one it wraps.
tags: [spec, adr, plugin, context]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-17T00:00:00Z" }
---

# ADR-0018: Model-managed context is committed edits applied by an SDK policy, selected by manifest priority

**Status**: Proposed
**Date**: 2026-12-17
**Deciders**: @brandonburrus

## Context

`F10` lets the model manage its own context (`context drop`, `summarize`, `pin`)
and `F11` compacts it from a removable plugin. Both must change what the model
is shown without touching the loop ([ADR-0003](0003-fixed-loop-drivable-sessions.md))
and without deleting the log, and a resumed session must show the model the same
view the live one did. `S129` added `Registry::context_policy` and
`ContextPolicy::view(&SessionSnapshot)`, but host selection preferred the
`identity` policy, so any other registered policy was listed and never used. A
plugin may depend only on `servo-agent-sdk`, so a compaction plugin cannot wrap a
policy that lives in another plugin or in core.

## Decision

### Edits are committed events

`context.edit { op, msg_ids, text? }` is a committed event. `op` is `drop`,
`summarize`, `pin`, or `unpin`. The fold carries the edits, in log order, on
`SessionSnapshot.edits`, and a live session's history carries the same list, so
the same log produces the same snapshot live and after a resume. Messages are
never removed from the log or from the snapshot's `messages`.

An edit is checked where it is made: it must name at least one message the
session holds, and a summary needs text. A refused edit commits nothing. The view
ignores an id it cannot find, so a log never becomes unreadable.

### The edit-applying policy lives in the SDK

`EditContextPolicy` (id `core.edits`) applies the edits in log order. A pinned
message ignores a later `drop` or `summarize`, and a pin never brings back a
message an earlier edit removed. A tool result has no message id, so it follows
the assistant message that made its call: a call and its result are kept,
dropped, or summarized together. A summary replaces its messages with one user
message where the first of them stood.

The `context` plugin registers the policy; a plugin that compacts wraps it by
delegation, which is how policies compose ("policies compose by wrapping, not
through the registry").

### The host selects by manifest priority

The host selects the policy of the enabled plugin with the highest
`Manifest::priority`; a tie keeps the first registration, and `identity` is
chosen only when nothing else is registered. Highest wins, the opposite of hook
and prompt ordering, because a policy that wraps another must outrank it. There
is no `context.policy` config key. Selection applies wherever the policy set is
built: session start, a child's start, and `/reload`.

Because a policy is a removable plugin's contribution, disabling the plugin that
supplies the policy in use is no longer refused: the host falls back to the next
policy at the next reload, and a session never has none.

### Reading and editing context from a command

`SessionHandle::context()` reports the messages an edit can name (id, role, size),
the input tokens the last reply reported, the model's limit, and the edits so far.
`SessionHandle::edit_context(edit)` commits one. Both default to an error. The
handle a command runs with and the handle a frontend drives implement them; a
child handle does not. A command cannot ask the session it runs inside, which is
blocked on the command, so the session publishes what a command may read into a
cell the handle holds and the handle commits edits to the log directly. The next
request carries an accepted edit.

### The window is configuration

The model's context window is `providers.<name>.models.<id>.context_window`, a
positive whole number of tokens, user-only like the other model-profile keys. There
is no built-in guess: an unset window is unknown, and the meter and `context usage`
say so. Hooks read it through the session context, so a model switch or a reload
changes what the meter measures against.

## Alternatives Considered

- **A `context.policy` config key:** rejected by `S129`; the selection is the
  host's, and a key would let a configuration choose a policy over the plugin that
  installed it.
- **Deleting or rewriting log records:** loses what the model actually saw and
  breaks replay; edits are additive records.
- **Addressing tool results by call id:** a second id space for every command; the
  assistant message that made the call is already addressable and removing it
  without its results would be an invalid conversation.
- **The edit-applying policy in a plugin, wrapped by a plugin:** a plugin may
  depend only on the SDK, so a wrapping plugin could not name it.
- **Selecting by plugin list order:** the order is the build's, not a statement
  about which policy should win when both are present.

## Consequences

- A build with `context` shows the model edited views; a build without it shows
  the identity view and has no `context` command.
- `context.edit` is a new event type, so older readers see an event they do not
  know; the roadmap's log-compatibility items (`S212`) cover that.
- A policy that rewrites the view makes `model.request` carry `messages_blob`, so
  a replay of a request reproduces the bytes that were sent.
- An edit rewrites the prefix a provider caches from the first message it
  changes. Stating that consequence belongs to prompt caching (`S351`, `F102`),
  which is not built yet.

## Open

`servo-agent` links `servo-agent-plugin-context` unconditionally, and that crate
sets `publish = false` like every crate outside the published set
([ADR-0013](0013-publish-the-secrets-plugin.md), [ADR-0016](0016-publish-the-sandbox-plugin.md)).
A published crate cannot depend on an unpublished one, so `cargo publish -p
servo-agent` fails until the owner either publishes the plugin (a new ADR that
amends ADR-0013, plus `scripts/publish-crates.sh` and the `release` skill) or
stops linking it unconditionally. The `release` skill's dry run is where this
surfaces; nothing in the delivery gate checks it.
