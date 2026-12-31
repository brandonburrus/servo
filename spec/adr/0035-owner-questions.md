---
type: Architecture Decision Record
title: "ADR-0035: Owner questions are a separate, owner-only plane; the answer is command output, never approval"
description: "Ship F29 as a core-owned ask-user command over separate question events, IDs, outcomes, and a typed owner registry, pausing only the bash deadline while an owner-capable surface asks a free-form or single/multi-select question with an optional title; headless and child sessions never see it."
tags: [spec, adr, protocol, sessions, frontends]
status: stable
generated: { by: "copilot-cli/1.0.126", at: "2026-12-19T00:00:00Z" }
---

# ADR-0035: Owner questions are a separate, owner-only plane; the answer is command output, never approval

**Status**: Accepted
**Date**: 2026-12-19
**Deciders**: @brandonburrus
**Amended by**: [ADR-0129](0129-search-starts-as-a-trial-and-halts-at-its-limit.md), [ADR-0174](0174-a-question-can-wait-while-the-model-works.md)
**Relates to**: [ADR-0018](0018-sandbox-escalation-in-the-tool-path.md)

## Context

A model running a bash command cannot ask the owner a question and wait for the
answer. `FrontendServices::ask` is slash-command-only, single-line, and
unlogged; reusing it would make a model-authored question look like a harness
control. A model often needs more than free text — a single choice or several
choices — and a long question reads better under a title it supplies. Reusing
approval events or `ApprovalDecision` would let an answer look like permission.
The bash call's fixed deadline would also kill the call while the owner is still
typing. Headless and child sessions have no owner to ask, and an approval flag
must never answer a question.

## Decision

### One separate question plane

`question.requested { question_id, call_id, question, title?, choices?, multiple }`
and `question.resolved { question_id, outcome }` are separate from approvals.
The additive fields have serde defaults and omit absent values; `multiple` is
always written, so older events decode as free-form, untitled, single-choice
requests. `QuestionId` has the `q_` prefix, and `QuestionOutcome` is `answered`,
`declined`, or `cancelled`; these types cannot deserialize as approvals or
`ApprovalDecision`. A `QuestionRecord` on `Snapshot.questions` stores the
redacted question, title, choices, `multiple`, and outcome only. The answer is
never stored in a question event, snapshot, or log field: it travels as the
command's stdout through the normal bash/tool-output path. No transcript message
is added for the question events. Only an existing sandbox escalation grant
permits a rerun.

### One core command and an owner-only catalog

The core plugin registers
`ask-user [-t <title>] [-c <choice>]... [-m] [--] <question>...` with
`Command::requires_owner() -> true`; it is not a plugin and adds no model tool.
Options are recognized only before the first positional argument; `-t/--title`,
`-c/--choice` (repeatable), `-m/--multiple`, `--title=`, `--choice=`, and `--`
are accepted. Arguments after `--` keep leading dashes, and the question
arguments join with single spaces while embedded newlines survive; outer
whitespace is trimmed. A missing question, invalid option, or invalid request
exits `2` with a usage diagnostic. The owner answers through
`CommandIo::ask_question` → `QuestionHost` → the per-call host the dispatcher
builds with the call ID, cancellation token, shared `OwnerRequests`, event
emitter, and shell clock. A live answer is written to stdout verbatim (a final
newline only if absent); decline, cancellation, empty answers, invalid choice
responses, and unavailability write stderr and exit nonzero with empty stdout.
Help and summary state that an answer is information, never permission.

### Question request metadata and validation

`QuestionRequest` carries `question: String`, `title: Option<String>`,
`choices: Vec<String>`, and `multiple: bool`, with `new`, `with_title`, and
`with_choices` builders. The question keeps its exact whitespace and must be
non-blank; the title and every choice are trimmed, non-blank, and single-line;
choices must be distinct; `multiple` requires at least one choice. The dispatcher
validates, redacts the question, title, and choices, and validates again after
redaction so a redacted field cannot become blank or collide. A free-form
request accepts only `Answered(String)` with a non-blank answer. A choice request
accepts only `AnsweredChoices { choices, context }`: exactly one offered choice
for single-select, or one or more distinct offered choices for multi-select, plus
optional non-blank context. The owner registry validates this shape before
resolving, and `ask-user` prints choices joined with `\n` and appends `\n\nAdditional
context:\n` plus the raw context when present. The choice list is display metadata
and a constraint on the answer, never permission: every choice remains
information the model reads from stdout.

`SessionHandle::resolve_question(&QuestionId, QuestionReply)` forwards to the
same shared `OwnerRequests` registry; unknown, stale, already-resolved, and
wrong-surface requests are refused. The registry shares plumbing with approvals
but keeps separate maps, IDs, and outcomes. The visible command catalog is
filtered by the explicit owner-surface capability: TUI sessions have an owner;
headless (`servo run`) and child sessions do not, so
`ask-user` is absent from their prompt index, shims, dispatcher, and child
grants, and no question host exists there. A direct call without an owner emits
no event and refuses.

### Paused bash deadline, not a question timeout

A per-call pausable clock is keyed by `CallId` and pauses the bash timeout
(ref-counted for multiple pending questions) while a question waits; resuming
arms the remaining budget. Reading output, process supervision, and
cancellation continue. Turn cancellation, a dropped invocation, or session
cleanup cancels the pending question, records `Cancelled` once, and stops the
call. Recovery closes dangling `question.requested` records with `Cancelled`;
a fork copies answered/declined history and closes any copied pending request
`Cancelled`.

### Question TUI modal

The TUI keeps a FIFO queue, the current question, free-form draft text, and the
choice cursor, checked set, and optional context draft for choice questions; the
prompt draft stays untouched. The box title is `Question`, or the sanitized model
title from `-t`. It carries no `?`, no permission disclaimer, and no send arrow.
While the box is visible, the activity line above it shows a spinner and dim
`Waiting for user input...`. Free-form uses Enter to submit, Shift+Enter
to insert a newline (the prompt's editor handles the same editing keys and wrapping),
and shows `Enter Submit`, `Shift+Enter Newline`, `Esc Decline` in the status hints.
A single-select question draws the choices with a pointer and accent on the current
row, moves and wraps with `j`/`k` or Up/Down, and submits the highlighted choice on
Enter; multi-select adds checkboxes, toggles the current row with Space, and submits
all checked choices in offered order on Enter, refusing an empty selection with an
alert. Both choice modes add an optional context field below the choices when room
allows: `Tab`/`Shift+Tab` toggles focus between choices and context, focused context
places the caret and accepts editing and `Shift+Enter` newlines, and Enter submits
from either focus, sending `AnsweredChoices` with non-blank context only. Choice
hints show `j+k Move`, `Tab Context`, and Enter/Esc; focused context swaps to
`Shift+Enter Newline`, `Tab Choices`, `Enter Submit`, and `Esc Decline`. The prompt's
movable alternate submit still submits. A whitespace-only free-form submit is
refused with an alert and stays in the box. Esc declines locally, and Ctrl+C keeps
interrupt semantics. While the question box is visible and no approval or startup
box takes precedence, the turn and total duration timers and transcript duration
clocks are hidden; approval/startup hides and restores the question box, draft,
chosen rows, and context, and cached frames are invalidated when timer visibility
flips. Replay never opens a question modal.
Failed resolution dismisses locally and lets the later event or error reconcile.
The existing TUI loop and modal seams are used; the ARCH-29 overlay refactor
remains deferred.

## Consequences

- Questions cannot be mistaken for permission, and headless runs cannot block
  waiting for a person.
- `servo-agent-sdk` gains additive question types (`QuestionRequest` with title,
  choices, and `multiple`; `QuestionRecord` metadata), a defaulted
  `Command::requires_owner`, `QuestionHost`, `CommandIo::ask_question`, and a
  defaulted `SessionHandle::resolve_question`; public fakes refuse by default.
- Redaction can change question metadata, so the dispatcher revalidates after it
  and the owner registry rejects answers that do not match the offered choices.
- Long owner waits no longer consume the bash timeout budget, while active
  command time still expires and cancels the question.
- The prompt index, shims, and dispatcher now share one visibility filter rather
  than inferring capabilities from approval policy.
- ARCH-29's overlay stack is not part of this change.
