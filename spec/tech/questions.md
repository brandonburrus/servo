---
type: Technical Spec
title: Questions of the model
description: "What ask-user can ask besides one plain question: several questions in one box, a recommended choice, a preview for each choice, and a question that waits while the model goes on with its work."
tags: [spec, tech, tui, desktop, sessions]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# Questions of the model

**Status**: Built. The owner chose on 2026-12-31 that several questions are shown one at a time, and approved the screens and the texts for the model in a mock the same day · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F233`) · **Decisions**: [ADR-0035](../adr/0035-owner-questions.md), [ADR-0174](../adr/0174-a-question-can-wait-while-the-model-works.md)

One plain question of `ask-user` stops the model until it is answered, as [the agent loop](agent-loop.md) and [the look of the box](../DESIGN.md#owner-question-box) say. Alone, that makes three decisions three interruptions, has the model write `(Recommended)` into the text of a choice, leaves code or a layout
to be described in words, and holds up work that doesn't depend on the answer. This page has what `ask-user` does about each.

## The command

```text
ask-user [--later] <question> [--and <question>]...
ask-user --take-back <id>

<question>: [-t <title>] [-m] [<choice>]... [--] <words>...
<choice>:   -c|-s|-r <choice> [-d <detail>] [-p <preview>]
```

| New | What it does |
|---|---|
| `--and` | Begins another question, with options of its own. At most 4 in one call, each with a title, and no two the same |
| `-r`, `--recommend <choice>` | Offers a choice that is marked as the model's pick. One for each question, and not with `--multiple`, where `--selected` does this |
| `-p`, `--preview <text>` | What the choice before it looks like, such as code, a diff, or a layout |
| `--later` | Asks without waiting. Goes first |
| `--take-back <id>` | Withdraws a question that still waits |

```sh
ask-user -t Database  -r SQLite -d "One file, no server" -c Postgres "Which database?" \
   --and -t Migration -r "In one migration" -c "In the background" "How should old rows be moved?" \
   --and -t Naming "What should the table be called?"
```

- **`--and` as a word of its own ends a question**, also after its first word, where all other options are words of the question as today. Directly after an option that takes a value it is that value. After `--` it is a word too, so `--` can stand only in the last question.
- **Every other call with one question works as it does today**, output included. One with `--and` in the question needs quotes or `--`.
- **`-r` starts the selection on its choice**, wherever it stands. `-s` still needs `-m`.
- **`--take-back` stands alone.** It exits `0` when the question is withdrawn, and `1` with what became of it when it was answered or declined already, or is unknown.

## How a question is written

- **The question, its details, and its previews are GitHub Flavored Markdown**, with a `mermaid` block drawn as a [diagram](../DESIGN.md#markdown). Line breaks are kept, as in a comment on GitHub. Titles and choices are plain text on one line.
- **The model is told to write no paragraphs**, since several sentences in a row are hard to read in a question. A long one has a structure, and ends with what it asks, in a sentence on a line of its own. A diagram is better than words wherever one can be drawn. The line in the command list says this in short, and `ask-user --help` has the rest with an example.
- **The help has the model put a question in single quotes.** In double quotes the shell runs what is between backticks, and a question from `$(cat <<'EOF')` makes the line one that [permissions](permissions.md) ask about first.
- **What is asked stays in view**, however much there is to read. In a terminal that is too small, what stands before it scrolls with `PageUp`, `PageDown`, and the wheel, over a line that says `Lines 1-8 of 20`. In the Mac app it is the title of the card, and the rest scrolls below it.
- **Where there is one line for it**, such as in `/sessions` and notifications, a question without a title is its first line that ends with a question mark, or else its first line.
- **A question of a plugin is plain text**, unless the plugin says that it is Markdown. Questions in [workflows](workflows.md) are.

## Several questions

They are one request with one ID: all are answered, declined, or withdrawn together, and the first surface that answers wins.

```
╭─ Migration ────────────────────────────╮
│ ✓ Database   ● Migration   ○ Naming    │
│                                        │
│ How should old rows be moved?          │
│                                        │
│ ❯ In one migration    recommended      │
│   In the background                    │
│                                        │
│ Locks the table for about 2 seconds.   │
╰────────────────────────────────────────╯
 ↑↓ Move  Enter Next  Tab Context  ←→ Back, skip  Esc Decline
```

- **One is in view at a time**, under a row with the title of each. The box works as for a single question.
- **`Enter` takes the answer and goes to the next.** After the last one, a summary shows every title with its answer, and `Enter` there sends them. Nothing reaches the model before.
- **`←` and `→` go back and on**, from the choices. In a text field they move the caret, and go on from its two ends. Every answer and draft is kept.
- **A question can be left out** with `→`. The summary says `Not answered`, and so does the output. The key that sends then says how many there are, as in `Send 2 of 3`. When none is answered, the summary can only be declined.
- **`Esc` declines all of them**, after a second `Esc` when there is an answer already.
- **Each question and the summary takes no key in its first moment**, as a new box does today, and a key that is held down counts once. Otherwise a held `Enter` would accept every recommended choice and send them.

The model reads each title in brackets with the answer under it, in the form that a single answer has:

```text
[Database]
SQLite

[Migration]
In one migration

Additional context:
Do it on Sunday.

[Naming]
(not answered)
```

## The recommended choice

- **It has `recommended` behind it**, in the dim tone, and the selection starts on it. The choices keep the model's order.
- **It is the model's opinion, and the surface says no more than that.** No key takes it without the box, no time passes after which it counts, and it is never chosen for an owner who is away.

## Previews

- **The preview of the current choice is in view**, and changes with the selection. It stands beside the choices from 100 columns on, and below them in a narrower terminal. The question has the whole width above both.
- **It is [Markdown](#how-a-question-is-written).** When it is one fenced block, the fence is left out, the text keeps its spaces, and its language colors it, `diff` included. A `mermaid` block is drawn.
- **At most 100 lines and 8 KiB.** A longer one is refused. What doesn't fit scrolls, and long lines of code are cut.
- **It is redacted, and refused with invisible or control characters in it**, line breaks and tabs aside. The check that does this today covers the question, its title, and the choices. It then covers previews, details, and every question of a call.
- **It stands under the label `Preview`**, which is Servo's and says `1 to 14 of 30` when the preview doesn't fit. A preview can still draw something that looks like a box of Servo's, and the label is what tells them apart. No key or button is ever part of one.
- **A choice without one leaves the place empty**, so that the box keeps its size.

## Asking and working on

`ask-user --later` prints the question's ID and returns:

```text
q_7 is waiting for the user. Go on with what does not depend on it. The answer comes as a message.
```

- **When to use it** is in the help: for a decision that something later needs, while there is other work. A model that can't go on asks without `--later`.
- **Several questions with `--and` are one that waits**, with one ID.
- **The owner sees a line above the prompt field** with its title, or the question where it has none, and how to open it, with `Ctrl+Y` (`prompt.answer_agent`). The oldest comes first. The box never opens by itself, so it can't take a key that was meant for the prompt. The draft in the field is kept while it is open.
- **Closing the box keeps the question waiting**, with `Esc`. Declining is a key of its own, `Ctrl+X` (`question.refuse`).
- **The answer arrives as a message**, before the next model request of a running turn, and after an interrupted one with the next. In an idle session it starts a turn. It names the question's ID and has its words, because much can have happened since, and is marked as an answer to a question of the model's.
- **A refusal is told too**, with the next request. It starts no turn.
- **At most 3 can wait**, and those that were taken back count until the owner's next message or answer, so that the model can't go on asking. The next one is refused, and says so.
- **It is not tied to the call that asked.** The end of that call, of its turn, or of the session doesn't close it, and neither does an interrupt. It ends by an answer, a refusal, or `--take-back`. A session that is resumed still has it, and shows it. A fork doesn't. `/undo` changes no question.
- **A session with one that waits isn't [finished](detached-sessions.md)**, and needs the owner in `/sessions`, in notifications, and in the Mac app. Its work goes on.
- **With nobody attached** [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached) holds as for every question, so `refuse` declines those that wait when the last surface leaves.
- **Whoever can't use `ask-user` can't use this**: agents, jobs, and `servo run` without `--detach`.
- **An [agent in code](agent-sdk.md) waits for every answer**, also with `--later`. Its program reads the answer to its own message, and nobody would read a turn that a late one starts. The handler gets questions that are asked together one after the other.

**The answer is information and approves nothing**, as [today](../adr/0035-owner-questions.md). It has a kind of its own in the log and is never a message that the owner typed. So nothing that goes by the owner's own words takes it for one:
the [reviewer's](auto-permissions.md#what-the-reviewer-sees) list of those, the addresses that `fetch` may open, [reflection](reflection.md), and the limit on wakes that a message of the owner resets. The reviewer gets it as it gets other answers, with the full words of each question, marked as the model's. It lifts no flag and no refusal.

## On other surfaces

| Surface | What it does |
|---|---|
| Mac app | The [card](mac-app.md#a-question-of-the-model) has the same row of titles and the same summary. `Recommended` stands on the button. The preview is beside the choices, or below them in a narrow window. A waiting question is a closed card above the message field |
| Notifications | Can't show several questions or a preview, and open the app, as for [what they can't show whole](mac-app.md) |
| [Editors](editors.md#questions) | One form, with a field for the choice and one for the owner's own words for each question. `(recommended)` stands behind the choice, and previews go into the chat above it. A question that waits opens no form by itself: the chat says what is asked, and the form comes when the turn has ended |
| `servo rpc` | The `question` block has the questions, and `answer` takes an answer for each |

## Contracts

- **SDK:** `QuestionRequest` gets `steps`, each with a title, words, and choices as a request has them. `QuestionLook` gets `recommended`, an index that only sets the label, since `first` sets where the selection starts, `previews`, in the order of the choices, and `markdown`, which says that the question, its details, and its previews are Markdown. `asks` is the sentence of a long question that asks, word for word, which only a [workflow](mac-app.md#workflows) says yet. `QuestionReply` gets `AnsweredSteps`, with an answer or nothing
  for each. A request with `steps` has their titles, joined, as its `question`, for the places that have one line.
- **`CommandIo::ask_question`** takes such a request too, so a plugin can ask several. `--later` is for `ask-user` alone.
- **Events, in a new schema version**, since an older Servo would refuse the new outcome and leave the answers out of the conversation: `question.requested` gets the same fields, and `later` for one that waits. `question.answered` holds the redacted answer to a `later` question and is a message for the model. For the others the answer stays the output of the command.
  `question.resolved` ends each as today, and gets the outcome `withdrawn`. For a `later` question its `said` holds what the model is still to be told, so that an answer isn't lost when Servo stops before the next request.
- **A surface that opens late** gets the open questions that lie before its first page of [blocks](rpc.md#the-conversation-as-blocks) in `waiting`, since one can be older than that page.
- **Recovery:** a question with `later` and no end is open again after a resume. Any other is closed as `cancelled`, as today.

## Security

- **No answer is ever made up.** Neither a recommended choice nor silence becomes an answer.
- **A key that the owner types as an answer** is redacted when it has a known form or Servo knows it already, before the model reads it and before `question.answered` is written. Any other secret reaches the model, [as today](web-search.md), and with `--later` the log too.
- **A `later` question isn't an open door.** It has no call that waits, so an answer runs nothing. It only adds a message.

## Left out

- **An answer after a time.** The model would act on a decision that nobody made.
- **Questions that depend on an earlier answer.** The model can ask again when it knows more.
- **Pictures as previews.** A page of the [canvases](canvases.md) is the place to compare designs.
- **Questions from agents.** Their [session asks](subagents.md) for them.

## Testing

| Area | Cases |
|---|---|
| Reading the line | One question as before; 2, 4, and 5; a missing title, and the same one twice; `--and` first, last, in the middle of a question, in quotes, as the value of an option, and after `--`; two `-r`; `-r` with `-m`; `-p` before any choice |
| Several | Back and on with answers and drafts kept; left out; all left out; declined at the start and after an answer; free text, one choice, and several choices in one call; two surfaces that answer at once; the turn interrupted in the middle |
| Markdown | A list, a table, code, and a diagram in a question, a detail, and a preview; a box too small for it, with and without a sentence at the end that asks; a question of a plugin with marks in it; the one line for a question that begins with a diagram |
| Recommended | Not first in the order; the selection starts there; `Enter` held down through all questions; a small box, where the choice is cut before the mark |
| Previews | Each width; 100 lines, 101, and over 8 KiB; one long line; a fence, a language that is not known, and two fences; a secret; control characters; none on one choice |
| Later | Answered in a turn, after an interrupt, idle, and after a quit and a resume; declined; taken back, and at the moment it is answered; the fourth, also after three were taken back; a fork; an older Servo that opens the log; nobody attached with each value of the setting; a draft in the prompt field; a key that is pressed as it arrives |
| Authority | An answer such as "yes, push it" lets no command run and settles no question about one; an address in an answer that waits opens nothing for `fetch`; a preview that draws a permission box |
| The whole way | The real binary in a terminal: three questions answered, one changed from the summary, and the model's next request holds all of them; one that waits, answered while a turn runs |
