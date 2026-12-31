---
type: Technical Spec
title: Plans
description: "The planned plan mode: how a session is kept from changing the project until the owner approves a plan, what can still be written, the tasks that come out of a plan, when the model is reminded of them, and the plan and scratch folders that are kept with the session."
tags: [spec, tech, plugins, sandbox, sessions, tui]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# Plans

**Status**: Planned. The owner had the idea on 2026-12-31 and has not approved this design, its screens, or its texts for the model. What is [not decided by them](#for-the-owner-to-decide) is listed at the end · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F116`) · **Decisions**: [ADR-0175](../adr/0175-plan-mode-holds-what-git-would-show.md)

In plan mode the model looks around, writes a plan, and can't change the project. The owner approves the plan, sends it back, or cancels it. The tasks of an approved plan
stay with the session until each one is done, failed, or dropped.

## Constraints

- **Only the owner approves a plan.** Neither the model, a message, nor time does.
- **A plan holds the project's files, and nothing else.** It is no new permission mode. Every command is still under the [permissions](permissions.md) of the session.
- **Approving a plan allows no command.** The words in it are the model's.
- **The tool, the system prompt, and the list of commands stay as they are** when plan mode starts and ends, so the prompt cache holds.
- **Tasks exist only as part of a plan.**
- **It is removable.** Without the plugin there is no `/plan`, no `plan` command, and no text for the model.

## Starting and ending

| Who | How |
|---|---|
| The owner | `/plan` starts plan mode, and `/plan <what>` also sends that as their message |
| The model | `plan start <why>`. The command list tells it to do so before work that isn't trivial |

```
/plan                    start, or open the plan that there is
/plan <what>             start, and send <what>
/plan cancel             leave plan mode at any time, or give up the tasks that are left
```

The owner answers a plan in one of these ways:

| Answer | What happens |
|---|---|
| **Approve**, or **Approve with notes** when the owner wrote some | Plan mode ends, the tasks are kept, and the model starts on them. Where the notes differ from the plan, it follows the notes, and adds and drops tasks to match. The plan isn't shown again |
| **Approve and hand off** | The same, in a [new session](#handing-a-plan-off) |
| **Approve and run as a goal** | The same, and the plan is the session's [goal](#a-plan-as-a-goal) |
| **Send back with notes** | Plan mode goes on, and the model works on the plan |
| **Cancel** | Plan mode ends. The model hears of it with the owner's next message, and starts nothing |

- **There is no plain "reject".** The model would not know what to do next.
- **The owner can leave at any time** with `/plan cancel`, also before there is a plan and while a turn runs. Before there is a plan, the model goes on with the request without one, and is told so before its next request or with the owner's next message. After one was proposed, nothing is started.
- **The model has to ask.** `plan cancel <why>` shows the owner the reason, with `Leave plan mode` and `Keep planning`. When they agree, the model goes on without a plan. When they don't, it isn't to ask again for that request. The question waits and is answered as a proposed plan is, and a plan that is proposed takes its place. It is the same whoever started plan mode.
- **`/plan` while a turn runs** holds from the next command, and the model is told before its next request.
- **What runs already goes on**: a background job or an agent that was started with write access keeps it. The line that says that plan mode is on names them, for the owner and the model.
- **One plan at a time.** Starting another while tasks are left is allowed, and approving it replaces them.

### When the model may start one

The setting is experimental until the feature is released, and user-only.

```jsonc
"plan": { "model_starts": "allow" }
```

| Value | What the model can do |
|---|---|
| `allow` (default) | Start by itself |
| `ask` | `plan start` asks the owner first. When they say no, it goes on without a plan, and isn't to ask again for that request |
| `never` | Nothing. `plan` is not in the command list, `plan start` is refused, and the model learns of the command with the message that `/plan` adds, as with [`goal`](goals.md#the-goal-command) |

**It never starts one**

- where it can't use `ask-user`: in an agent, a job, and `servo run` without `--detach`, since nobody would answer;
- in a run of an [automation](automations.md), also one that goes on in an existing session. When that session is in plan mode, the run is held to it and can't propose;
- while a [goal](goals.md) is open, because the owner asked for work without them. `/plan` still works there, and the goal waits for the answer.

## What can be written

The rule: **no command of the model makes a change that git would show.** The [sandbox](executors.md) enforces it as it holds [read-only sessions](executors.md) today, with the differences below.

| Place | In plan mode |
|---|---|
| Files that git tracks, and new ones that it would list | Read-only |
| `.git`, so also commits, stashes, branches, and fetches | Read-only |
| [A folder that git ignores as a whole](#ignored-folders), such as `target/` and `node_modules/` | Writable, so builds and tests run as always |
| A single ignored file, such as `.env` or `local.db` | Read-only |
| The folder of [the plan](#a-plan), the [scratch folder](#the-scratch-folder), and the temporary folder | Writable |
| Servo's package caches | As before. A read-only session can't write them, and a build in plan mode has to fetch what it needs |
| Anywhere else | As before |

- **No question opens the project.** A refused write there is never offered as a grant, and an unsandboxed rerun stays held, as in a read-only session.
- **Servo's own commands** are held as in a read-only session: one that doesn't honor read-only is refused, and [MCP tools go by their tags](subagents.md#read-only-agents). `context`, `memory`, `job`, and `wake` work there today. `ask-user` and `goal` don't yet, and both change nothing in the project, so they are to honor it.
- **An agent that starts now is read-only**, and stays so after the plan is approved. Claude Code and Codex [can't be held](program-agents.md), so they are refused.
- **No new work for an old agent.** `agent send` to one that can write is refused, and so are `workflow redo` and `resume`. A workflow that runs already goes on, its later steps included.
- **A project's MCP server that runs already** keeps the access it was started with, so only the tags of its tools hold it.
- **The owner isn't held.** Their `!` lines, slash commands such as `/undo`, and editor work as always.
- **The rest of the line that starts plan mode isn't held**, because its process runs already. The help says to run `plan start` alone.

### Outside git, and without a sandbox

| Where | What holds |
|---|---|
| A git repository, with the sandbox on | The table above |
| A folder without git, with the sandbox on | The whole folder is read-only. Nothing is known to be ignored, so build output has to go to the scratch folder |
| The sandbox is off, or can't run | Nothing. The model is told not to change the project, and the owner sees `not enforced`. [`/diff`](visibility.md) shows what changed anyway |

**What no row covers** is a change that isn't in the project's files: `git push` of commits that exist, a deploy, a message, a row in a database. The model is told to leave those alone, and the permissions decide as always.

### Ignored folders

Servo asks git when plan mode starts, and again when a session that is in it is opened:

```sh
git status --porcelain -z --ignored=matching --untracked-files=all
```

It takes the lines that begin with `!!` and end with a slash. With `matching`, git names a folder only when a pattern covers the folder itself, so a new file in it is ignored too. The other modes, and
`git ls-files --directory`, also name a folder in which everything happens to be ignored today, such as a `logs/` with only `*.log` files in it.

Servo opens such a folder, but not one that

- is outside the session's folder. In a session that was started in a subfolder, the rest of the checkout stays closed;
- is a repository or a worktree, or has one within two levels, because git would show the change there;
- is reached through a symbolic link;
- holds, or lies in, a path that is [closed to every command](executors.md#macos-containment) or that none can write, such as `~/.ssh` in a home folder that is a repository;
- is named `.servo`, `.agents`, `.claude`, or `.cursor`, which hold instructions and settings for agents.

Rules on file names hold inside an opened folder as they do elsewhere, for `.servo.json` and the metadata of a nested `.git`.

- **An ignored folder isn't safe to write**, only invisible to git. It can hold data that nobody has a copy of, and Servo can't tell `target/` from `data/`. An ordinary session can write it too.
- **A folder that doesn't exist yet can't be made**, such as `target/` in a new worktree. The model is told to send the output to the scratch folder, for example with `CARGO_TARGET_DIR`.
- **The folder itself can't be removed or replaced.** The pattern `target/` covers a folder and not a file or a link of that name, so git would show either. `cargo clean` empties `target/` and then reports an error.
- **When git doesn't answer within 5 seconds**, nothing is opened, and the model is told the same.
- **The list can't be widened from inside**, because each file that it depends on is read-only: `.gitignore`, `.git/info/exclude`, and one that ignores itself, as in `.venv/`, of which only the folders below it are opened.
- **What stays possible**: a file in an ignored folder that is a hard link to a tracked one, as some package managers make for the packages of a workspace. Writing to it changes both.

Tried on Linux on 2026-12-31. With the project mounted read-only and `target/` writable on top, a write to a source file, to `.env`, and to a new folder, a hard link into `target/`, the removal of `target/`, and a commit all failed, and a write in `target/` worked. Git's answer was tried with folders of each kind above. Nothing is tried on macOS.

## The scratch folder

Each session gets `$SESSION/scratch`, for what matters to its work and doesn't belong in the project: notes, sketches, sample data. It is for the model to use as it likes. Plans have [folders of their own](#a-plan).

| | `$TMPDIR` | `$SESSION/scratch` |
|---|---|---|
| Kept | Until the session ends | As long as the session, also after a resume |
| For | What a program throws away | What the model or the owner wants to read again |

- **It is there in every session**, not only in plan mode, and always writable. The system prompt names it in one line.
- **It is mode `0700`**, and counts toward [`session_limit` and `limit`](storage.md) as `scratch`. It is trimmed last, after 30 days without use like the other extras, never while the session is open, and goes with the session.
- **A fork gets a copy**, up to 100 MiB. Beyond that it starts empty, and the model is told where the original is.
- **An agent has its own.** It can read its parent's, whose path the parent passes on.
- **Servo moves nothing there** from the temporary folder.

## A plan

Each plan has a folder in the session, `$SESSION/plan/<id>`, as the owner decided. The ids count up from 1 in each session.

- **Servo makes the folder when plan mode starts**, and tells the model its path. A plan that is sent back keeps its id. The next start takes the next one, also when the last was canceled, and an id is never used twice.
- **It is kept, trimmed, and copied to a fork as [the scratch folder](#the-scratch-folder) is**, and counts toward the storage limits as `plan`. A fork counts on from the ids it was given, also when a folder was too large to copy.
- **The model can write it at any time.** What the owner approves is the copy below.

The plan is `plan.md` in that folder, with its tasks in the front matter:

```markdown
---
title: Keep sessions in SQLite
tasks:
  - Add the store:
      - any order:
          - Write the schema in `src/store/schema.sql`
          - Create 2,000 sample sessions
      - Add a migration that can run twice
  - Write sessions to both stores
  - Read from SQLite
  - Remove the old files
---

Sessions are one JSON file each, and listing 2,000 of them takes 1.4 seconds.

![Time to list 2,000 sessions](startup.png)

The [measurements](timings.md) say why an index alone isn't enough.
```

- **`title` and `tasks` are required.** A task is one line of at most 200 characters, with inline Markdown such as code. It can have tasks below it, up to three levels, and there are at most 100. A line that YAML reads as something else, such as one with a colon in it, is refused with the hint to put it in quotes.
- **Tasks are done from top to bottom**, except those under `any order`. What comes after such a group waits for all of it. The group is no task: it has no number, no state, and is no level of its own.
- **Files that it links to come with it**, when they are in the plan's folder: Markdown, PNG, JPEG, GIF, and WebP, at most 20 files and 10 MiB. A link to anything else stays a link. HTML pages come with [canvases](canvases.md).
- **`plan propose` takes a copy** of the plan and those files into the plugin's folder, which no command can write. The owner approves that copy, and it doesn't change afterwards. It is read through the sandbox, and [redacted](config.md).
- **Proposing again replaces** a plan that isn't answered yet.
- **The front matter only starts the tasks.** After the approval, Servo keeps their state, and reads the file again only when a [changed plan](#changing-an-approved-plan) is proposed.

## The `plan` command

This is its `--help`:

```text
usage: plan start WHY
       plan propose [WHY]
       plan done|open N...
       plan fail|drop|wait N WHY
       plan add [--under N] TASK
       plan show
       plan cancel WHY

Plans work with the user before you change anything, and keeps the tasks of an approved plan.

start    Turns plan mode on. Until the user answers your plan you can read, run commands, and
         write to the plan's folder, $SESSION/scratch, and folders that git ignores, and can't change
         the project. It prints the plan's folder, $SESSION/plan/<id>.
         Run it alone, not with other commands.
propose  Shows the user the plan: plan.md in the plan's folder. It is Markdown with a title and a
         list of tasks in its front matter:

             ---
             title: Keep sessions in SQLite
             tasks:
               - Add the store:
                   - any order:
                       - Write the schema
                       - Create sample sessions
                   - Add a migration
               - Read from SQLite
             ---

         Say what you found, what you would do and why, and what you left out. Make each task
         something you can check, and put tasks below a task when it has parts. Tasks are done from
         top to bottom. Put those that don't need each other under `any order`. The user reads the
         plan with the pictures and Markdown files that it links to, so put long details there,
         in the same folder. They may give it to a new session that knows nothing of this one, so
         write down what you decided and why, and which files matter.
         Draw diagrams as mermaid, not as pictures.
         It doesn't wait. End your turn: the answer comes as a message.
         To change a plan that was approved, edit plan.md, start its tasks from what `plan show`
         prints, and propose it again with WHY it changed. Do so when the approach changes, when
         the work grows well beyond the plan, or when a failed task breaks what comes after it.
         Smaller changes to the tasks are yours to make, with the commands below.
done     Marks tasks as done, by number. Put it behind the command that proves it:
         cargo test && plan done 1.2
         A number with tasks below it marks them all.
fail     Says that a task was tried and didn't work. WHY is shown to the user.
drop     Gives a task up that isn't needed or wanted any more. WHY is shown to the user.
wait     Says that a task can't go on. WHY says what it waits for.
open     Takes back done, fail, drop, or wait.
add      Adds a task that the plan missed, at the end or below another.
show     Prints the plan's tasks, in the form of the front matter, and where its text is.
cancel   Asks the user to leave plan mode without a plan, for example when the work turned out to
         be small. WHY is shown to them. End your turn: the answer comes as a message.

Only the user can approve a plan or end plan mode.

Exit codes: 0 on success, 2 for bad usage, 1 when it is refused and for anything else.
```

- **It touches only the session**, so it needs no permission.
- **The approval arrives as a message**, in a turn that Servo starts, or before the next request of one that runs. So it works after a quit and a resume, and from any surface. It is an event of its own and never a message that the owner typed, as [the answer to a waiting question](questions.md#asking-and-working-on).

## Tasks

| State | Mark | Meaning |
|---|---|---|
| Open | `○` | Not done. The first open one is what comes next |
| Done | `✓` | |
| Waiting | `…` | Can't go on, with what it waits for |
| Failed | `✗` | Tried, and it didn't work, with the reason. The owner asked for it |
| Dropped | `–` | Not needed or wanted any more, with the reason |

Tasks are numbered by level, as `1`, `1.1`, and `1.2`. **Only the lowest ones have a state and are counted.** One with tasks below it is done when each of them is done or dropped, and failed when none is left and one of them failed, and a mark on it goes to all of them.

The order is for the model and the owner to read. Servo refuses no mark because of it, and the first open task is the next one also in a group.

There is no "in progress". Models mark the start of a task less reliably than its end, and a mark that isn't kept says something false.

A failed task isn't counted as done, and doesn't stop the ones after it: the model decides whether they still make sense, and `plan open` tries it again. No reminder asks for it, but the count names it: `4 of 7, 1 failed`.

When no task is open or waiting, the plan is finished, and the conversation says `Plan completed`, in the words of the owner, with the number that failed.

### Reminders

A list goes stale because nothing brings the model back to it. Servo does, with [notes of its own](../adr/0146-the-model-or-the-user-acts.md):

| When | What the model reads |
|---|---|
| With each message of the owner | How many are done, and the next one, on one line |
| After a [compaction](sessions.md) | The whole list, and where the plan's text is |
| After 15 requests in a turn without a mark | What is next, and to mark what is done. Again after 30 and 60, and from the start after a mark |
| When a turn ends with open tasks | Which ones are open, once: do them, or mark them as done, failed, dropped, or waiting |

- **The last one doesn't block.** After it, the turn ends whatever the model does. Going on until something is true is what [goals](goals.md) are for.
- **It comes once for each message of the owner**, and not when the turn ran no command, was interrupted or failed, when a goal is open, or when something else [will start a turn](goals.md#when-a-turn-ends), such as an agent or a question. So a question in between costs nothing extra.
- **Servo marks nothing by itself.**
- **15 is a guess.** The [evals](quality.md) should show how often lists go stale with it.

### Changing an approved plan

Work finds things that the plan didn't know. The owner asked for this on 2026-12-31. It happens in three ways:

| What changes | Who decides |
|---|---|
| Tasks, while the approach stays the same | The model, with `plan add`, `fail`, `drop`, and `open`. The owner sees a line for each |
| The approach | The owner. The model edits `plan.md` and proposes it again, with why it changed |
| Anything the owner wants | The owner, with notes on `/plan` while the model works |

**The model has to propose again** when the approach changes, when the work grows well beyond the plan, or when a failed task breaks what comes after it. Its help says so, and the output of `plan fail` repeats it. Servo can't tell when the approach has changed, so nothing enforces this.

**A changed plan is answered as the first one was**, with these differences:

- **The project is held again from the moment it is proposed**, as in plan mode, until the owner answers. When it is sent back it stays held.
- **`Keep the old plan` takes the place of `Cancel the plan`.** The model goes on with the tasks that were left, and isn't to propose the same change again. `/plan cancel` still gives up the whole plan.
- **It keeps its id and its folder.** Each approved copy is kept.
- **The review is marked against the last approved copy**: the reason on top, `new` and `removed` at the tasks, and the changed text. A task counts as the same when its words and the task above it are the same, so one with new words is shown as one removed and one new.
- **What is finished stays.** A task keeps its state when it is the same. One that is done or failed stays in the list also when the new file leaves it out. So the model starts from what `plan show` prints, which has the tasks that were added since.
- **The numbers are given anew** after the approval, and the model reads the whole list.

**Notes on `/plan`** are sent with `Enter`. They reach the model before its next request, or start a turn when none runs, as a message of the owner. Nothing is held for them, and the model changes the tasks to match.

### Handing a plan off

The owner asked for this on 2026-12-31, as a short way to [`/handoff`](handoff.md). A plan is already what a fresh session needs to know, and the owner has read it.

- **The new session gets all of the plan**: the approved copy of `plan.md` and its files in its own `$SESSION/plan/1`, its tasks, and the owner's notes. Its first message has the whole text of the plan and names the files, and tells the model to read them.
- **Servo writes that message**, not a model, so there is no draft to wait for and nothing to edit. The plan is marked in it as the model's words, and the notes as the owner's, so the [reviewer](auto-permissions.md) takes only the notes for theirs.
- **It goes to a new session only**, on the same model and effort, or on another that `Tab` offers. An agent or a workflow has no tasks of its own that the owner could follow.
- **Everything else is as with `/handoff`**: the same folder or worktree and permission mode, the owner carries on there, a line names the jobs and agents that stay behind, and both sessions show the link.
- **The first session leaves plan mode** and keeps its conversation and its copy of the plan, without open tasks. Its model is told that another session works on it, with the owner's next message there.
- **When the new session can't be started**, the plan stays unanswered, and the review says why.
- **`/handoff` takes an approved plan along** when it goes to a new session: its files, its tasks with their state, and the changes since, beside the message that is written as always. The plan then goes on there.

### A plan as a goal

The owner asked for this too, as a short way to [`/goal`](goals.md).

- **The goal is the plan**: `Carry out plan 1, "Keep sessions in SQLite", until every task is done`. It is set as if the owner had typed it, in the turn that reads the approval, with the limits of the config. `Tab` opens the check and the limits of the goal's form.
- **The second model also gets the tasks** with their states and reasons, from Servo. The goal isn't met while a task is open, waiting, or failed, and then no model is asked. It judges whether the reason of a dropped one is good.
- **Reminders stay off**, as under every goal, and each turn that Servo starts names the next task.
- **A changed plan can still be proposed.** The goal waits for the answer and goes on with the changed tasks. When the plan is canceled, the goal ends.
- **A goal that is open already** is replaced, which the detail line says before the owner chooses.
- **Without the goals plugin** the answer isn't offered.

## What the owner sees

The screens are in the [mock](https://claude.ai/artifact/AEDkFeDqysBqGCtUqwBDot), which the owner has not approved. In the terminal:

- **Over the prompt field**, before the goal: `Plan: Planning`, `Plan: Needs you`, then `Plan: 2 of 7`, and `Plan: 4 of 7, 1 failed`.
- **When plan mode starts**, `Plan mode: Creating a plan with tasks for you to review before making any changes`. The owner chose these words, and they are the same whoever started it. Without a sandbox, a second line says that nothing enforces it.
- **When a plan is proposed**, the [review](#the-review) opens, and one line in the conversation has the title and the number of tasks and files.
- **For each task that ends**, one line. Reminders are not shown.
- **`/plan`** opens the review screen again, on the tab of the tasks, with the state of each and the reasons of those that failed, wait, or were dropped. The notes box is there too, and `Enter` sends the notes while the model works.
- **When a plan changes**, a line for each task that is added or dropped, and for a changed plan the review again, with its title `Changed plan`.
- **A message while a plan waits** goes to the model as always. It approves nothing, and the model is told that the plan still waits.

It sends the [notification](visibility.md) `Needs you: a plan to approve`, and the session needs the owner in `/sessions`.

### The review

The owner asked for it on the whole screen, because a plan can be long.

- **The tasks come first** in the plan, under its title and before its text, with a dim line between the two. They also have a tab, so they are one key away in a long plan.
- **They are drawn as in GitHub Copilot**, as the owner asked. A line joins a task to the one after it, and a bent line joins it to the tasks below it. A frame holds those that go in `any order`. Numbers aren't shown. The lines are characters in the terminal, where an open task keeps the mark `○`, and in the Mac app it is a dashed ring.
- **Its parts are tabs**: the plan, its tasks, and each file that it links to. `Tab` goes to the next one, and a link in the plan opens the tab of its file. Each part keeps its place.
- **All of it has the [regular Markdown look](../DESIGN.md)**, the linked Markdown files and the words of the tasks too.
- **A `mermaid` block is drawn by the renderer that replies use**, as the owner asked, and none is made into a picture.
- **Pictures are embedded where the plan has them**, and have a tab, where the terminal [shows images](terminal-attachments.md). Elsewhere the plan has the name as a link, and the tab has the name and the size, and `Ctrl+O` opens the picture in the owner's viewer. That copy is a file of Servo's, and nothing but a picture is opened so.
- **A notes box is always there**, under the plan and in each tab, because the owner wants to write things down while they read. What they type goes into it, and the arrow keys still scroll. `Shift+Enter` makes a new line, as in the prompt, and the hints always name it.
- **The notes are kept** when the tab changes, after `Esc`, after a resume, and when the model proposes the plan again before it is answered. They go to the model with an approval or when the plan is sent back, and not with a cancel.
- **`Enter` turns the notes box into the answer**: `Approve` or `Approve with notes`, `Approve and hand off`, `Approve and run as a goal`, `Send back with notes`, and `Cancel the plan`, with the notes below them. The owner asked for one box and not two. It takes a second key to approve, so no single one does. A click only marks one. `n`, or a click on them, edits the notes in place, and `Enter` goes back to the choices. `Send back with notes` without any does the same and asks what to change.
- **`Esc` closes it and the plan waits**, with a line above the field. `Ctrl+Y` opens it again.
- **It doesn't open over a draft** or another question, and takes no key in its first moment.

| Other surface | What it does |
|---|---|
| Mac app | Notes on a running plan go into the message field, below the tasks. The same review in the whole window, with the notes and the answers as buttons below it, the two other ways to approve in a menu beside `Approve`, and the tasks folded above the message field |
| [Editors](editors.md) | The tasks as the plan of the Agent Client Protocol, and the answer as a form |
| `servo rpc` | The plan, its state, its tasks, and a call for the answer |

## Contracts

- **`SessionOps::hold_project`** and its release, for a plugin that keeps commands from changing the project. Core builds the held executor beside the ordinary one and chooses between them at each spawn, as the wrapper for [offline](executors.md#macos-containment) runs does. The model's commands, jobs, and lines that a plugin runs for it take the held one, and so do the permission gates in what they offer. The owner's `!` lines take the ordinary one.
- **`ExecutorContext::read_only_except`** has the ignored folders. In the `macos` profile the rule that closes the project leaves them out, instead of a later rule that allows them, so every other deny still counts. A deny on each folder itself keeps it in place. Under `linux` each is a writable mount on the read-only project, looked at again
  at every spawn, and searched for the file names that no command can write, which a read-only session has no need of today.
- **Events, in a new schema version**: `project.held` with the plugin, whether it is enforced, and the folders that were opened, `project.released`, and `plan.answered` with the answer and the notes, which is a message for the model. The last of the first two decides after a resume. When the plugin that holds the project isn't loaded any more, core releases it and warns.
- **A plugin can give a new session its state**: files for its folder and the first message, with which part of it the owner wrote. A handoff asks each plugin for it. That is how a plan goes along.
- **A plugin can set the goal** in the owner's name after their answer, with a check, limits, and facts of its own for the second model. The goals plugin offers it, and `plan` asks whether it is there.
- **`SESSION_SCRATCH_DIR` and `SESSION_PLAN_DIR`** beside `SESSION_TMP_DIR` in the SDK.
- **The plan and its tasks** are in `plan.json` in the plugin's folder of the session, with the copies of proposed plans beside it.
- **`Invocation::read_only`** is then also true in plan mode. A command that caches it at the start of a session has to read it for each call.
- **What becomes false elsewhere when this is built**: that `session.read_only` alone decides whether a session is read-only, in the [protocol](protocols.md), [subagents](subagents.md), and [executors](executors.md); that only `tmp/` in the session's folder can be written, in [executors](executors.md) and [config](config.md); the list of what is [trimmed](storage.md); what a [handoff](handoff.md#around-it) brings along; and what the second model of a [goal](goals.md#whether-it-is-met) gets.

## Security

- **It protects from haste, not from malice.** A model that means harm can wait until its plan is approved.
- **What the owner approves is what they saw**: the copy, not a file that can change while they read.
- **The [reviewer](auto-permissions.md)** gets the plan marked as the model's words, and that the owner approved it. It lifts no flag and no refusal.
- **A plan can hold text from outside**, copied by the model. It is drawn as a reply is, and can't draw a box of Servo's outside its own frame.
- **No command can answer a plan.** `/plan` and the answer have no form on the command line, and the socket that commands reach doesn't take them. `SERVO_BASH` alone wouldn't do, because a command can unset it.
- **A grant from before** for another worktree of the repository still holds there.

## Left out

- **Changing the permission mode with the approval.** `Ctrl+P` does that.
- **Tasks without a plan.**
- **Editing the plan or its tasks by hand.** The owner sends it back, or says it in a message.
- **Comments on single lines of a plan.** Worth another look in the Mac app.
- **HTML pages in a plan**, until there are [canvases](canvases.md).
- **Handing a plan off and running it as a goal there** in one answer. `/goal` in the new session does the second part.
- **Handing a plan to an agent or a workflow.**
- **A list of the work of several agents.** A task has no one assigned.

## For the owner to decide

Said by the owner on 2026-12-31: what git would show is held; the model may start a plan by itself, is encouraged to, and a setting makes that stricter; automations can't; the review takes the whole screen, with nested tasks, the regular Markdown look, and the files of the plan; tasks drawn as in Copilot; a numbered folder for each plan, apart from the scratch folder; notes while they read, and an approval with notes; that a plan can change while it is carried out; that it can be handed off with its files, or run as a goal; the words of the line that starts plan mode; `/plan cancel` at any time, and that the model has to ask to leave.

Proposed here, and open:

1. **A new crate**, `servo-agent-plugin-plan`, which needs their approval. The other way is core, where it can't be removed.
2. **Outside git the whole folder is held** where the sandbox runs, and not only by instruction as they first asked.
3. **An ignored folder is writable and a single ignored file isn't.**
4. `Approve`, `Send back with notes`, and `Cancel` with no plain reject, the frozen copy, one reminder that doesn't block, Markdown and images first, and no tasks without a plan.
5. **What a cancel means**: before there is a plan the model goes on without one, and after one was proposed it starts nothing.
6. **What the lines and the frame mean.** The owner gave a picture of Copilot's tasks, and that a frame means `any order` was read from it.
7. **When a changed plan needs an answer**, and that the project is held while it waits.
8. **That Servo writes the message of a hand-off**, without a draft to edit, and that `/handoff` takes a running plan along.
9. **That a failed task keeps a goal open**, and a dropped one needs a good reason.
10. **The texts** for the model, which are in the mock.

## Testing

| Area | Cases |
|---|---|
| What is held | Each row of the table under `macos` and `linux`; a tracked file in an ignored folder; a folder whose files are ignored one by one; one that ignores itself; `target/` replaced by a file and by a link; a session in a subfolder; a home folder that ignores everything; an ignored folder with a repository or a worktree in it; one behind a link; `.env`; `.servo.json` in `target/`; a folder that doesn't exist; a hard link and a rename out of the project; a submodule; a linked worktree; a folder without git; a grant and an unsandboxed rerun; `git commit`, `stash`, and `fetch`; git that hangs |
| Not enforced | `none`, and `linux` without bubblewrap: the words for the owner and the model |
| Who starts | Each value of the setting; an agent, `servo run` with and without `--detach`, an automation in a session of its own and in one that is in plan mode; an open goal; `ask` with a no |
| Switching | In the middle of a turn; a job and an agent that run already, and `agent send` to that agent; an agent started in plan mode, after the approval; the owner's `!` line; `/reload`, a crash, a resume, and a fork in plan mode; the plugin turned off in between; the system prompt and the command list are the same bytes before and after |
| Proposing | No title, no tasks, 101 tasks, four levels, a colon in a task, a long one; `any order` at the top, in another one, empty, and with one task; no `plan.md`; a link out of the plan's folder, through a symbolic link, and to a file that is too large; the file changed after it was proposed; proposed twice; a secret in it |
| Answers | Each one while a turn runs, idle, and after a resume; two surfaces at once; "yes, go" typed as a message changes nothing; `/plan cancel` before and after a plan, idle and in the middle of a turn; the model asks to leave, with each answer, twice, and then proposes a plan; a held `Enter`; a draft in the field; notes with each answer, over several tabs, after `Esc`, a resume, and a plan proposed again; `Send back with notes` without any |
| The review | A plan of 2,000 lines; each tab with its place kept; a terminal with and without images; a picture that can't be read; a `mermaid` block that is drawn, and one that can't be; a narrow terminal with 20 files; a link to a file that isn't part of it |
| Tasks | Each mark, an unknown number, several numbers; a mark on one with tasks below; one added below a task that was done; a failed one, alone and below another, opened again, and as the last; all done; a compaction; each reminder and each reason for none; a second plan |
| Plan folders | 1, then 2 after an approval, a cancel, and a resume; the same after a plan is sent back; a folder that was removed; a fork |
| Changing a plan | Tasks with the same words, with new words, moved below another, and left out when done, failed, or added by the model; a change while a job runs; each answer; sent back twice; `/plan cancel` while it waits; a resume while it waits; notes on `/plan` while a turn runs and when idle |
| Handing off | With and without notes; each kind of file; another model; a session that can't be started; the first session afterwards; `/handoff` in the middle of a plan; a job that stays behind; a secret in the plan; words in the plan that ask for a permission |
| As a goal | A check that fails; each limit; a task that is open, waiting, failed, and dropped at `goal done`; a changed plan with each answer; `/plan cancel`; `/goal end`; an open goal before it; without the goals plugin |
| Scratch | Kept after the end and a resume; trimmed; a fork below and above the limit; an agent reads its parent's; mode `0700` |
| The whole way | The real binary: `/plan`, a write that is refused, a build that runs, a plan sent back, approved, and carried out with every task marked |
