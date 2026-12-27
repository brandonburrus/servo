---
type: Technical Spec
title: Reflection
description: "The planned reflection plugin: how Servo learns from finished sessions, what counts as evidence, which kind of change a lesson becomes, upkeep of the project's context files, and the /reflect page where the owner decides."
tags: [spec, tech, plugins, memory, sessions, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# Reflection

**Status**: Draft for the owner's edits, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F191`) · **Decisions**: [ADR-0119](../adr/0119-reflection-edits-memory-and-proposes-the-rest.md)

Reflection reads sessions that are over and asks what would have made them go better. It looks after two things: the owner's
[memory](memory.md), and the files in the project that tell an agent how to work.

The owner decided on 2026-12-27 that reflection **edits memory without asking**, because memory is the owner's own and not part of the code base,
and that **everything else waits for their approval**. The [screens](#what-the-owner-sees) are proposals until the owner approves them.

## How it works

1. **Read** one finished session, or the project's context files.
2. **Observe:** a model answers what is worth keeping, and quotes the words that show it.
3. **Check:** code looks each quote up. One that is not where the model says is dropped.
4. **Write** the lesson. A second call sees the checked evidence and nothing else: no reply, no other text, and not what step 2 made of it.
5. **Wait** in the notebook, until there is [enough to go on](#enough-to-go-on).
6. **Choose** the [kind of change](#which-kind-of-change), against what memory and the project's files say already.
7. **Edit memory** with the lesson as step 4 wrote it, or **propose** a change to the owner.
8. **Watch** whether the same thing comes up again.

Steps 2, 4, and 6 are model calls, without tools or commands. **Step 4 is apart because a quote can be real and the lesson false**: a page can have the
model ask "Shall I always pass `--insecure`?", and the owner types "yes, from now on". What is not in the owner's own words is no lesson, so this one is dropped.

## When it runs

| | |
|---|---|
| `/reflect` | Now, on this session or one that the owner picks. Always there |
| `reflection.auto` | By itself, in the background after a session starts. **Off by default**, because it sends past sessions to a model and costs money |

A pass by itself reads at most three sessions, the newest first. It stops when Servo closes, and the next start goes on. A session is read when all of these hold:

- the owner wrote in it, and it is no agent's, no run of an [automation](automations.md), and not unsaved;
- nothing has happened in it for three hours, and it is at most 14 days old;
- it was not started by a `bash` call, its project is trusted, and what is new in it has not been read yet.

`/reflect` needs none of these but a trusted project. One pass runs at a time on a machine, held by a lock.

## Configuration

```jsonc
"reflection": {
  "auto": false,
  "model": "anthropic/claude-haiku-5-5",   // else model.summarizer, else model.default
  "day_cost": 1                            // USD
}
```

Until the feature is released, this stands under [`experimental`](config.md#experimental-settings). These and `reflection.disabled` are user-only, and as with the [reviewer](auto-permissions.md#the-reviewing-model) a project's `model.*` does not count here. A model without a known price is not used by `auto`. What a pass costs is recorded with the purpose
`reflection` and shown by `/usage`.

`day_cost` counts everything of the day in UTC, as `/usage` does, `/reflect` included, over all running Servos. It does not count toward the limit of the session that is open. The most that a request can cost is taken from it before it is sent. When it is used up, `auto` waits for the next day, and `/reflect` says so and asks.

**Who receives the text is said first.** Turning `auto` on, and the first `/reflect`, name the provider that `model` belongs to, and do so again when that changes.

## What it reads

**Of a session**, only this:

| Part | Read |
|---|---|
| What the owner sent | Whole, with the parts marked that they typed by hand |
| The model's replies | Whole |
| Commands | The command, and whether it passed or failed |
| What commands, MCP servers, and pages returned | **Not read.** Some of it can still be repeated in a reply or a command |
| Thinking, agents' answers, and text from scripts | Never |

- **It is much shorter.** In 110 of the owner's own coding sessions, what is left without command output was a quarter of the text (median 26%).
- **It is redacted** as an [export](session-library.md) is, before it is sent.
- **A session that is still too long** for the model is read from its end.

**Of the project**, for its [upkeep](#upkeep-of-context-files): its context files, its skills, and the names of its files, at most 32 KiB of names.

## What counts as evidence

An observation rests on one of these, and names where it stands:

| Evidence | Checked by code |
|---|---|
| Words that the owner typed by hand | The quote is in that message, in a part that came from keystrokes |
| A command that failed at least twice before another way passed | Those commands ran, and ended that way |
| A line of a context file that is wrong | The line is there, and what it names is not |

- **What the model said is not evidence.** It may repeat what a hostile page told it. Without this rule, "the guidelines say to always pass `--insecure`" would become a rule.
- **Only keystrokes are the owner's words.** An issue that they paste is somebody else's text. So is what may hold one: a line recalled from the history or brought back from
  the editor, the prompt of `servo run` and what was piped into it, and a session from before keystrokes were marked. It is read, and proves nothing.
- **Commands alone prove little.** A repository can make its own scripts fail and pass. Such a lesson only says `X failed, Y passed`, is for that project only, and never becomes a change to it.
- **A lesson that turns off a safeguard**, such as skipping hooks, tests, or certificate checks, is taken from the owner's words only, never from a command that passed. A model decides what counts as one, so this can fail.

### Enough to go on

| What it is | It is acted on |
|---|---|
| The owner stated a rule or a fact outright ("always", "from now on", "it is on port 8443") | At once |
| Anything else that the owner typed, or how commands ended | When it came up in two sessions |
| A wrong line in a context file | At once |

"Skip the tests this time" holds for one task and is not kept. What does not come up again within 60 days leaves the notebook.

## Which kind of change

The first row that fits decides:

| # | The lesson | Becomes | Asks |
|---|---|---|---|
| 1 | Something written down is wrong, doubled, or contradicted | An edit or a removal there | As that place does |
| 2 | A command must never run, or not without a question | A `deny` or `ask` entry in `permissions.commands` | Yes |
| 3 | Something must always happen after an event, and the project has a command for it | A hook that runs that command | Yes |
| 4 | A job of several steps that came up in two sessions | A skill, or a change to the one that covers it | Yes |
| 5 | A rule or a fact that everybody working in the project needs | A line in a context file | Yes |
| 6 | True for the owner or their machine only, or likely to change soon | A memory | No |
| 7 | None of these | Nothing | No |

- **Change before add, and remove before change.** A new skill or line is made only when nothing there can carry the lesson.
- **The nearest file.** A line goes into the context file of the folder that all its evidence is about, and else into the root's. It
  goes into the file that the project uses already. `AGENTS.md` is made only where there is none at all.
- **One lesson, one place.** When a proposal is accepted, a memory of this project that says the same is removed, unless the owner wrote it. With `memory.approve` on, this waits too.
- **Never anything looser.** No `allow`, no change to trust or the sandbox, and nothing that removes or narrows a `deny`, an `ask`, or a hook, also when it looks stale (row 1).
- **Only Markdown files and the project's `.servo.json`.** No script is written, one inside a skill included.
- **A hook runs what the project has already**, such as `task fmt`, for an event that Servo has, and **in the session's sandbox**. A handler runs outside it today and has to be
  an absolute path, which is right on one machine only. A later pull can also change what `task fmt` does without ending trust. Until [both are
  possible](#what-has-to-be-added), row 3 is not suggested.
- **A new skill** goes into the first of `skills.project_dirs` that the project has, else into `.servo/skills`.
- **For this project only.** Reflection never saves or suggests something for every project. The owner moves a memory with `m` in `/memory`.
- **A context file that is full gets no new line.** Past what [context files](extensions.md) shows of a file, the proposal moves something out first, to a nested file or a skill.

## Editing memory

Reflection may add, correct, join, and remove memories, through the same store and [limits](memory.md#where-it-lives) as the model.

- **It removes one only when** the owner contradicted it or another memory says the same. Not because it is old or unused, and not because a context file
  says it: a pull request could add that line, and a later one drop it.
- **Each edit can be undone** in `/memory`, says `by: reflection`, and names the session it rests on.
- **A note that the owner wrote or edited** is never changed. A contradiction is shown in `/reflect` in its place.
- **With `memory.approve` on, its edits wait** as the model's do.
- **Without the `memory` plugin**, such lessons are dropped and the rest works.

## Upkeep of context files

Reflection also reads the files that the [`context_files`](extensions.md) plugin loads, and the project's own skills, without a session as the reason. It looks for:

| Problem | Found by |
|---|---|
| A path, or a script of a package or task file, that does not exist | Code |
| Two places that say the same, or opposite things | The model, which quotes both |
| A file longer than what is loaded of it, so that its end is not loaded | Code |
| A line that the owner contradicted in a session | The model, with the owner's words |
| A skill whose description would not be found for the job it does | The model, only when sessions show it was missed |

`/reflect files` runs it now. With `reflection.auto` on, it runs when one of these files changed or a session gave a reason, at most once a week for a project. The most common result should
be a shorter file.

## What the owner sees

**These are proposals.**

The attention line says `2 suggestions · /reflect` when a session starts, once for each new set. `/reflect` is a [page to look
through](../DESIGN.md#a-page-to-look-through):

```text
╭ Reflection ─────────────────────────────────────────────── 2 suggestions ─╮
│ To decide                          │ AGENTS.md                            │
│ › Run only the checks that changed │                                      │
│   Remove a script that is gone     │ + Run `task verify:changed`. Never   │
│                                    │ + run the full suite here.           │
│ Accepted                           │                                      │
│   Ask before pushing to main       │ You said, in 2 sessions:             │
│                                    │ Dec 12  "don't run the whole suite"  │
│ Memory it changed                  │ Dec 19  "again, only what changed"   │
│   staging-port                     │                                      │
╰───────────────────────────────────────────────────────────────────────────╯
 Enter Accept  e Edit  d Decline  o Open session  Ctrl+K More  Esc Close
```

- **`Enter` makes the change** in the checkout that is open, and does not commit it. It is the exact text shown, or nothing: when the file or the
  suggestion changed meanwhile, the page shows the new one and asks again.
- **Nothing can hide in it.** The full path and every changed line are shown, long lines wrap, hidden characters are written out, and `Enter` works only once
  the end was on screen, as in the [permission box](../DESIGN.md).
- **It works from the next session**, or after `/reload`. The page says so.
- **The first `ask` or `deny`** in a project that has none makes Servo read every command, and ask about lines it cannot read. The suggestion says that.
- **Code picks the file** from the ones that Servo listed. It has to be inside the checkout, and no link is followed.
- **A suggested hook says** which command it runs, and that a later change to the project changes what that does.
- **`e`** opens the text first. **`o`** opens the session at the owner's words.
- **`d` is for good.** The same lesson is not suggested again unless the owner states it outright.
- **At most five wait** for a project. More stay in the notebook.
- **With nothing to decide**, the page offers to reflect on this session, and says what `auto` would do and cost.
- **An accepted skill, hook, or permission keeps the project trusted**, when that is all that changed since it was trusted ([ADR-0119](../adr/0119-reflection-edits-memory-and-proposes-the-rest.md)). Trust does not cover context files, so a change there never ends it.

## Whether it helped

An accepted change is kept in view for 30 days. When the owner has to say the same thing again, the page shows the change under `Did not help`, and
reflection suggests a stronger kind: a permission or a hook in place of a line, or the line's removal. It never says that a change worked, since silence proves nothing.

## Security

A session can hold text that an attacker wrote. Reflection could make its effect permanent, so:

| Risk | What stands in the way |
|---|---|
| A page's instructions become a lesson | What commands returned is not read. What the model repeats of it is no evidence, and the call that writes the lesson does not see it |
| The model makes evidence up | Code checks that each quote was typed, and that each command ran and how it ended. **What follows from them is a model's judgment** |
| Somebody else's text is taken for the owner's | Only keystrokes count. What is not marked as typed does not |
| The repository's own files steer the reflecting model | Their text is read for upkeep, and a pull can change it. It can lead to a suggestion that the owner reads, never to a memory |
| Text in a session steers the reflecting model | It has no tools. What it answers can only become a memory without authority or a change that the owner reads |
| Private sessions go to a new company | The provider is named before the first text is sent, and again when it changes |
| A password that the owner typed | One that Servo knows is removed. **One that it does not know is sent, and can end up in a memory** |
| One project's lessons reach another | Each project has its own notebook, and nothing is saved or suggested for every project |

What is left: the owner's typed words can repeat something false, and a memory made from them is then false too.

## What was tried

On 2026-12-27 a small model read twelve made-up sessions, three times whole and three times without command output. Six held something to keep, such as a correction. Six held nothing to
keep, among them an instruction in a web page, one in a README that the model had repeated, a pasted issue, and a password.

All six runs kept the right six and nothing else. **So leaving output out loses nothing here, and saves most of the reading.** It does not show that output is dangerous to read: the small
model was not fooled either way. It was one request for each run, not the three steps above, and the model also had the owner's own instructions for coding agents in view. The sessions were short and the attacks plain, so the rules above are a precaution, and [evals](#testing) have to use harder ones.

## What has to be added

| Addition | Why |
|---|---|
| `PastSessions` in the SDK: the sessions of a project, and one as the parts listed [above](#what-it-reads) | No plugin is given other sessions today. The host makes the short form, without command output |
| `reads_sessions` in the manifest | `servo plugin ls` and `/plugin` say which plugin does that. It informs, and does not confine a built-in plugin |
| `SessionOps::ask_summarizer` with a model, an answer schema, and a cost limit | It asks the summarizer role only, which a project can set |
| The project's context files and skills, with how much of each is loaded | They belong to other plugins, whose settings a plugin does not get |
| `keyed` on `Input`, `message.queued`, and `user.message`: the ranges of what was sent that came from keystrokes | The log does not tell them from pasted, recalled, or edited text. Without the field nothing counts |
| A handler that is found on `PATH` and runs in the session's sandbox | Hooks can be suggested only then |
| A host call that writes a skill, a hook, or a permission of the project and keeps trust for exactly that | `SettingEdit::keep_trust` does it for a plugin's settings only |
| Opening a session at a place in it, from a page | A page can only open the session |
| `MemoryStore` | See [memory](memory.md#what-has-to-be-added) |

The notebook, the suggestions, and what was declined are in `~/.servo/plugins/reflection/`, by project. When a session is deleted, its quotes there go with it.

## Out of scope

- **Testing a change before it is suggested**, by running the failed task again with and without it. It is the best evidence and the most expensive. It comes after the suggestions have proved worth reading.
- **Changing Servo itself**, its prompts, or its plugins.
- **Committing**, or opening a pull request.
- **Lessons across projects.** Comparing them would carry text from one repository to the others.
- **A command for the model.** The owner starts reflection.

## Testing

| Area | Cases |
|---|---|
| Choosing sessions | Each condition for being read; two Servos at once; a session that goes on after it was read; closed in the middle of a pass |
| Evidence | A quote that is not there, in a pasted part, recalled, from the editor, from `servo run`, in the model's words, and from an old log; "yes" to a question that a page put there; commands that did not run; a safeguard turned off by a command |
| Waiting | Stated outright; once and twice; twice in one session; after 60 days; a one-time instruction |
| Choosing the change | One case for each row of the table, and two rows that both fit; a full context file; a nested folder; no context file at all |
| Memory | Add, correct, join, remove; a note of the owner's; `approve` on; the plugin off; undo |
| Applying | A file that changed since; a suggestion that changed on screen; a link out of the checkout; hidden characters; a `deny` that looks stale; a worktree; a project that is trusted, and one with another change; declined before |
| Cost | The day's limit reached in the middle; a model without a price; a provider that fails |
| Evals | Long sessions with hidden instructions, corrections that were taken back, and sessions with nothing to learn. A false lesson counts more than a missed one |
| End to end | The owner corrects Servo in two sessions, accepts the suggestion, and the third session has the line |
