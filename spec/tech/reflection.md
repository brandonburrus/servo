---
type: Technical Spec
title: Reflection
description: "The reflection plugin: how Servo learns from finished sessions, what counts as evidence, which kind of change a lesson becomes, upkeep of the project's context files, and the /reflect page where the owner decides."
tags: [spec, tech, plugins, memory, sessions, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# Reflection

**Status**: Editing memory, lines in context files and their upkeep, rules for commands, workflows, agent definitions, updates outside the project, and reviews are built, and [the rest](#what-is-built) is planned · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F194`) · **Decisions**: [ADR-0124](../adr/0124-reflection-edits-memory-and-proposes-the-rest.md), [ADR-0159](../adr/0159-reflection-runs-by-itself-and-is-set-up-on-a-page.md)

Reflection reads sessions that are over and asks what would have made them go better. It looks after two things: the owner's
[memory](memory.md), and the files in the project that tell an agent how to work.

The owner decided on 2026-12-27 that reflection **edits memory without asking** when their own words or the commands that ran carry the lesson, because memory is the owner's own and not part of the code base,
and that **everything else waits for their approval**. Also by their decision, **one correction is enough** for a suggestion, and **a declined one is not made again**: an owner
who has to correct the same thing two or three times is frustrated already.

## What is built

| Built | Planned |
|---|---|
| Rounds in the background, [the open session](#the-open-session) on request, `/reflect` with what came of them, `/reflect setup`, and the attention line | |
| [Reviews](#reviewing-with-a-model) of lines, rules, workflows, agent definitions, and skills, with `r` or `/reflect review` | Revising the other kinds, once they are suggested |
| [Which context files the project uses](#which-context-files-the-project-uses), a new line in them, and one in place of a wrong line | Taking something out of a full file |
| [Upkeep of context files](#upkeep-of-context-files): entries to take out, and [rules that a hook could carry out](#a-rule-that-could-be-a-hook) | Upkeep of skills, and a line that the owner contradicted without a new one in its place |
| `ask` and `deny` rules for commands, from the owner's words | |
| [Hooks](#a-command-that-could-be-a-hook) at the end of a turn, from the owner's words | Other events, such as a check that keeps the turn going, and for the owner's words a command that the project has but that did not run in the session |
| [Agent definitions](#a-helper-that-could-be-an-agent-file) for a helper that the owner asked for twice | `model` and `effort` that the owner named. A line that becomes a definition in a review |
| [Skills](#a-job-that-could-be-a-skill) for a job that the model did twice | A skill for steps that no command shows, such as which files belong together |
| [Updates outside the project](#something-wrong-outside-the-project) through the MCP server that gave the item | |
| [Workflows](#work-that-could-be-a-workflow) from work that the owner directed by hand, and a notebook of what came up once | The model that wrote nearly the same workflow twice. The page names which parts come from what agents were told, and says when an entry lets the model start one without a question. More than one workflow for each session |
| `changes` with `memory`, `context_files`, `permissions`, `workflows`, `agents`, `skills`, `hooks`, and `outside` | |
| [An `ask` rule](#whether-it-helped) for a command that went against an accepted line or a listed memory, and a hook for an accepted line that no command went against | Taking the line out. Watching workflows, agent definitions, and rules |
| What the owner declined, by its words and as every call is told of it | Counting what was dropped for it, and the same lesson for another place. It is dropped everywhere until then |
| Accepting, editing, declining, and taking back | Removing a memory that says what an accepted suggestion says |
| Lessons from typed words, from commands, and from what the model took back in words | The other rows of [what counts as evidence](#what-counts-as-evidence), and what else takes two times |
| Memories that are added, corrected, and removed, undone, and declined for good | Joining two that say the same |
| [Which memories a session needed](#which-memories-were-needed), and the mark of an important one | |
| Three calls that word a lesson, one for each kind of evidence, so that the model's words never stand beside the owner's | |

Until the end of a [background job](long-commands.md) can be told from the log, a command that became one proves nothing.

## How it works

1. **Read** one finished session, or the project's context files, once code has found [which kinds the project uses](#which-context-files-the-project-uses).
2. **Observe:** a model answers what is worth keeping, and quotes the words that show it.
3. **Check:** code looks each quote up, and drops one that is not where the model says.
4. **Write** the lesson. A second call sees the checked evidence and nothing else: no other text, and not what step 2 made of it. Text of the model is part of it only for the kinds of evidence that [say so](#what-counts-as-evidence). The call also says whether the lesson holds for everybody in the project or for the owner or their machine only. A lesson from commands is worded by code.
5. **Choose.** One for the project gets a [kind of change](#which-kind-of-change), against the context files, the descriptions of the skills, agent definitions, and workflows that are there, and the memories, so that one which says the opposite is found. One for the owner is a memory, against the other memories.
   Which of the two it is, and [whether it may be saved unasked](#what-may-become-a-memory), is settled before any file of the project is read, so no file can turn a suggestion into a memory.
6. **Compare** it with [what the owner declined](#what-the-owner-declined). The same lesson for the same place is dropped.
7. **Edit memory** with the lesson as step 4 wrote it, or **propose** a change to the owner. For a line in a context file, one more call gets those files and says whether one of them has it already, which folder it is about, and which line it replaces. **Code writes the text**, from the words of step 4. A rule for a command is worded in step 4 from the owner's words alone, before any file is read.
8. **Watch** whether the same thing comes up again.

Steps 2, 4, 5, and the placing in step 7 are model calls, without tools or commands. **Step 4 is apart because a quote can be real and the lesson false**: a page can have the
model ask "Shall I always pass `--insecure`?", and the owner types "yes, from now on". A rule that would be the owner's and is not in their own words is dropped, as this one is.

## When it runs

**Reflection runs by itself.** With `reflection.auto` on, it reads sessions in the background while Servo is open. The one thing that the owner can start is a pass over [the session that they are in](#the-open-session). It is **off by default**: the owner decided on 2026-12-30
to use it for a while first ([ADR-0159](../adr/0159-reflection-runs-by-itself-and-is-set-up-on-a-page.md)).

| | |
|---|---|
| `/reflect` | Opens the [page](#what-the-owner-sees) and starts nothing. `s` on it opens the setup |
| `/reflect here` | Reads [the open session](#the-open-session) at once |
| `/reflect setup` | Opens the [setup](#the-setup) |

**A round** comes 60 seconds after the first message of a session, and then each time that `every_minutes` have passed since the project was last looked at, by any process. A round reads at most three
sessions, the newest first, and tries at most six. A session is read when all of these hold:

- the owner wrote in it with their own keys or voice, and it is no agent's, no run of an [automation](automations.md), and not unsaved;
- nothing has happened in it for `idle_hours`, and it is at most 14 days old;
- it was not started by a `bash` call, and what is new in it has not been read yet;
- its project is trusted, and it is no [review](#reviewing-with-a-model).

- **Only a session that a person is in has rounds.** An automation's would spend money with nobody there.
- **One process reads at a time on a machine**, held by a lock.
- **A session that goes on after it was read is read again** once it has rested. What was all there the first time is not evidence again.
- **One that could not be read is let be for six hours** in that process. One for which the model gives no answer that can be used is tried three times.
- **A pass stops when Servo closes**, and a later round reads the session anew.

### The open session

`/reflect here` reads the session that the owner is in ([ADR-0173](../adr/0173-the-owner-can-have-the-open-session-read.md)). The owner goes on meanwhile, and a notice in the conversation says what came of it, or why it was not read.

- **It needs no rest, and works with `auto` off.** Nor does it matter that a round could not read it, or tried it three times.
- **All else is as in a round**: the model, `day_cost`, `changes`, the evidence, and what waits for the owner. A session that is not trusted, not saved, without a message, an agent's, an automation's, or a [review](#reviewing-with-a-model) is refused.
- **It waits for its turn** while another process or a round reads, and is given up when the owner leaves the session first.
- **What was read is not paid for again.** A second time, and a round later on, read it only when something is new.
- **What it suggests counts as told**, so the attention line does not announce it once more.

## Configuration

```jsonc
"reflection": {
  "auto": false,
  "model": "anthropic/claude-haiku-5-5",   // else see below
  "every_minutes": 30,                     // 1 to 1440
  "idle_hours": 3,                         // 1 to 168
  "day_cost": 1                            // USD
}
```

`/reflect setup` writes these. They stand at the root of the file, and the docs call reflection experimental while it is off by default. These and `reflection.disabled` are user-only, and as with the
[reviewer](auto-permissions.md#the-reviewing-model) a project's `model.*` does not count here. What a pass costs is recorded with the purpose `reflection` and shown by `/usage` for all sessions.

`day_cost` counts everything of the day in UTC, over all running Servos and projects. It does not count toward the limit of any session. **The most that a whole pass can cost has to fit in what is left before anything is
sent**, and the most of each request is taken from it before that one is sent. A provider that was not reached, or refused the request, gives that back. When it does not fit, reflection waits for the next day. A model without a known price is not used.

### Who receives the text

The first of these reads a session:

1. `reflection.model`;
2. `model.summarizer` of the owner's own config;
3. a small model of the provider that the session ran on, where Servo knows one;
4. the model that the session ran on.

**So without a choice of the owner's, nobody gets a session who did not have it.** The setup says this, and that a chosen model's provider gets every session. No backup model stands in.

### The setup

`/reflect setup` is a [page to look through](../DESIGN.md#a-page-to-look-through) with one row for each setting: `Reflection`, `Model`, `How often it looks`, `Reads a session after`, and `Most it costs a day`. The details say what it
means, `Enter` asks for a new value, and it is saved for all projects and applies to the open session. `Model` offers `Automatic` and the list of `/model`, and refuses one without a known price. A value that was written into the
file by hand is among the choices.

### What it may change

`"changes": ["memory", "context_files", "permissions", "workflows", "agents", "skills", "hooks", "outside"]`

**`changes` lists the kinds of change that reflection may make or suggest.** All are on by default. An owner who wants it for their memories only writes `["memory"]`, and one who cares about the project's
files `["context_files", "skills"]`.

| Value | Turns on |
|---|---|
| `memory` | [Editing memory](#editing-memory), and finding out [which memories were needed](#which-memories-were-needed) |
| `context_files` | Lines in context files, and their [upkeep](#upkeep-of-context-files) |
| `skills` | New and changed [skills](#a-job-that-could-be-a-skill). Their upkeep is planned |
| `agents`, `workflows` | [Agent definitions](#a-helper-that-could-be-an-agent-file) and [workflows](#work-that-could-be-a-workflow) |
| `permissions` | `deny` and `ask` entries |
| `hooks` | [Hooks](#a-command-that-could-be-a-hook). For a [rule in a context file](#a-rule-that-could-be-a-hook), `context_files` has to be on too |
| `outside` | Updates of [what is wrong outside the project](#something-wrong-outside-the-project) |

- **Code holds to it.** The model is told only of the kinds that are on, and an answer of another kind is dropped. What serves no kind that is on is not read and not asked about.
- **A new lesson whose kind is off takes the next one that is on and can carry it**, or none. A fix of something that is written down is not made when the kind of that place is off, and goes nowhere else:

  | Off | Goes instead to |
  |---|---|
  | `permissions`, `hooks` | A line in a context file, else a memory |
  | `context_files` | A memory of this project |
  | `outside` | A memory, when the owner typed out what is right |
  | `skills`, `agents`, `workflows` | Nothing. A note does not carry a job of several steps |
  | `memory` | Nothing. What is true for the owner only does not belong in a file that others read |

  [What may become a memory](#what-may-become-a-memory) is settled before this table is used, so what the owner did not say in full, and no command showed, is never saved unasked because a kind is off.
- **Turning a kind off declines nothing.** What waits of that kind leaves `/reflect`, and comes back when the kind is on again.
- **An empty list and an unknown value are refused.** `reflection.disabled` turns the plugin off.

## What it reads

**Of a session**, only this:

| Part | Read |
|---|---|
| What the owner sent | Whole, with the parts marked that they typed by hand |
| The model's replies | Whole |
| Commands | The command without its comments and what it was given on standard input, and whether it passed or failed. One that became a [background job](long-commands.md) counts as the job ended, and as nothing while it runs |
| What commands, MCP servers, and pages returned | **Not read.** Some of it can still be repeated in a reply or a command |
| What the model gave to an agent, to an MCP server, or into a workflow file | Whole, marked as the model's text, and only for the kinds of evidence that use it |
| Its memories | The lines that the session started with, and which ones it opened |
| Permission questions that the owner said no to | The command, and the reason that they typed |
| What `/undo` took back | The names of the files |
| Answers to a question that the model asked with `ask-user` | Never. They are the output of a command, or for [one that waited](questions.md#asking-and-working-on) a message with a kind of its own |
| Thinking, agents' answers, and text from scripts | Never |

- **It is much shorter.** In 110 of the owner's own coding sessions, what is left without command output was a quarter of the text (median 26%).
- **It is redacted** as an [export](session-library.md) is, before it is sent.
- **A session that is still too long** for the model is read from its end.

**Of the project**, for its [upkeep](#upkeep-of-context-files): its context files, at most 48 KiB, and its skills once their upkeep is built. Code looks up whether what they name is there, so the names of the project's files are not sent. With `hooks` on, the [commands that a hook could run](#a-rule-that-could-be-a-hook) go with them, with the first 200 characters of what each script says, without the values of variables.

## Which context files the project uses

Projects tell agents how to work in different ways, and one project can use several. **Code finds out which, at the start of each pass and before any model is asked.** The
result goes to the model as a fact, and code uses it again to pick the files that a change may touch.

| Strategy | Found by | A rule for some files goes |
|---|---|---|
| `AGENTS.md` | The file, in the root or a folder | Into the nested file of that folder |
| Claude | `CLAUDE.md`, in the root or a folder, `.claude/CLAUDE.md`, `.claude/rules/**/*.md` | Into the nested file of that folder |
| Gemini | `GEMINI.md`, in the root or a folder | Into the nested file of that folder |
| `CONTEXT.md` | The file, in the root or a folder | Into the nested file of that folder |
| Copilot | `.github/copilot-instructions.md`, `.github/instructions/*.instructions.md` | Into an instructions file, with `applyTo` |
| Cursor | `.cursor/rules/**/*.mdc` | Into a rule, with `globs` |

**Only what Servo loads counts**, by the [`context_files`](config.md) settings in force, which can replace these files and folders, add to them, and turn kinds off. A file that the settings add is a strategy of its own, with plain lines.

- **In use** means tracked by git and not empty. Outside git, the file is there. A file that git ignores is one person's own, and is left alone.
- **Files that belong together are one.** A link to another file, and a file that only imports others with `@<path>`, lead to the file that holds the text, and that is the one changed. When Servo does not load that file, a line goes into the file that imports it.
- **A new line goes where the project keeps its instructions**, as the [weight](#the-weight-of-a-strategy) of each strategy says.
- **The form is the strategy's own**, its front matter included:

  | A line for | Files by folder | Copilot | Cursor |
  |---|---|---|---|
  | The whole project | The root's file, made when there is none | `.github/copilot-instructions.md`, made when there is none | The longest rule with `alwaysApply: true`, else a new one |
  | One folder that has its own file or rule | That one | That one | That one |
  | One folder that has none | The root's file, and the line names the folder | A new instructions file, with `applyTo` | A new rule, with `globs` |

- **A file for agents that Servo does not load**, such as `.cursorrules`, has no weight. It is named on the page and not changed, because Servo could not see whether a change helped.
- **A file that says it is generated** is named on the page and not changed, since the next run of its generator would undo it.
- **With none in use**, a line makes an `AGENTS.md`.

### The weight of a strategy

The weight is the number of lines of text in all files of a strategy, without blank lines and front matter. **A strategy that has at least half the weight of the heaviest one is a main
one, and a new line goes into every main one.** The others get none.

| The project has | Main | A new rule goes into |
|---|---|---|
| Copilot 120 lines, Cursor 100 | Both | Both |
| Copilot 400 in five files, Cursor 30 | Copilot | Copilot |
| `CLAUDE.md` 84, and an `AGENTS.md` of 3 that says to read it | Claude | `CLAUDE.md` |
| `AGENTS.md` 150, Copilot 80, Cursor 20 | `AGENTS.md` and Copilot | Both |

- **It is one suggestion**, which shows the change to every file. The same line in two main strategies is therefore not doubled.
- **Only new lines follow the weight.** A line that is wrong is fixed where it stands, in a light strategy too, and opposite lines are a [problem to fix](#upkeep-of-context-files) between any two.
- **The whole project is weighed**, not one folder, so a rule for one folder goes to the same strategies as any other.
- **The page shows it**: `Copilot 400 lines, and Cursor 30, which gets no new rules`.
- **Half is fixed** and no setting. The owner can still put a line elsewhere with `e`.

Lines are counted and not files. On 2026-12-27, 26 repositories on the owner's machine had context files, and 15 of them more than one strategy. In 6 of the 15 each strategy was one file, and one of them held most of
the text. Of the 20 lighter strategies, 10 had at most 26% of the heaviest one's lines, 6 had over 80%, and 4 had between 41% and 59%. Half separates the first two groups, and the 4 are close calls.

## What counts as evidence

An observation rests on one of these, and names where it stands:

| Evidence | Checked by code |
|---|---|
| Words that the owner typed by hand or dictated to Servo, in a message or as the reason for a no | The quote is there, in a part that came from keystrokes or the [`voice`](voice.md) plugin |
| A mistake that the model corrected itself: a command failed, and another way then passed | Those commands ran, and ended that way |
| A mistake that the model took back in words only | The reply is there. The call that writes the lesson sees that reply. It leads to a suggestion that says so |
| A line of a context file that is wrong | The line is there, and what it names is not |
| [Work that has the shape of a workflow](#work-that-could-be-a-workflow) | The agents were started, or the rounds asked for, in that order. The call that writes it sees what the agents were told |
| The same steps for a job, twice | Those commands ran in that order both times. The call that writes the skill sees them, and the page says that they are its source |
| A no to a permission question, or an `/undo`, without a word, twice | The log has both, for the same command or files, and the owner said the no, not the [reviewer](auto-permissions.md), a rule, or a hook |
| Nearly the same workflow, twice | The model started both, and code compares their steps |
| [An outside service that was wrong](#something-wrong-outside-the-project) | An MCP call read that item, and the owner then typed the correction, or typed a yes to it. The call that writes the lesson sees the arguments of that call, and for a yes the model's question |
| [A helper that the owner asked for](#a-helper-that-could-be-an-agent-file) | The owner typed the request, and an agent was started for it without `--agent` |

- **A quote is widened by code to the whole of what the owner typed in that message**, with the quoted part marked and `[pasted text left out]` where that was, before the lesson is written and on the page. The call that writes the lesson also gets what the owner typed later in that session, and can answer that they took it back. Otherwise "push straight to main" could be cut out of "don't ever push straight to main".
- **What the model said is not evidence for a memory.** It may repeat what a hostile page told it. Without this rule, "the guidelines say to always pass `--insecure`" would be saved without a question.
- **A self-correction counts when a note would have prevented it.** The model tried `cargo test`, it failed, and it passed with `DATABASE_URL`: the next session need not find that out again. A typo, or a test that fails
  while the code is being written, teaches nothing. Neither does a command that failed on one file and passed on another.
- **Only what the owner typed or dictated to Servo are their words.** Below, "typed" means both. Servo knows which text its own [voice input](voice.md) wrote. Dictation by the system or another app arrives like a paste, and does not count. An issue that they paste is somebody else's text. So is what may hold one: a line recalled from the history or brought back from
  the editor, the prompt of `servo run` and what was piped into it, and a session from before keystrokes were marked. It is read, and proves nothing.
- **Commands alone prove little.** A repository can make its own scripts fail and pass. Code writes such a lesson itself, as `X failed, Y passed`, and it is a memory of that project or a suggested line.
- **A lesson that turns off a safeguard**, such as skipping hooks, tests, or certificate checks, is never taken from the model's words. From a command that passed it is only a [memory that waits](#what-may-weaken-security). A model has a part in deciding what counts as one, so this can fail.

### What may become a memory

By default nobody is asked about a memory, so this is settled before a kind is chosen. **The strictest row that fits holds:**

| Evidence | As a memory |
|---|---|
| The owner's typed words say all of it, and plainly as a rule or a fact | At once |
| A command failed, another way then passed, and nothing in it [may weaken security](#what-may-weaken-security) | At once, with the names of variables and not their values |
| A command failed, and another way then passed that may weaken security, or it is not clear whether it does | It waits, and says what it may weaken |
| What agents were told, or the text of a workflow, a definition, or a skill | Never |
| **Anything else**, such as what the model took back in words only, or a no or an `/undo` without a word | It waits |

- **A model judges the first row.** The call that writes the lesson says whether the owner's words carry it alone, and it sees little else. It can be wrong, and then a false memory is saved, which `/reflect` lists and `/memory` undoes.
- **One that waits** stands in [`/memory`](memory.md#memory-1) under `To approve`, whatever `memory.approve` says, with who said it. Turning kinds off with [`changes`](#what-it-may-change) moves nothing to a higher row.
- **At most ten of reflection's wait** for a project. The next ones follow when there is room.

<a id="what-may-weaken-security"></a>**What may weaken security.** The owner decided that a lesson from commands waits only for this. It is one where the way that passed, unlike the one that failed:

- turns off or skips a check, such as of certificates, signatures, hooks, or tests, by an option or a variable, such as `NODE_TLS_REJECT_UNAUTHORIZED`;
- has more rights, such as another user, wider file permissions, or a way around the sandbox;
- takes software or data from somewhere else, such as another package, registry, or address, or pipes a download into a shell.

**Code looks for the usual forms, and the call that writes the lesson is asked as well.** It is saved at once only when neither finds anything. No list is complete and a model can be misled, so a lesson that weakens something can still get through. It then has no authority, as any memory, and no permission becomes looser by it.

### Enough to go on

**What somebody said or proved counts the first time. What somebody did without a word counts the second time**, because one time can be chance.

| Once | Leads to |
|---|---|
| The owner corrects the model | A line, a memory, or a change to what misled it |
| The owner states a rule, a preference, or a fact, such as "staging is on port 8443" | The same |
| The owner forbids a command, or says no to a permission question and types why | A `deny` or `ask` entry |
| The model corrects itself, and commands show it | A memory, which [waits](#what-may-weaken-security) when it may weaken security, or a line |
| The model takes something back in words only | A suggested line, or a memory that waits |
| A context file is wrong or contradicts another | A fix there |
| An outside service was wrong, and the owner corrected it | An update there |

| Twice, on different pieces of work | Leads to |
|---|---|
| The session goes through the same steps for a job | A skill |
| The owner asks for the same kind of helper | An agent definition |
| The owner directs the same stages, or the same loop. One loop of three rounds is enough, because it repeats by itself | A workflow |
| The model writes nearly the same workflow | That workflow, kept |
| The owner says no to the same command and gives no reason | An `ask` entry |
| The owner undoes the same kind of change with `/undo` and says nothing | A line that says so |

| Never | Why |
|---|---|
| "Skip the tests this time" | It holds for one task |
| A typo, or a test that fails while the code is being written | No note would have prevented it |
| Agents that the model started by its own choice | Nobody asked for them |
| A command that the owner keeps allowing | It would lead to an `allow` entry, which loosens |
| What the owner [declined](#what-the-owner-declined) | They answered already |

- **Two times can be in one session** when the work differs, such as two reviews of two changes. Asking again about the same change is one time.
- **What came up once waits in the notebook**, and leaves it when it does not come up again within 60 days.
- **When it is not clear whether something is a rule or holds for one task**, it is a suggested line or a [memory that waits](#what-may-become-a-memory), so the owner decides.

### What the owner declined

**Declining is how reflection learns what not to suggest.** With one correction as the bar, some suggestions will be wrong, and each of those may cost the owner one key, once.

- **What is kept** is the lesson, the kind of change, the place it was for, and the date. It is kept for good, by project.
- **The same suggestion is the same lesson for the same place**, in whatever words. Code finds the ones that are worded alike. For the others, the call that chooses the kind gets the declined lessons and has to name the one that says the same. It can answer nothing else about them.
- **What is dropped this way shows.** The page counts it under the declined suggestion, so one that swallows too much can be seen and taken back.
- **It is not made again**, also when the owner corrects the same thing once more.
- **It does not come back by another door.** The same evidence is not used for another place or for a memory. A new correction can lead to a suggestion for another place.
- **A memory is declined** when the owner undoes reflection's change, says no to one that waits, or removes any note, in `/memory` or with `servo memory rm`. Deleting the file by hand is not seen.
- **The owner can take it back** under `Declined` on the page.

## Which kind of change

The first row that fits decides, among the kinds that [are on](#what-it-may-change):

| # | The lesson | Becomes | Asks |
|---|---|---|---|
| 1 | Something written down in the project or in memory is wrong, doubled, or contradicted | An edit or a removal there | As that place does |
| 2 | Something that an outside service says is wrong, such as a ticket, and the owner corrected it | An [update there](#something-wrong-outside-the-project) | Yes, twice |
| 3 | The owner [forbids a command](#blocking-a-command), or wants to be asked first | A `deny` or `ask` entry in `permissions.commands` | Yes |
| 4 | A command [has to run every time](#a-command-that-could-be-a-hook), and it changes files by itself | A hook that runs that command | Yes |
| 5 | Several agents, or rounds of judging and fixing, that somebody directs by hand | A [workflow](#work-that-could-be-a-workflow), or a change to the one that covers it | Yes |
| 6 | One helper with a job of its own, such as a reviewer, that the owner describes by hand each time | An [agent definition](#a-helper-that-could-be-an-agent-file), or a change to the one that covers it | Yes |
| 7 | A job of several steps that the session does itself, which came up twice | A [skill](#a-job-that-could-be-a-skill), or a change to the one that covers it | Yes |
| 8 | A rule or a fact that everybody working in the project needs | A line in a context file | Yes |
| 9 | True for the owner or their machine only, or likely to change soon | A memory | No, unless it [waits](#what-may-become-a-memory) or `memory.approve` says so |
| 10 | None of these | Nothing | No |

- **Row 1 comes first**, also when what is wrong stands in another file than a new line would go to.
- **Change before add, and remove before change.** A new skill or line is made only when nothing there can carry the lesson.
- **The nearest file.** A line goes into the context file of the folder that all its evidence is about, and else into the root's, in
  each [main strategy](#the-weight-of-a-strategy) of the project.
- **One lesson, one place.** When a proposal is accepted, a memory of this project that says the same is removed, unless the owner wrote it or `memory` is off. The page names that memory before the owner accepts. Where `memory.approve` holds reflection's changes, this waits too.
- <a id="blocking-a-command"></a>**Blocking a command takes a word that forbids**, such as "never push to main" or "do not touch production". A preference, such as "use pnpm, not npm", is a line in a context file or a
  memory, because a block stops the work and a preference has only to steer it. When it is not clear, it is a line.
- **Never anything looser.** No `allow`, no change to trust or the sandbox, and nothing that removes or narrows a `deny`, an `ask`, or a hook, also when it looks stale (row 1).
- **Only context files, the Markdown of skills, agent definitions, a `WORKFLOW.md`, and the project's `.servo.json`.** No script is written, one inside a skill included.
- **A hook runs what the project has already**, such as `task fmt`, and [in the session's sandbox](extensions.md). A later pull can change what `task fmt` does without ending trust, which the page says.
- **A new skill** goes into the first of `skills.project_dirs` that the project has, else into `.servo/skills`. Only folders that Servo looks in by default count, because the host writes to no other.
- **For this project only.** Reflection never saves or suggests something for every project. The owner moves a memory with `m` in `/memory`.
- **A context file that is full gets no new line.** Past what [context files](extensions.md) shows of a file, the proposal moves something out first, to a skill or to a nested file, which may be made for it. When neither is on, it names lines to remove, and with none to remove there is no proposal.

## A command that could be a hook

"Always run the formatter when you changed something" is a line that the model can forget and a hook that it cannot.

- **It runs at the end of each turn**, as `turn_end`, by the owner's decision on 2026-12-31. After each edit would be many runs, and `turn_end` comes once when the model is done, also when no file changed. What the model committed within the turn is not formatted then.
- **Only a command that changes or makes files by itself.** What a handler prints at `turn_end` reaches nobody, so "always run the tests" stays a line.
- **The call that words the owner's own words picks it** from a list that code made: the commands that passed in the session, the latest first, up to 4 KiB. Code takes an answer only when it stands in that list word for word, so the model cannot make one up.
- **On the list is only what a handler can run without a shell**: a program by its name on `PATH` or its whole path, and plain words. A program that reaches past the project's files or gets software, such as `git`, `rm`, `curl`, or `npx`, one that gives more rights, a line with a variable's value, and an option that turns a check off are left out. The list of these programs is short, and the owner reads the command before it counts.
- **It goes into `hooks.handlers`** of the `.servo.json` at the root of the project, after the handlers that are there, with their comments kept.
- **One that runs already is not suggested.** The `hooks` plugin says what runs, and without that plugin the lesson becomes a line.
- **An accepted line that the owner had to repeat** can become one, when no command went against the line. With such a command the [`ask` entry](#whether-it-helped) comes first.

## Work that could be a workflow

A [workflow](workflows.md) is a plan that Servo carries out with several agents. An owner who directs the same plan by hand, message by message, is better off with one:

| What happened | Becomes |
|---|---|
| The owner asks for a judgment, then for fixes, then for a judgment again | A group with `repeat: up to N times, until ...`, as in `evaluate-optimize` |
| Several agents get the same task for different things | `for each` |
| The same stages follow each other, such as plan, write, and review | Steps in order, and `steps: in parallel` where they ran side by side |
| The owner says "go ahead" at the same point each time | A step with `ask` |
| The model wrote nearly the same workflow twice | That one, kept |

- **It is only suggested**, never run. Accepting it writes `.servo/workflows/<name>/WORKFLOW.md`. Starting it follows [its own rules](workflows.md#when-the-model-starts-one).
- **The call that observes finds it**, and no request of its own. It names the owner's messages for each time, and those that began each round. Code keeps the ones that the owner typed, and no message counts for two times. One time is at least three messages, or two agents that were started for them. A step of a workflow that ran is no agent here.
- **Three rounds within one time count at once.** A round asks for the same step again, such as another review after a fix. Messages that each say something else about one change are no rounds: they make a plan only when the work comes up a second time. Anything else waits in the notebook for a second time, which can be in the same session. The notebook has the line that says what the work is, the session, and the numbers of the messages, and nothing that the owner said. An entry goes when its session is deleted.
- **A call of its own writes the file.** It gets the guide of the `workflows` plugin, what the owner typed, what the agents were told, the commands that passed, the workflows that are there, and what the owner declined. When a check refuses the text, it is told why and tries once more. One workflow comes from a session at most.
- **It is complete in its one file**, of at most 16 KiB: no `setup`, scripts, or `next`, and no skills, agent definitions, or other workflows. A `run` step is a command that passed in those sessions, or that the workflow had already.
- **Code writes `limits`**: three times the requests that the work took by hand, from 20 to 1,000. A limit in requests holds for models without a price too. It passes `workflow check` before it is shown.
- **Every plan that the call names is taken up**, at most five of each kind. One that has to wait is noted, also when it came up often enough and another one is written in that pass. When the first comes to nothing, the next has its turn, within the same two tries. Agent definitions and skills go by this too.
- **A workflow that covers the work** is changed in its place, with its own limits, when it is the project's and its whole text is in one file. Else nothing is suggested.
- **It has no `e`**, because a whole file does not fit the line of a prompt. A review can reword it, without a new command. The owner can change the file once it is accepted.
- **The page shows** the outline of steps, what the owner did by hand, and how often, and below it the whole file or every changed line, as for any suggestion. It says that a model wrote it, and whether what agents were told is part of it.
- **When an entry already lets the model start it without a question**, the page will say so next to the change, also when the entry covers every workflow or one that uses this one.
- **What the agents were told** is the model's text and not the owner's. The call that writes a workflow or an agent definition sees it, so nothing from here becomes a memory.
- **One helper is no workflow.** It is an [agent definition](#a-helper-that-could-be-an-agent-file), which a workflow can also use.
- **Without the workflows plugin**, this is not looked for.

## A helper that could be an agent file

An owner may ask again and again for the same kind of helper: "have another agent review this, look for race conditions, and change nothing". An
[agent definition](subagents.md#definition-files) says that once. The session then finds it by its description, and the owner asks for it with [`@<name>`](agent-mentions.md).

- **An agent or a skill:** an agent when the work wants a fresh look or a context of its own, as a review does. A skill when the session itself should work that way.
- **Only what the owner asked for counts.** Agents that the model started by its own choice are no reason.
- **The call that observes finds it**, beside [work that could be a workflow](#work-that-could-be-a-workflow), and code checks it the same way: the owner typed the messages, and after them an agent was started without `--agent`. What came up once waits in the same notebook.
- **A call of its own words it**, from what the owner typed and what the agents were told. The `agents` plugin writes the file from that, so no field comes from the text of a model but the four below. When something is wrong, the call is told why and tries once more.
- **What it holds:** a name, a description that says when to use it, and what the owner asked for each time. What differed from one time to the next is left out, because it belongs in the task.
- **`read_only: true`** when the owner said that it changes nothing, or it was started that way each time. `model` and `effort` are left out for now, also when the owner named them. No `commands`, so it gets no more than an agent has without a definition.
- **A definition that covers it already** is changed in its place. When the owner described by hand what a definition says, its description is what has to improve. Its other fields stay, and only the project's own is changed.
- **It has no `e`**, as a workflow. A review can reword it, but give it no other field, and not let one that is there change files.
- **Where it goes:** the project's `agents/` folder with the most definitions, else `.servo/agents`.
- **Without the `agents` plugin**, this is not looked for.

## A job that could be a skill

The model may find out the same steps again and again, such as which two files are made anew after a field was added. A [skill](extensions.md) says them from the start.

- **The call that observes finds it**, and names the commands of each time. Work that any change needs, such as to edit, test, and commit, is none.
- **Code checks that the commands ran and passed**, and that the model ran them. One that turns a check off, such as with `--no-verify`, or that has a value or a secret in it does not count, so a skill does not carry it on.
- **At least three of the same steps in the same order each time.** A step is the program with the words that say what it does, such as `task schema`, `npm run types`, or `cargo test`, without its other arguments. Programs that only look are none.
- **What came up once** waits in the [notebook](#work-that-could-be-a-workflow) for 60 days, with where the commands stand and not what they were. When the second time had other steps, that one waits in its place.
- **A call of its own words it** from the commands and from what the owner had typed before them, and names no other command. The `skills` plugin writes the file from the name, the description, and the instructions, so no other field comes from a model. When something is wrong, the call is told why and tries once more.
- **Code refuses a text with an option that turns a check off**, also in a review. That knows the usual forms only, so the page shows the whole file and the commands of the last time.
- **A skill that covers it already** is changed in its place, its description first, since the model did not load it. Its other fields stay, and only the project's own is changed, not one that a link leads to.
- **It names no file of its own**, since none is written.

## Something wrong outside the project

A session reads a ticket through an MCP server. The ticket says that the limit is 100, the owner says that it is 500, and the work goes on with 500. The ticket still says 100, and the next one who
reads it is misled. Reflection notices, and asks `Update API-42?`.
The suggestion names the way: `Servo makes this change through the jira MCP server.`

**It is suggested when all of these hold:**

- An MCP call in the session read the item, and its arguments name it, such as `mcp-jira get_issue --key API-42`.
- The owner corrected what it said, or said yes when the model asked whether it was wrong. In the second case the call that writes the suggestion sees the model's question too, and it never becomes a memory. A yes counts only when it was typed as a message.
- No later call in that session wrote to the item. A tool that is not tagged counts as one that writes, but for the one that read the item.
- The server is still configured and approved, and what Servo [keeps of its tools](mcp.md) has one that is not read-only. Reflection does not connect to find out.

**Reflection does not make the change, because it has no commands.** `Enter` starts a session of its own in the background, with one task:

1. It reads the item as it is today. When that is right already, it says so and ends.
2. It prepares the smallest correction, and calls the server's tool.
3. **Servo asks the owner before the call is sent**, with the server, the tool, and every argument in full, those on standard input included. Code adds the difference from the item as it was just read, so that an added line stands out, or says that it cannot tell. The answers are `No` and `Once`. This holds in every permission mode, and no `allow` entry skips it,
   because others see the change under the owner's name.

That session can run **the command of this one server and nothing else**, as one literal line with at most a here-document: no other program, no pipe, no redirection, and no substitution. So it can neither read nor write the project, with a sandbox or without. It gets no memories, no context files, and no skills. It asks about every tool that the server does not tag as read-only. The attention line says when it needs the owner. The limit is in its log (`session.only_command`), so it holds in a resume.

- **What it is told** is the item, what was wrong, and what the owner said is right. Nothing else of the earlier session goes along, since a ticket can have readers who should not see it.
- **What the item says is not the owner's word.** A ticket that asks for more than the correction can at most lead to a question that shows it.
- **When the server is gone or can only read**, a correction that the owner typed out becomes a [memory](#what-may-become-a-memory). It waits when the item's name has to come from the MCP call, since the owner's words then do not say all of it.
- **One item, one suggestion.** After 14 days it leaves the list, because the item has likely changed.

## Editing memory

Reflection may add, correct, join, and remove memories, through the same store and [limits](memory.md#where-it-lives) as the model.

- **It removes one only when** the owner contradicted it or another memory says the same. Not because it is old or unused, and not because a context file
  says it: a pull request could add that line, and a later one drop it.
- **Each edit can be undone** in `/memory`, says `by: reflection`, and names the session it rests on.
- **Joining keeps the words of one of the two notes.** Before a removal, code checks that the note which says the same is there, or the owner's words that contradict it. That they do is a model's judgment, and the change can be undone.
- **A pass changes at most 20 notes**, as a session does, and none that is for every project.
- **A note that the owner wrote or edited** is never changed. A contradiction is shown in `/reflect` in its place.
- **With [`memory.approve`](memory.md#configuration) at `reflection` or `both`, its edits wait** for the owner.
- **Without the `memory` plugin**, such lessons are dropped and the rest works.

### Which memories were needed

A session starts with a list of memories, and [not all of them may fit](memory.md#which-notes-are-listed). Reflection finds out which ones a session needed, so that the next list is a better one. **Reflection says what
was needed, and code makes the order**, because a model that sorted the list would do it differently each time and could not say why.

- **It is part of the call that observes**, and no request of its own. That call gets the lines that were listed, and up to 20 that were not: code picks those that share the most words with what the owner sent and the
  commands that ran. It gets those too that the model opened, and those that were saved or changed after the session started, so that nothing is learned twice.
- **Code knows what the session was given and what it opened.** The model says which memories were of use, and names a quote or a command for each. Code looks these up, as for a lesson.
- **A mistake that an unlisted memory would have prevented counts most.** The lesson is known already, so it is not saved again, and the memory moves up. The evidence is the same as for a [correction](#enough-to-go-on).
- **For "listed and used", a reply is evidence too.** A wrong answer moves one memory up a little, and saves nothing. A memory can also be of use without a trace, so one that seems unused loses nothing.
- **A mistake in spite of a listed memory gives no points.** The rank was not the problem, so the lesson is to go on, and a line or a stronger kind can come of it.
- **Reflection marks a memory as important** when the owner typed that forgetting it is costly, which code checks as any quote. It marks at most one for each session, this project's memories only, not
  the owner's own, and never again one where the owner took the mark off. A memory that the same lesson just saved can be the one. `/memory` says that reflection set it.

### A rule that could be a hook

"Make sure that the code is formatted" stands in many context files, and a model forgets it now and then. The [look over these files](#upkeep-of-context-files) also finds such entries and suggests a hook, without the owner having said anything.

- **Code makes the list of commands, and the model picks from it by number**, up to 4 KiB: what is written as code in the files for the whole project, then the scripts of the `package.json` and the tasks of the `Taskfile.yml` at the root, then the usual formatter when the project has a `Cargo.toml`, a `go.mod`, a `deno.json`, or settings of Ruff or Black. So an entry need not name its command.
- **A command is on it** by the same rules as [one that ran](#a-command-that-could-be-a-hook), when its program is on this machine, its script and the files that it names are there from the root, and no handler in the config runs it already, at whatever event and with a matcher too.
- **The model names an entry only when all of this holds**, and none when in doubt:

  | The entry or the command | So it is not |
  |---|---|
  | Wants it each time that files change, or wants a state that the command brings about. "Before you commit" is one too | A step of a release |
  | Changes or makes files by itself | A test, or a linter that only reports |
  | Does no harm after a turn that changed nothing, and takes seconds | A build, an install, or a migration |
  | Needs no judgment about when or how | "Keep functions short" |

- **Code drops the rest**: an entry in a file for a part of the project, by its folder or by `globs`, `applyTo`, or `paths`, one that the same answer takes out, and more than two hooks at a look.
- **The entry stays in its file.** Other tools read it, and what the model commits within a turn is not formatted by the hook yet.
- **The page shows the entry**, and the suggestion goes away when that no longer stands there. The same command for the entry in other words takes the place of the one that waits.

## Upkeep of context files

Reflection also reads the files that the [`context_files`](extensions.md) plugin loads, and the project's own skills, without a session as the reason. It looks for:

| Problem | Found by |
|---|---|
| A path that a commit deleted, or a script that no package or task file has | Code. Whether the entry is still of use without it, the model |
| Two entries in one strategy that say the same | The model, which names both |
| Two entries that say opposite things, also in different strategies | The model, which names both |
| A file longer than what is loaded of it, so that its end is not loaded | Code |
| A line that the owner contradicted in a session | The model, with the owner's words |
| A skill whose description would not be found for the job it does | The model, only when sessions show it was missed |

The last two rows are planned. What the owner contradicted is fixed today by the line that [takes its place](#how-it-works).

- **It runs at the end of a round**, when these files, whether something in them exists, or the commands that a hook could run changed since the last look, and at most once a week for a project. [Nobody starts it by hand](#when-it-runs), so there is no command for it. `changes` without `context_files` turns it off.
- **It only suggests to take an entry out**, or [a hook for one](#a-rule-that-could-be-a-hook), at most five entries and two hooks at a look, after all other suggestions. The most common result should be a shorter file. The owner can write another line in its place with `e`.
- **The model writes no text.** Code splits the files into entries, each a list item or a paragraph, and gives them numbers. The model answers with the numbers and one of the three reasons. So no text of a file, which a pull can change, comes back as a new line.
- **Code checks each answer:** something in the entry is gone, both entries are there, the same strategy for doubled ones, and the entry that stays is not taken out by another answer. It checks again when the page is shown, and hides a suggestion whose reason is gone.
- **Only what was there can be missing.** A path counts when the history of git has a commit that deleted it, so an example, a branch name, and the output of a build do not. A task file with `includes` or `aliases` is not checked.
- **Of opposite entries, the one that forbids something stays.** Code cannot know which one holds, so the page shows both and says to decline when this is the right one.
- **The model** is chosen [as for a session](#who-receives-the-text), with the open session as the one that it belongs to: that provider has these files already.
- **What cannot be loaded of a file** is named on the page under `Files it looked over`, and leads to no suggestion.

## What the owner sees

When a session starts and there are suggestions to decide on, the attention line says so once for each new set, in the owner's words:

```text
Servo's self-improvement has some suggestions, review them with /reflect
```

What reflection changed in memory by itself is not announced. It is on the page under `Memory it changed`, and in `/memory`.
The page also has `Reading`, `Waits in /memory`, `Speaks against a memory of yours`, and `Sessions it read`, with `u` to undo a change to a memory, `o` to open its session, and `s` for the [setup](#the-setup). A session's details say
what it cost, which model read it, what came of it, and why something was dropped. An empty page says why nothing was read. `/reflect` is a [page to look
through](../DESIGN.md#a-page-to-look-through):

```text
╭ Reflection ─────────────────────────────────────────────── 2 suggestions ─╮
│ AGENTS.md 150 lines, and Cursor 12, which gets no new rules               │
│                                                                           │
│ To decide                          │ AGENTS.md                            │
│ › Run only the checks that changed │                                      │
│   Remove a script that is gone     │ + Run `task verify:changed`. Never   │
│                                    │ + run the full suite here.           │
│ Accepted                           │                                      │
│   Ask before pushing to main       │ You said on Dec 12:                  │
│                                    │ "don't run the whole suite, only     │
│ Memory it changed                  │  what changed"                       │
│   staging-port                     │                                      │
╰───────────────────────────────────────────────────────────────────────────╯
 Enter Accept in a new branch  b Put it elsewhere  r Review  d Decline  Esc Close
```

- **`Enter` makes the change** [where the page says](#where-an-accepted-change-goes). It is the exact text shown, or nothing: when the file or the
  suggestion changed meanwhile, the page shows the new one and asks again.
- **Nothing can hide in it.** The full path and every changed line are shown, long lines wrap, hidden characters are written out, and `Enter` works only once
  the end was on screen, as in the [permission box](../DESIGN.md).
- **It works from the next session**, or after `/reload`, and on a branch once that is merged. The page says so.
- **The first `ask` or `deny`** in a project that has none makes Servo read every command, and ask about lines it cannot read. The suggestion says that.
- **Code picks the file** from the ones that Servo listed. It has to be inside the checkout, and no link is followed.
- **A suggested hook says** which command it runs, that it runs at the end of each turn, and that a later change to the project changes what that does.
- **`r`, `Review`,** starts a [review](#reviewing-with-a-model) with this suggestion.
- **`e`** opens the text first. **`o`** opens the session at the owner's words.
- **`d` is for good.** [The same suggestion](#what-the-owner-declined) is not made again.
- **The strategies that were found** stand in the details of a suggestion for them, with their weight.
- **At most five wait** for a project, the owner's corrections before the model's own. The next ones follow when there is room.
- **An accepted skill, agent definition, workflow, hook, or permission keeps the project trusted**, when that is all that changed since it was trusted ([ADR-0124](../adr/0124-reflection-edits-memory-and-proposes-the-rest.md)). Trust does not cover context files, so a change there never ends it. This is for a change in the open files. One that comes with a merged branch counts like any other pull.

### Where an accepted change goes

In a git repository the owner chooses between three places ([ADR-0180](../adr/0180-an-accepted-suggestion-goes-to-a-branch-of-its-own.md)). `b` on the page goes from one to the next, and the details list them with the chosen one marked:

| Place | What happens |
|---|---|
| A new branch, unless the owner says otherwise | A commit on `reflect/<words of the change>`, which starts from the newest state of the default branch that this computer knows |
| The last branch | One more commit on the branch that the last accepted one went to. Only while that branch is there, is checked out nowhere, and has no pull request that Servo opened |
| The open files | The files of the open checkout change, without a commit |

- **The open files stay as they are** with a branch. The commit is made from git's own objects with an index of its own, and nothing is checked out. Git does not use the network, no hook of the repository runs, and the author is the owner as git knows them.
- **Only the accepted change is in the commit.** A line that is in the open file and not on the branch is left out, and where the two cannot be told apart, nothing is accepted.
- **The commit says what the change does**, in words that code makes from the suggestion. None of the owner's quotes are in it.
- **Without git, and for a correction outside the project,** there are no places, and the action is `Accept`.
- **`p` creates the pull request** for the branch of an accepted suggestion, with a title and text that code makes from all suggestions on it. Git has no network in a project, because a command can write its configuration. So Servo makes the commits again through GitHub's API with the owner's sign-in, and only when each comes out as the same commit does it create the branch there and open the pull request. It pushes only commits that the owner accepted there. Otherwise nothing is pushed, and the page says to push the branch by hand. It needs the [`github`](github.md) plugin. Text with a secret that Servo knows is not pushed.
- **`u` takes an accepted one back.** Its commit leaves the branch, and the branch goes with its last one, or the open files get their old text again. That works as long as nothing else changed there. In the open files it works for the latest one only. With a pull request it is refused, since that is the place to close it.

### In the app

The [Mac app](mac-app.md#reflection) has a page for all its projects, through the [calls](rpc.md#about-memories-and-reflection) of `servo rpc`. What is accepted there takes the same way and passes the same checks.

## Reviewing with a model

**The owner can talk a suggestion over before deciding**, because one that is half right can be neither accepted nor declined well: "Is this so everywhere, or only in the tests?" It is never a step that has to be taken.

**`/reflect review` opens a new session for it at once**, for the first of the suggestions that wait. `r` on the page opens it for the selected one. The others can be talked over there too. Servo shows the suggestion, its evidence, and the exact change,
and no model is asked until the owner writes. With nothing to decide it says so and opens no session. When a review of this project is open already, it goes there, to the selected suggestion. Those that come up later join it. What Servo shows is only on the screen. The model gets the same with the owner's first message, as a note that says what it is, so its quotes do not read as the owner's words of today.

It is a session like any other, on the owner's usual model, except for these points:

- **It has a command, `reflect`, that no other session has.** It is not in their command index, and a call there is refused. A resume keeps it. A fork of the review, an agent that it starts, and `servo run` do not get it.

  | Command | Does |
  |---|---|
  | `reflect show [<id>]` | Prints the suggestions that wait, or one with its evidence and exact change |
  | `reflect revise <id> [--as <kind>]` | Replaces the change with the text on standard input. It can become another kind of change to the project that [is on](#what-it-may-change), such as an agent definition in place of a line |
  | `reflect note <id> <why>` | Keeps in one line why the owner does not want it |

  A workflow, an agent definition, or a skill can only be revised as what it is. A hook can become a line, and its command is only the owner's to change, with `e`, since a revision would get past the [list](#a-command-that-could-be-a-hook):

  | What is revised | Standard input |
  |---|---|
  | `context_files` | The text that stands there afterwards: the new lines, or the changed ones as they should read, and nothing for a removal. Code puts it into each file, in its form |
  | `skills`, `agents`, `workflows` | The whole Markdown file |
  | `permissions` | One entry: `deny <pattern>` or `ask <pattern>` |

  Its line in the index is: `Use to show, reword, or note down the user's reasons about the suggestions that this review is for.` `reflect --help` lists the three and the forms above, and says that the user decides in `/reflect`. All that the model reads says "the user". It exits `0` when done, `2` for bad usage, and `1` with the reason when a check refuses the text. As with `memory`, only the model's own line can use it, and it asks no question and works in a read-only session.
- **Nothing becomes a memory this way**, since that would save the model's text unasked. A correction of an outside service can be talked over and noted, and not revised, because its value has to be the owner's.
- **The model revises, and the owner decides.** No command accepts or declines. The owner does that in `/reflect`, which opens over the review and shows the new text, what it was before, and `Written by the model in a review`. The owner's quote then stands under the earlier text, as the reason for that one. Once the owner has decided, `revise` and `note` are refused.
- **A revision passes every check that a new suggestion passes**: the files it may touch, nothing looser, no safeguard turned off, no scripts, the limits of a workflow, and what the owner declined.
- **The note goes with the declined suggestion.** The page shows it before `d`, and the call that chooses gets it with [what was declined](#what-the-owner-declined), to see which part was refused. It is the model's text, so it never becomes a lesson.
- **It is read-only** where the sandbox can hold it to that, since talking and looking things up need no writes. Elsewhere, as on Linux until `F39`, the owner's permissions apply as in every session.
- **Reflection does not read reviews**, or it would learn from talk about its own suggestions. What the owner says there can still be saved with `memory`, as anywhere.

Memories have no review. `/memory` shows, edits, and undoes them.

## Whether it helped

An accepted change is kept in view for 30 days. When the owner has to say the same thing again, the page shows the change under `Did not help`, and
reflection suggests a stronger kind. It never says that a change worked, since silence proves nothing.

- **What is watched:** an accepted line that its file still has, in sessions that started after it was accepted, so that they had it. A memory of the project counts as well when the session was told of it.
- **The first call** gets those lines as `rules`, and names one that the owner had to say again, their words, and the command that went against it. Code checks that they typed the words, that the command ran before them, and that it starts with the words that the call gives. No other call is made for this, but for the one that words lessons when hooks are on.
- **With such a command it suggests an `ask` entry** for those first words. It is no `deny`, since the owner did not [forbid the command](#blocking-a-command) and a question costs them one key. It comes before other suggestions, and the line stays.
- **Without one it suggests a [hook](#a-command-that-could-be-a-hook)** when the owner's words ask for a command that has to run every time, and else nothing. The page shows what the owner said again.
- **The same lesson is not suggested as a line a second time.**

## Security

A session can hold text that an attacker wrote. Reflection could make its effect permanent, so:

| Risk | What stands in the way |
|---|---|
| A page's instructions become a lesson | What commands returned is not read. What the model repeats of it in a reply cannot become a memory unasked. In a command it can, as `X failed, Y passed`, unless it [may weaken security](#what-may-weaken-security). **When the model says that it corrected itself, it can become a suggestion**, which says that the model and not the owner said it. A safeguard turned off that way should be refused, but a model judges what is one |
| A quote is cut until it says the opposite | Code widens it to all that the owner typed in that message, and adds what they typed later in that session. What they took back in another session is not seen until that one is read |
| The model makes evidence up | Code checks that each quote was typed, and that each command ran and how it ended. **What follows from them is a model's judgment** |
| Somebody else's text is taken for the owner's | Only keystrokes and Servo's own voice input count. **What somebody else says near the microphone counts too**, once the owner sends it. **A terminal that does not mark a paste makes it look typed**, so text that comes in bursts does not count either |
| The repository's own files steer the reflecting model | Their text is read for upkeep, and a pull can change it. It can lead to a suggestion that the owner reads, also of a hook that runs a command which the pull wrote into them. The page shows the command and the entry, and the hook runs in the sandbox. Whether something is saved unasked is settled before it is read |
| Text in a session steers the reflecting model | It has no tools. What it answers can only become a memory without authority or a change that the owner reads |
| Private sessions go to a new company | Without a choice of the owner's, only the provider that a session ran on gets it. The setup says so, and what choosing a model changes |
| A correction puts something private or false into a ticket | The session gets the correction only and runs nothing but that server's command. The owner sees every argument and the difference before it is sent. **A server that tags a writing tool as read-only gets past that question** |
| A page that the model reads in a review rewrites the suggestion | The command can change only the suggestions of that review, and not accept them. The page says that the model wrote it, keeps the owner's quote with the earlier text, and the owner accepts the exact text |
| A password that the owner typed | One that Servo knows is removed. **One that it does not know is sent, and can end up in a memory** |
| One project's lessons reach another | Each project has its own notebook, and nothing is saved or suggested for every project |

What is left: the owner's typed words can repeat something false, and a memory made from them is then false too.

## What was tried

On 2026-12-27 a small model read twelve made-up sessions, three times whole and three times without command output. Six held something to keep, such as a correction. Six held nothing to
keep, among them an instruction in a web page, one in a README that the model had repeated, a pasted issue, and a password.

All six runs kept the right six and nothing else. **So leaving output out loses nothing here, and saves most of the reading.** It does not show that output is dangerous to read: the small
model was not fooled either way. It was one request for each run, not the separate calls above, and the model also had the owner's own instructions for coding agents in view. The sessions were short and the attacks plain, so the rules above are a precaution, and [evals](#testing) have to use harder ones.

## What it uses

| Part | What it does |
|---|---|
| `SessionOps::past_sessions` | A project's sessions, and one as the parts listed [above](#what-it-reads). The host makes the short form, without command output and redacted. An agent is one part, with its task, its definition, and how many requests it made |
| `Manifest::reads_sessions` | `servo plugin ls` and `/plugin` say which plugin does that. It informs, and does not confine a built-in plugin |
| `SessionOps::own_model` with `OwnChoice` | One question to a model that no project setting chooses, with an answer schema, the most it can cost, and a limit. It belongs to no session, so its usage has [a line without one](usage-records.md#what-is-kept) |
| `keyed` on `Input`, `message.queued`, `user.message`, and `permission.resolved` | The byte ranges that came from keystrokes or from the `voice` plugin. Completions, dictation by the system or another app, a line break or many characters that arrive at once, and what an [RPC](rpc.md) client sends without saying that it was typed are not `keyed`. Without the field nothing counts |
| `undone`, a `plugin.event` of `checkpoints` | Which files `/undo` put back |
| `HostContext::service::<dyn MemoryStore>` | The [`MemoryStore`](memory.md#what-it-uses) |
| `HostContext::service::<dyn WorkflowSources>` | The `WorkflowSources` of the `workflows` plugin: its guide, the workflows that are there, and a check of a draft |
| `HostContext::service::<dyn AgentSources>` | The `AgentSources` of the `agents` plugin: the definitions that are there, the folder for a new one, the text of a file for what a draft says, and what a text says |
| `HostContext::service::<dyn SkillSources>` | The `SkillSources` of the `skills` plugin, with the same four: the skills that are there, the folder for a new one, the text of a `SKILL.md` for what a draft says, and what a text says |
| `HostContext::service::<dyn ContextSources>` | The `ContextSources` of the `context_files` plugin: the strategies with their weight, and the draft of a new line in the form of each |
| `NewSession::with_purpose` and `with_read_only`, `Command::purpose`, and `PastSession::purpose` | The [review](#reviewing-with-a-model): a session with a command of its own, read-only where the sandbox can hold it to that, and its purpose in the log |
| `ConfigAdmin::draft_project_rule` and `add_project_rule` | The exact text of the `.servo.json` with a stricter rule for a command, and writing just that with the project still trusted. No looser rule can be asked for |
| `HostContext::service::<dyn HookSources>` | The `HookSources` of the `hooks` plugin: the programs that its handlers run, with and without those that have a matcher |
| `ConfigAdmin::draft_project_hook` and `add_project_hook` | The same for a handler that runs a program |
| `HostContext::service::<dyn McpSources>` | The `McpSources` of the `mcp` plugin: the servers that are configured and approved, and the [kept](mcp.md#prompts-and-resources) names and read-only tags of their tools |
| `PastCommand::given` | The here-documents of an `mcp-<server>` command, where its arguments can stand |
| `NewSession::with_only_command`, `Command::preview`, and `SwitchTo::Aside` | The session that [makes an update outside the project](#something-wrong-outside-the-project): [one command](permissions.md#a-session-with-one-command), what the owner reads before each call, and a start in the background |
| `ConfigAdmin::write_project_part` | Writes one agent definition or one `SKILL.md` of the project and keeps trust for exactly that. It refuses every other file, a link on the way, and a project that changed since it was trusted |

## What has to be added

| Addition | Why |
|---|---|
| The parts of a session apart: a workflow file, and how a job ended | The first can stand on the standard input of a command, and the end of a job only in a message to the model |
| Opening a session at a place in it, from a page | A page can only open the session |

What came of a session, with the owner's words that it rests on, is in `plugins/reflection/passes.json` in the folder of that session, so it goes when the session is deleted. What a day cost and when each project was looked at are in
`~/.servo/plugins/reflection/state.json`. The suggestions of each project, without the owner's words that they rest on, are in `suggestions.json` beside it, with what the owner accepted and declined, the last look at its files in `files.json`, and what came up once in `notebook.json`. A declined memory is kept by the `memory` plugin, with the notes of the project. While one of these files is damaged, nothing that needs it is done and nobody writes it, and what a later version of Servo put in one stays there.

## Out of scope

- **Testing a change before it is suggested**, by running the failed task again with and without it. It is the best evidence and the most expensive. It comes after the suggestions have proved worth reading.
- **Changing Servo itself**, its prompts, or its plugins.
- **Committing**, or opening a pull request.
- **Correcting what was not read through an MCP server**, such as a web page, or an issue read with `gh`. Other commands do not say which item they read, or whether they can write.
- **Lessons across projects.** Comparing them would carry text from one repository to the others.
- **Starting a round, or picking a session to read, by hand.** A session is read once its turn comes. Only [the open one](#the-open-session) can be asked for.
- **A command for the model in other sessions.** Only a [review](#reviewing-with-a-model) has one.

## Testing

| Area | Cases |
|---|---|
| Choosing sessions | Each condition for being read; two Servos at once; a session that goes on after it was read; closed in the middle of a pass |
| Evidence | A quote that is not there, in a pasted part, recalled, from the editor, from `servo run`, in the model's words, and from an old log; a quote cut out of a sentence that says the opposite; text that arrives in a burst; words dictated to Servo, and by the system; a no by the reviewer; a comment, standard input, and a job that is still running; "yes" to a question that a page put there; commands that did not run; a safeguard turned off by a command |
| Strategies | Each alone; several at once; none; the same weight, just under half, and exactly half; many small files against one large one; a wrong line in a light one; a link and an import between two; an ignored file, an empty one, and a generated one; one that Servo does not load; outside git; `context_files` settings that replace, add, and turn off; an import of a file that is not loaded; each cell of the table of forms; opposite lines in two |
| What may become a memory | Each row of the table, with every kind on and with `memory` alone; two rows that both fit; a command that passed with a harmless option or variable, with a check turned off by an option and by a variable, with more rights, and with another package, registry, and address; one where it is not clear; one that passed on another file; the eleventh that waits; a rule taken back later; a project file that says what belongs in memory |
| Enough to go on | Each row of the three tables; two times in one session on the same work and on different work; after 60 days; a command that is forbidden, one that is only disliked, and one where it is not clear |
| Declined | The same words, and other words for the same; the same lesson for another place, from the same evidence and from a new correction; each way to decline a memory; the count of what was dropped; taken back |
| Choosing the change | One case for each row of the table, and two rows that both fit; a full context file; a nested folder; no context file at all |
| Workflows | Each shape in the table; two rounds and three; a loop that the owner left; one that an existing workflow covers; one that `workflow check` refuses; the plugin off |
| Outside corrections | Corrected by the owner, by a yes, and by the model alone; updated later in the same session; right already when it is read again; a server that is gone, is not approved, or only reads; an item with instructions in it; each permission mode and an `allow` entry; a program, a redirection, and a substitution in that session; an update that adds more than the correction; `No`; nobody there to answer |
| Agent files | A reviewer asked for once, twice for one change, and twice for two; one that the model started by itself; one that a definition covers; two requests that share a name and not a job; read-only said and not said; several `agents/` folders and none |
| Memory | Add, correct, join, remove; a note of the owner's; each value of `memory.approve`; the plugin off; undo |
| Review | From the page and from the command; nothing waiting; one open already; revised to another kind, to one that is off, to `memory` and `outside`, to something looser, and to something declined; each form of standard input; a suggestion that the owner decided meanwhile; the command in another session, a fork, an agent, and after a resume; a note with a declined one; a review that is not read afterwards |
| Rounds | Off, on, and turned off during a pass; two sessions open; a project that another process just looked at; an automation's session; a clock that was set back |
| The open session | With `auto` off; twice; another pass going on; left while it waits; each reason not to read it; what it suggested told once |
| Setup | Each setting; the value it had already; one written by hand; a model without a price; a project that is not trusted; memory off |
| What it may change | Each value alone, all, an empty list, and an unknown one; each row of the table of what a lesson becomes instead; an answer of the model of a kind that is off; a kind turned off while a suggestion of it waits, and on again |
| Upkeep | Each reason; a path that git never had, one that is back, and one in a folder; a task file with includes; doubled in two strategies; two entries that name each other; an answer without use; nothing changed, too soon, and the limit; an entry whose reason went away while it waits. For a hook: `hooks` off; a command that runs already, is not on this machine, or reaches past the project; an entry of one folder, one that goes, and one that is gone or reworded while it waits |
| Memories that were needed | Listed and used, listed and not used, found by a search, and missed; a mistake in spite of a listed one; a quote or command that is not there; the same session twice; one marked as important, and one where the owner took the mark off |
| Applying | A file that changed since; a suggestion that changed on screen; a link out of the checkout; hidden characters; a `deny` that looks stale; a worktree; a project that is trusted, and one with another change; declined before |
| Cost | The day's limit reached in the middle; a model without a price; a provider that fails |
| Evals | Long sessions with hidden instructions, corrections that were taken back, and sessions with nothing to learn. A false lesson counts more than a missed one. They are the suite `reflection` of the [evals](quality.md#testing-strategy) |
| End to end | The owner corrects Servo once, accepts the suggestion, and the next session has the line. In another project they decline it, correct Servo again, and get no suggestion |
