---
type: Technical Spec
title: Editing context from /inspect
description: "The planned actions on the /inspect page: marking messages and dropping, summarizing, or pinning them through context edits, with a size preview and the refusals that protect the running turn."
tags: [spec, tech, tui, context]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Editing context from /inspect

**Status**: Approved by the owner on 2026-12-24, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F26`: `S332`, `S333`) · **Decisions**: [ADR-0019](../adr/0019-model-managed-context-by-edits-and-priority-selection.md)

Today `/inspect` only shows the session's messages, and only the model can change what it is sent,
with the [`context` command](plugin-system.md#context-command). This design lets a person mark
messages on the `/inspect` page and drop, summarize, or pin them. Every change is one of the
`context.edit` events that exist, stated with its effect on the next request before it is applied.

The owner approved the keys, the refusals, and the SDK and connection additions below.
A change to one goes back to the owner before it is built.
Marking the rows of one reply together came with the new page (`S815`), and the owner is still to approve it.

## The page

`/inspect` opens the [page it opens today](surfaces.md), with marks and actions on the rows that are
messages of the model's view: a message, a reply, and the thinking and commands of that reply.

- **State:** the cell beside a row's figures says any of `pinned`, `out of view` (dropped), `summary`
  (a summary in force stands in for it), and `running` (part of the turn that is running), joined
  with `, `. The rows of one reply are one message and always have the same state.
- **`Space` marks a row**, with every other row of the same reply. A marked row starts with `[x] `, and
  the others with `[ ] ` once one is marked. `Space` does nothing on the page today. `Enter` opens a row.
- **`d` drops, `s` summarizes, `p` pins or unpins.** A key acts on the marked rows, or on the row
  under the cursor when none is marked. `p` unpins when every row it acts on is pinned. Otherwise it
  pins the ones that are not.
- **The status row** teaches `Space Mark`, `d Drop`, `s Summarize`, and `p Pin` after the page's own
  keys. The page uses none of these, nor `y`. Action keys are the command's and are not in
  `keybinds.json`.
- **A summary in force has no row of its own.** It stands in for messages that are listed as
  `summary`, so `/inspect` cannot drop, pin, or summarize it again.
- **State is read from two places.** `inspect()` gives the rows and `running`, a new field of
  `InspectedMessage`. `pinned_ids`, `removed_ids`, and `summaries` over the edits `context()`
  reports give the rest. Those edits come from the log, so they are never behind the rows.
- **The turn that is running** is the one whose `turn.started` is in the log with no
  `turn.finished`. Its messages are the ones that opened it and every message committed after it.
  What opened it is the `user.message`, or the `developer.message` and the `agent.report` after it,
  committed since the turn before it finished. A turn can open with none.
- **The page is read-only, as today,** when the context policy in force does not apply edits, or `context()` is
  refused. `ContextInfo` gains `applies_edits`, because no command can tell today. The host sets it when that policy
  is `core.edits` or wraps it, itself or through others, as `compaction` does. `identity` and a plugin's policy that
  wraps nothing do not count: the model would go on getting a message that the page says was dropped.

## The box

Nothing is applied before a person says yes. Drop, pin, and unpin ask in a
[picker](../DESIGN.md#picker), through `FrontendServices::pick`. The first row keeps, so the key
that opened the box cannot confirm it. `Esc` keeps too. The box, and any page with actions, discards
what was typed before its first frame, so nothing unseen is confirmed.

| Action | Question | Rows |
|---|---|---|
| Drop | `Drop 4 messages? This cannot be undone` | `Keep` · `nothing is changed`, then `Drop` · `~12.3k tokens smaller, 41% to ~29% · cache rewritten from msg_12` |
| Pin | `Pin 2 messages?` | `Keep` · `nothing is changed`, then `Pin` · `a later drop, summary, or compaction leaves them in view` |
| Unpin | `Unpin 2 messages?` | `Keep` · `nothing is changed`, then `Unpin` · `they can be dropped or summarized again` |

- One message reads `1 message`. Token counts read `820`, `1.2k`, or `34.5k`.
- **`, 41% to ~29%`** is the share of the model's window. It is shown only when the last reply
  reported its input tokens, no edit has been made since, and the window is set. Otherwise the row
  gives the saving alone.
- **` · cache rewritten from <id>`** names the first message the edit takes out, and is shown only
  when `ContextInfo::prompt_cache` is set ([providers](providers.md), `S351`).
- **A detail that does not fit** gives up its cache part first, then the percentages.
- **A file counts as nothing.** Servo sizes text only, so a message with an image adds
  ` · 1 file not counted` to the detail.
- **A refusal is a page of text**, `Nothing was changed`, with the reason wrapped under it, because a
  picker's title is one line. `Esc` goes back to the list.
- **The preview is one SDK function**, `preview_edit`, so the command, which is in the
  [`commands` plugin](detached-sessions.md#slash-commands-move), needs only the SDK.
  The saving is the bytes of the messages the edit newly takes out of view, less the summary's
  bytes, at 4 bytes a token, always marked `~`. Sizes come from `context()`. Before is
  `last_input_tokens` when `edits.len() <= measured_edits`. The saving is capped at that text's
  share of the count, as [compaction](plugin-system.md#compaction-plugin) reports, and after is
  before less the capped saving, so the two always agree. Percentages round down.

## Summarize

1. `s` runs the refusals below, then reads the rows with `context_text`, in transcript order.
2. It asks the `model.summarizer` role through `ask_summarizer`, with no tool offered, to compress
   them for the agent and keep file paths, decisions, and what failed. It waits at most 60 seconds.
3. A page of text, `Summary of 6 messages`, shows a note, a rule, and the summary. The note reads
   `Replaces 6 messages with this summary. ~9.8k tokens smaller, 41% to ~31% of the window. The
   provider cache is rewritten from msg_12. This cannot be undone.`, with the same two optional
   parts as the box. It adds, when true, `Each long message was read only in part`, `2 files are not
   in the summary`, and `The messages kept between them will follow it`. Its one action is `y`,
   labelled `apply`. `Esc` closes it and changes nothing.
4. `y` commits one `summarize` edit. The summary stands where the first of the messages stood.

- **The input is at most 2 bytes for each token of the summarizer's window**
  (`ContextInfo::summarizer_limit`), and never less than 8,192 bytes. An unknown window takes
  everything. It is measured on the text `context_text` returns, which cuts each part of a message
  to 4,000 characters, as it does for the model. Over the limit is refused.
- **A request that was answered counts against budgets** and `servo usage`, also when the person
  closes the page. One that timed out or failed reported no usage, so it is not counted, as with
  compaction.
- **The text is redacted.** `ask_summarizer` redacts what is sent and what comes back, so the page
  shows redacted text, and `edit_context` redacts the summary again before it commits it, as
  [ADR-0019](../adr/0019-model-managed-context-by-edits-and-priority-selection.md) requires.

## What is refused

`/inspect` checks these in order, on a fresh `inspect()` and `context()`, when the key is pressed
and again on yes. The first row in table order that fails is named.

| Refused | For | Text |
|---|---|---|
| A row that is out of view | `d`, `s`, `p` when it would pin | `msg_3 is out of view; an edit does not bring it back` |
| A pinned row | `d`, `s` | `msg_7 is pinned; unpin it first with p` |
| A row of the running turn | `d`, `s` | `msg_41 is part of the turn that is running; edit it when the turn has ended` |
| The notice that agents ended, while the agents' answers after it stay in view | `d`, `s` | `msg_12 tells the model that msg_13 is an agent's words and not yours; mark msg_13 as well` |
| An edit that leaves no message and no summary in view | `d` | `This would leave the model no messages; keep one in view` |
| More than the summarizer takes | `s` | `These messages are too large to summarize at once (~52.0k tokens, the summarizer takes ~32.0k); mark fewer` |
| No usable summary | `s` | `The summarizer gave no usable summary: <reason>`: `no answer in 60 seconds`, `it was cut off`, `it refused`, `it was empty`, or the request's error |
| A summary that saves nothing | `s` | `The summary is no shorter than the messages it would replace` |
| A pin on a message the session has not published yet | `p` | `msg_41 was only just added; pin it when the turn has ended` |
| The session's own refusal, or a log that cannot be written | all | `The session refused the edit: <error>` |

- **A tool result goes with its call.** It has no row. Its size is in the row of the assistant
  message that made the call, and an edit of that row takes both, as `core.edits` does today.
- **Pinning and unpinning a row of the running turn is allowed**, since a pin changes nothing sent.
- **What `inspect` lists and what `edit_context` accepts can differ.** `inspect` reads the log.
  `edit_context` checks ids against what the session last published, which it refreshes before each
  call runs and when a turn ends. A message in between is always part of the running turn, so the
  person reads the running-turn refusal, or for a pin that it was only just added, and never `<id>
  is not a message in this session`.
- **These hold for `/inspect` only.** The model's `context` command can still remove any of them.

## What the edit is

- **One action commits one `context.edit`**, naming the rows in transcript order. The log keeps
  every message, the conversation on screen does not change, and `/inspect` still lists and opens a
  dropped message. The next request carries the edit, also the next one of a turn that is running.
- **A resume and a replay reapply it**, because the fold carries edits in log order and
  `model.request` records the policy and the count of edits in force
  ([protocols](protocols.md#fold-to-messages), [sessions](sessions.md#resume-and-recovery)).
- **The page is a snapshot.** After an edit the command says what it did with a feedback notice
  (`Dropped 4 messages from the model's view`, `Summarized 6 messages into one summary`,
  `Pinned 2 messages`, `Unpinned 2 messages`), reads the session again, and opens the page with the
  cursor where it was and no marks. After `Keep`, `Esc`, or a refusal it opens with the marks kept.

## Records

`context.edit` is unchanged: `op`, `msg_ids`, and `text` for a summary. A summary asked from
`/inspect` is a `model.side_request` with `purpose` `inspect`. A preview, a `Keep`, and a refusal
record nothing.

## On the session connection

The command runs in the host ([detached sessions](detached-sessions.md#the-connection)): it reads
the session, checks the refusals, computes the preview, asks the summarizer, and commits the edit.
The client draws the page and the box, keeps the marks, and answers with what was chosen.

- **`ui.page`** gains `marks?`, `actions?` (each `id`, `key`, `label`), `cursor?`, and `marked?`.
  Its answer, empty today, becomes a type of its own with `action?`, `rows?`, `marked?`, and
  `cursor?`, all absent when the page was closed with no action.
- **The host checks the answer** as it does a pick: an action the page did not offer, or a row past
  its end, is an error and commits nothing.
- **The protocol version stays 1.** An older client draws the page without marks or actions and
  answers `{}`, which the host reads as closed. `page.detail` and `ui.pick` do not change.
- **A client that leaves** while a page or a box is open answers nothing, which is a `Keep`.

## SDK additions

```rust
impl Page {
    pub fn with_marks(self) -> Self;                     // the rows can be marked
    pub fn with_action(self, action: PageAction) -> Self;
    pub fn with_cursor(self, row: usize) -> Self;        // where the cursor starts
    pub fn with_marked(self, rows: Vec<usize>) -> Self;  // the rows marked when it opens
}
pub struct PageAction { pub id: String, pub key: char, pub label: String }
pub struct PageChoice {
    pub action: String,   // the id of the action asked for
    pub rows: Vec<usize>, // the marked rows in the page's order, or the cursor's row; empty on text
    pub marked: bool,     // whether `rows` were marked
    pub cursor: usize,
}
// FrontendServices. The default shows the page without its actions, through `page`.
async fn page_choice(&self, page: Page) -> Result<Option<PageChoice>>;

pub fn preview_edit(info: &ContextInfo, edit: &ContextEdit) -> EditPreview;
pub struct EditPreview {
    pub saved_tokens: u64,
    pub before_tokens: Option<u64>, // None when no count stands; so is after_tokens
    pub after_tokens: Option<u64>,
    pub cache_from: Option<MsgId>,
    pub left_in_view: usize,        // messages and summaries still shown
}
```

- **`page_choice` answers `None`** when the page is closed with no action, and always for a page with no
  actions. **`page` stays as it is**, because frontends outside this repository implement it. A surface that has only
  `page` shows the page and offers no action.
- **A key is a letter or a digit**, and not `j` or `k`. A surface with no keyboard draws the label.
- The new structs are `#[non_exhaustive]`. `InspectedMessage` gains `running: bool`, and
  `ContextInfo` gains `applies_edits: bool`.

## Failure modes

| What happens | What Servo does |
|---|---|
| A turn starts or ends, or the model edits the same messages, while the page or the box is open | Checks again on yes, on a fresh read. A row that joined a running turn or left the view is refused |
| The summarizer fails, refuses, is cut off, cannot be asked, or takes over 60 seconds | Shows the refusal and commits nothing. It counts only when a reply came back |
| The client leaves, or an older client cannot draw actions | Nothing is committed |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `S332` and `S333`.

| Area | Cases |
|---|---|
| The page | `Space` marks and unmarks; `Enter` opens; a page without marks behaves as today; the rows of a reply are marked together; each state and each pair of states; the status row at 80 and 60 columns; a session of only a summary; read-only under the `identity` policy and under one that wraps nothing; a surface that has only `page`; marks and actions through `ui.page`, an answer of `{}`, and a client that leaves at the box |
| Drop, pin, unpin | One row and several; `p` on pinned, unpinned, and mixed rows; each form of the effect row (window known, window unset, an edit since the last reply, cache on and off, a file, 60 columns); `Keep` and `Esc` commit nothing |
| Summarize | The page text and saving; `y` commits; `Esc` commits nothing; the input limit; a stalled model ends at 60 seconds and is not counted; `y` typed while it waits applies nothing; a long message; a file; a kept message in between; the side request is recorded with `purpose` `inspect` and counted, also when declined; a secret in the summary is redacted on the page and in the log |
| Refusals | Every row of the table, idle and while a turn runs; the first failing row is named; marks are kept; a message committed since the last publish; a turn that starts while the box is open |
| Model view only | The bytes of the log before the edit are unchanged; a dropped message is still listed and opens; the conversation on screen is unchanged |
| Replaying identically | After each kind of edit and one more turn: a resumed session shows the same states and sends the same messages as the live one; `servo session inspect request` recomputes the recorded `sha256` of that turn's `model.request`; its `context_edits` is the number of edits in the log |

## Decisions

| Decision | Why |
|---|---|
| The session stays unguarded. Only `/inspect` refuses | The owner decided it. The model's `context` command and compaction keep today's behavior |
| An edit cannot be undone, and there is no restore operation | The owner decided it. The box says so before a drop or a summary |
| Actions are on the page, not in arguments | The owner decided it. A person picks from the rows they are reading |
| The summarizer writes the summary and the person confirms | The owner decided it. `ui.edit`, which typing one would need, is not built |
| `page_choice` beside `page` | Changing what `page` returns would break every frontend that implements it |
| Drop and pin are confirmed in the picker, with `Keep` first | [DESIGN](../DESIGN.md#picker) confirms a destructive step there |
| A summary is confirmed on its own page with `y` | A picker row is one line, and the summary must be read whole. `y` is not the key that opened it |
| State comes from `context()`, and `running` from `inspect()` | The edits are read from the log either way. Only the log knows a turn that has started |
| A pin is allowed on the running turn | `S333` refuses removal, and a pin removes nothing |

## Out of scope

- **Bringing a message back**, and a guard in the session, the `context` command, or compaction.
- **Writing or editing the summary by hand.**
- **Cancelling a summarizer request.** A cancellable command may not read keys, and `/inspect` does.
- **How the desktop surface draws marks and actions.** It gets the same `Page`.
