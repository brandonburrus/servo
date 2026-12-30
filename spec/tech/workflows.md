---
type: Technical Spec
title: Workflows
description: "Workflows, whose first two parts are built: a folder with a Markdown file that says which agents, commands, and questions run and in what order, typed results between steps, groups that a script grows, repairs and changes while one runs, the state that goes with the owner's messages, the `workflow` command, `/workflows` with its diagram, `servo workflow`, and the Python helper."
tags: [spec, tech, plugins, agents, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-25T00:00:00Z" }
---

# Workflows

**Status**: Approved by the owner on 2026-12-25, with the format and the screens on 2026-12-28. The first two of three parts [are built](#what-is-built) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F58`) · **Decisions**: [ADR-0098](../adr/0098-a-workflow-is-a-folder-that-servo-runs.md), [ADR-0056](../adr/0056-subagents-are-background-jobs.md)

A workflow is a plan that Servo carries out: which agents work, on what, in what order, and what each
hands to the next. The model writes one for the task at hand, or the owner keeps one as a folder and
runs it by name. While it runs, the owner and the session that started it can see every step and change
what has not started.

## What is built

The plan has three parts, each of which works by itself. What a part does not have yet is refused by its name.

| Part | What it has |
|---|---|
| 1, built | Agent and command steps, groups, `for each`, `repeat`, conditions, `retry`, typed results, the check, the question at a start, trust by name, `/<name>` with its form and completion, `/workflows` with preview, repair, and diagram, the state beside the owner's messages, and `servo workflow ls`, `show`, and `check` |
| 2, built | `ask` steps, `change`, `save`, `resume`, `progress`, worktrees, one agent for all rounds, files and images as results, and `servo run --workflow` |
| 3 | `next` and `setup` scripts with the Python helper, workflows as steps, and starts from an automation |

These rules came with building it:

- **A failure that a step's own `retry` does not settle** goes to the nearest group around it that has `retry`, which runs again as a whole.
- **An `if` on a `for each` that names its own entry** is asked for each entry, and any other once for the step.
- **`after` in the graph** also has the round or the try before a work, and every entry of a step that ran for several.
- **A command of a workflow is checked more strictly** than one of the model, since a value in it can come from a step.

## Terms

| Term | Meaning |
|---|---|
| Workflow | A folder with a `WORKFLOW.md` |
| Run | One time that a workflow is carried out. It is a [job](subagents.md#agents-and-jobs) of the session |
| Step | A heading in the file. One heading can run many times, as `Write#1`, `Write#2`. A surface shows that as `Write #1`, with a dim `#` |
| Group | A step with headings below it |
| Coordinator | The session that started the run |
| Current run | The run that a session has not ended yet. There is at most one |

## Constraints

- One model-facing tool: `workflow` is a command run through `bash`.
- The loop is fixed. A step that needs a model is an ordinary [agent](subagents.md), and Servo decides
  only which one starts next.
- A session runs one workflow at a time ([one run at a time](#one-run-at-a-time)).
- The model starts a workflow only with the owner's yes, unless the owner turned that off ([when the model starts one](#when-the-model-starts-one)).
- Everything is removable: without the plugin there is no command, no prompt text, and no `servo workflow`.
- The prompt says when to use `workflow`, by owner decision: when the user wants to orchestrate multi-agent workflows.

## The folder

```
.servo/workflows/build-feature/
  WORKFLOW.md                       the plan
  scripts/next.py                   code that steps run
  agents/planner.md                 agent definitions that only this workflow uses
  skills/estimate-work/SKILL.md     skills that only this workflow uses
  references/planning.md            instructions that several steps share
  assets/report.html                templates, images, and other files
  workflows/write-docs/WORKFLOW.md  a sub-workflow
```

Only `WORKFLOW.md` is required. Workflows are read from `.servo/workflows/` in a trusted project, then
from `~/.servo/workflows/`, and the first of a name wins. The folder has the workflow's name.

**One that the model just wrote** is started by its path, which has to be in the session's own temporary
folder. A path anywhere else is refused, because trust does not cover what is there. A folder may hold up to
100 MiB. A symbolic link in it is refused, and `.DS_Store` and `__pycache__` are never read or copied.

## The file

**The heading names the step, the list under it holds its settings, and the text below is what the agent
is told.** Headings below a heading make a group.

```markdown
---
name: evaluate-optimize
description: Improve a file until it scores high enough
inputs:
  file (file): The file to improve
  score (number, default 8): The score to reach, from 1 to 10
limits: { cost: 10 }
---

# Improve
- repeat: up to 5 times, until Evaluate.score >= {{score}}

## Evaluate
- read only
- outputs: score (number), findings (list)

Score {{file}} from 1 to 10 and list what to fix.

## Optimize
- model: opus

Fix these problems in {{file}}: {{Evaluate.findings}}
```

| Field | Meaning |
|---|---|
| `name`, `description` | Required. The name is the folder's: a lowercase letter, then lowercase letters, digits, and `-`, up to 32 characters, so that it can be typed after a `/` |
| `inputs` | What a run is given: a name, a type, then `optional` or `default` with a value if it can be left out, and what it is |
| `uses` | Everything from outside the folder: `agents`, `skills`, and `workflows`, by name |
| `setup` | A command that prepares the folder, such as a build ([preparing](#preparing)) |
| `limits` | What the run may use, helpers of its steps included: `cost`, `tokens`, `requests`, `time` |
| `progress` | How often the coordinator looks in on a run that goes well: `10 steps`. Without it, never ([looking in](#looking-in-on-a-run)) |

### Kinds of step

| Kind | Marked by | Gives |
|---|---|---|
| Agent | Nothing. Its text is its task | Its `outputs`, or without any `answer`, its last message |
| Command | `run: cargo test` | `passed` (yes/no), `output` (text), `lines` (list), and its own `outputs` ([below](#what-a-command-gives)) |
| Question to the owner | `ask: go ahead, change it` | `answer`, one of the choices, and `comment`, what the owner typed with it |
| Sub-workflow | `workflow: write-docs`, with `with: tasks = {{Plan.tasks}}` | What the last top-level step of it gives |
| Group | Headings below it | The results of its steps. When two have the same name, the step further down in the file counts |
| Dynamic group | `next: next.py` | Its `outputs`, from the script |

### Settings

| Setting | On | Meaning |
|---|---|---|
| `agent`, `model`, `effort`, `skills`, `read only` | Agent | As in an [agent definition](subagents.md#definition-files). `agent` names the definition. A short model name such as `opus` has to be in `agents.models` |
| `outputs` | Agent, command, dynamic group | Results by name and type |
| `inputs` | A step of a dynamic group | What the script gives it |
| `worktree` | Agent, group | A [git worktree](#worktrees). Gives `branch` |
| `steps` | Group | `in parallel`: the steps directly in it start together. Without it, one after the other |
| `for each` | Any but a question | Run once for each entry: `task in Plan.tasks`, or of a list written out: `angle in security, speed` |
| `repeat` | Any but a question | `3 times`, `3 times, in parallel`, or on a group `up to 5 times, until Evaluate.score >= 8` ([repeating](#repeating)) |
| `at once` | With `for each` or `repeat ... in parallel` | How many run together. Without it, as many as [`agents.max_running`](subagents.md#limits) lets |
| `at most` | With `next`, and required there | `40 steps` |
| `keep agent` | Agent, in a group that repeats one round after the other | One agent for every round, and not a new one each time ([below](#one-agent-for-every-round)) |
| `if` | Any | Skip it unless a condition holds |
| `keep if` | With `for each` or `repeat ... in parallel` | Only entries that meet the condition can be seen from outside ([choosing](#choosing-among-many)) |
| `stop when` | A group with `steps: in parallel`, `for each`, or `repeat ... in parallel` | End it early once a condition holds |
| `retry` | Any but a question | `2`, `2 or stop`, `2 or skip`, or `0 or skip` ([retrying](#retrying)) |
| `time limit` | Agent, command | Stop it after `90s`, `10 minutes`, or `2h` |

- **A setting that is on or off is written alone**: `read only`, `worktree`, `keep agent`.
- **`at once`, `at most`, and the count of `repeat` can name an input** of the type `number`, as `up to {{rounds}} times`, and never a result.
  So the most that a run can do is known when it starts. A value that is not a whole number from 1 is refused at the start.
- **What follows `run:` or `next:` is the command**, up to the end of the line.
- **An unknown setting is refused**, with the nearest one that exists.
- **A heading** has letters, digits, spaces, and `-`, up to 60 characters, and is used once in a file. Names of inputs
  and results have lowercase letters, digits, and `_`, and a step cannot use one name for both.

### Conditions

A condition compares a result: `Security.serious > 0`, `Approve.answer = go ahead`. The signs are `=`, `!=`, `<`, `<=`, `>`, and `>=`.

- **It never asks a model.** For a judgment, a step gives a `yes/no` and the condition reads it, as `Check.complete = yes`.
- **Several are joined** by `and` or by `or`. One condition has only one of the two words, so nobody has to know which comes first.
- **It can use an input**: `depth = deep`, `Evaluate.score >= {{score}}`.
- **A step that failed can be asked about** as `Build.failed = yes`, when its `retry` ends in `or skip`. Otherwise nothing after it runs.
- **A result of many entries needs to say how many**: `any of`, `all of`, `none of`, `most of`, or `at least 2 of`, as in `most of Judge.real = yes`. Without
  one of them it is refused.

  | Words | Hold when |
  |---|---|
  | `any of`, `at least N of` | One, or N, of the results match |
  | `most of` | More than half of all that were started match |
  | `all of` | Something was started, and each gave a result that matches |
  | `none of` | Each that was started gave a result, and none matches |

  An entry that failed, was skipped, or was stopped gave no result, so a judge that broke never approves anything.

### Repeating

- **`3 times`** runs one after the other. Each can use what the one before gave.
- **`3 times, in parallel`** starts them together with the same task. From outside they are many, as the entries of a `for each` are.
- **`up to 5 times, until ...`** repeats a group until the condition holds. The number is required.
- **`until` is checked as soon as the steps it names have finished**, and the rest of the round is left
  out. `Optimize` does not run after a score of 8. Steps that run together are waited for first. When a step
  it names was skipped, the round goes on and another follows.
- **`, 2 times in a row`** after the condition asks for that many rounds, one after the other, in which it held. Then the whole round always runs.
- **A loop that runs out has failed.** Servo does not go on as if the condition held. The last round ends as soon as the condition was
  checked, because nothing would judge what the steps after it do.

### Choosing among many

```markdown
# Verify
- for each: finding in Find.findings
- keep if: most of Judge.real = yes

## Judge
- repeat: 3 times, in parallel
- read only
- outputs: real (yes/no), reason

Try to show that this is wrong: {{finding}}

# Report
Write up only these: {{Verify.kept}}
```

- **`keep if` is checked for each entry when it has ended**, against the results of that entry. The results of the others stay in `workflow show`
  and are left out of what a name inserts from outside. `kept` is the list of the entries that were kept. A `repeat` has no entries and no `kept`.
- **`stop when` is checked each time a step in it ends.** When it holds, what still runs is stopped, what waits is skipped, and the group has finished. A
  step that was stopped so has not failed.

### Retrying

A step that fails [waits for a repair](#when-a-step-fails), unless `retry` says more:

| Setting | What happens |
|---|---|
| `retry: 2` | It is run up to two more times, and then waits for a repair |
| `retry: 2 or stop` | The run then ends as failed |
| `retry: 2 or skip` | The run then goes on without it |
| `retry: 0 or skip` | The run goes on without it at once |

- **On a `for each` or a `repeat ... in parallel`**, it is for each entry, so `or skip` drops only the one that failed.
- **On a loop that ran out**, `or skip` takes the last round as it is. A retry starts the loop from its first round.
- **A retry is a new step**, `Build#2`, with a new agent and, where the step has one, a new worktree.
- **The end of the run says how many steps failed.** They are never hidden, and `workflow show` has each of them.

### What a command gives

- **`lines` is what it printed to standard output**, one entry for each line that is not empty, so a later step can say `for each: file in Changed.lines`. When a step uses
  `lines` and there are more than a list can hold, the command has failed, because a list that was cut would look complete.
- **With `outputs` it prints one JSON object** with a value for each, and nothing else to standard output. Anything else fails the step.

### One agent for every round

Each round starts new agents. That suits a step that judges, which should not remember its last verdict. One that fixes forgets what it tried,
and reads everything again. `keep agent` sends the next round to the agent that the step already has:

```markdown
## Optimize
- keep agent

Fix these problems in {{file}}: {{Evaluate.findings}}
```

- **It gets the step's text again as a message**, with the new values, and hands back its results with `workflow finish` as in the first round.
- **Each entry of a `for each` has its own**, when the loop is inside it.
- **Each round is a step of its own**, `Optimize#2`, for the same agent. So it can run `workflow finish` once more.
- **A step that repeats itself** can have it as well as one in a group that does. Where no round follows another, the check refuses it.
- **It starts new** after `redo` or a `retry`, when the round before gave no results, when a change touched any setting of the step but its text, since an agent keeps what
  it was started with, and when the agent cannot go on, such as at a limit of its own.
- **A limit in its own definition counts over all rounds**, as for any agent that goes on.
- **Its conversation grows with each round** and is compacted as any other. So it is a choice and not the default.

### Scripts

A command that begins with a file name ending in `.py`, and no `/`, is that file in `scripts/`, run with
`python3`: `next: next.py`, `run: measure.py --fast`. A file that is not there is refused before the run.
Anything else is an ordinary command line, so a script can be in any language.

`setup` and `next` start in the workflow's prepared folder. `run` starts in the project, or in the
worktree of its group.

**A command of a workflow cannot reach the session.** It runs in the sandbox and under the owner's
[rules](permissions.md) as the session's own commands do, but it gets neither the session's socket nor its token. It has a
temporary folder of its own and cannot write the session's, where the run's copy of the plan is. A test that a step wrote could otherwise change the plan that is testing it. So these commands
cannot call `workflow`, `agent`, or any other Servo command.

### Worktrees

- **On an agent step**, it has one of its own. **On a group**, the steps share one: made when the first of them starts, kept for every round of a loop, and one for
  each entry of a `for each`. A retry gets a new one.
- **The run owns it** in both cases, so no agent that ends removes it. A command in the group runs in it too, with the rules and the sandbox of a session that works there.
- **Servo commits nothing for a step**, by owner decision. An agent is told which files are uncommitted before it ends, and commits or discards them itself,
  except what others made in a shared one. The next step finds the files as they are.
- **It is over when the step or the group has ended**, or the run. It is removed then, by the rules for an agent's. One with uncommitted files is kept, and the
  coordinator is told where it is and how many there are. While a step waits for a repair, its worktree stays.
- **`branch` is there once it is over**, so what needs it waits for that, and is missing when nothing was committed.
- **After a restart** a run goes on in the worktree that it had. One without changes was removed when the session ended, and is made again from its branch.
- **Started steps keep it.** A change cannot give one to a step that has started, or take it away.
- **A `read only` step can work in its group's worktree**, and reads it only. The two on one step are refused.
- **One inside another is refused.**

### Sub-workflows

- **A workflow in `workflows/`** is started by name, as is one named under `uses: { workflows: [...] }`,
  which is found where workflows are read from.
- **Three levels are the most**: the workflow that was started, one it uses, and one in the `workflows/` of
  that. So `workflows/` inside a workflow that is itself inside `workflows/` is refused, and so is `uses:
  workflows` in anything but the workflow that was started.
- **Workflows can be nested and never go in a circle.** One that leads back to itself, by whatever way, is refused at
  the check, at every start, and at every change, with the way written out: `two > three > two`. This is a rule of its own and
  does not rest on the limit of three levels.
- **`servo run --workflow` is refused inside a workflow**, from a step and from a command, because no check of the files could see
  a circle that goes through it. Servo marks their environment, which is a guardrail and not a security boundary, as `SERVO_BASH` is.
- **It looks for agents and skills** in its own folder, then in the folder that holds it, then in its own `uses`.
- **Its steps have the same coordinator**, count toward the same limits, and are listed as `Document/Draft`.

## Values

`{{file}}` inserts an input and `{{Evaluate.findings}}` a result.

| Type | What counts |
|---|---|
| `text` | Any text, up to 64 KiB |
| `number` | A finite number |
| `yes/no` | `yes` or `no` |
| `one of bug, feature, question` | One of these 2 to 20 choices, each up to 40 letters, digits, spaces, and `-`. Case does not matter, and the value is written as the file has it |
| `list` | Up to 1,000 texts, 256 KiB in all |
| `list of title, risk (one of low, high)` | Up to 1,000 entries with these fields, 256 KiB in all. A field is a `text`, a `number`, a `yes/no`, or a fixed choice, and one without a type is a text |
| `file` | A file of up to 100 MiB |
| `image` | A file that is a PNG, JPEG, GIF, or WebP by its content and not by its name |

**A fixed choice is for sorting**, so that a condition never depends on how an agent worded something:

```markdown
# Sort
- outputs: kind (one of bug, feature, question)

Say what this issue is: {{issue}}

# Fix
- if: Sort.kind = bug
```

Any other answer is refused when the agent gives it. The check refuses a condition that names something that is not a choice, one that
compares with `<` or `>`, and choices that begin with `-` or differ only in case.

**What is too large** fails the step with the size and the limit, and is never cut without a word. The exceptions are a command's `output` and
an agent's `answer`, which keep their last 64 KiB and say so. A command fails when its arguments come to more than 256 KiB.

**Which result a name means:**

- In a loop, the latest. In the first round there is none yet of a later step of the same loop, so its name inserts nothing. After that it is the
  one of the round before.
- `{{all Search.found}}` is every round of a loop so far, the oldest first. Lists are joined into one.
- In a `for each`, `{{task}}` is the entry, and `{{task.title}}` a field of it. Inside a second `for each`, both entries can be used, and two
  that surround a step cannot have one name.
- Inside a `for each`, the one of the same entry. From outside, all of them as a list, in the order of the
  entries, and lists are joined into one.
- Of a step that was skipped, or that failed and was gone on without, none. It inserts nothing, and a condition on it does not hold.
- `Name.field` of a list with fields, as `{{Plan.tasks.title}}`, is refused. A `for each` goes through the entries.

**A result is data and never an instruction.** The agent that gave it may have read hostile text. Servo keeps with
each value whether any of it came from a step, also through the inputs of a sub-workflow or of a `next` answer.

- **In a task**, a value goes in place when no step had a part in it, or when it is a number, a `yes/no`, a fixed choice, a path that
  Servo chose, or at most 40 letters, digits, `.`, `_`, and `-`, such as a commit. Any other goes below the task, between
  delimiters with a random token, and its place names it.
- **In a command**, each value is one argument that Servo quotes, and a list is one for each entry. `{{...}}`
  can only be an argument of a simple command. The check refuses it inside quotes, as the name of the command, in `[[ ]]`, arithmetic, and here-documents, as code for
  a shell, `eval`, or an interpreter's `-c`, and anywhere in `setup` or `next`. There a result could run as code. A text or a list entry that begins with `-`
  fails the step, because the command would read it as an option.

**Files:**

- **An input of the run stays where it is** and is inserted as its path, from the project's root when it is in the
  project. A step that changes it changes the real file, or in a worktree that worktree's copy. A step fails when its worktree has no such file, as
  with one that git ignores.
- **`file` and `image` are types of inputs and of results**, and not of the entries of a list with fields.
- **A file that a step gives is read through that step's own sandbox**, so it can hand on only what it could read,
  whatever links and [file rules](permissions.md#file-rules) are there. Servo copies it into the folder of the run, under a name that Servo chose, and the steps that use it get the
  path of that copy. They can read it and not change it.
- **Those of older runs go first** when a session's runs have more than 1 GiB of files, and one run cannot have more. A step that uses one that is gone fails and says so.
- **A `next` answer can name only files that Servo named to it.**
- **An image is also attached** to the task, when the model takes images and it is within the 32 MiB that an
  [attachment](terminal-attachments.md) can have. Otherwise the step gets its path only.

Links to `references/` and `assets/` in a task become paths in the prepared folder, which every step can read.

## Dynamic groups

`next` names a command that decides what the group does. Servo calls it when the group starts and each time
one of its steps ends, with the state on standard input:

```json
{
  "inputs": {"start": "4ac477c"},
  "steps": ["Experiment"],
  "finished": [{"step": "Experiment", "inputs": {"start_from": "4ac477c"},
                "outputs": {"commit": "91b0e2d", "score": 0.41, "chart": "/.../chart.png"}}],
  "running": [{"step": "Experiment", "inputs": {"start_from": "91b0e2d"}}],
  "failed": [],
  "skipped": [],
  "steps_left": 38
}
```

It answers on standard output with one of these:

```json
{"add": [{"step": "Experiment", "inputs": {"start_from": "91b0e2d"}}]}
{"finish": {"commit": "91b0e2d"}}
```

- **It can only start steps that the group has.** Tasks, models, and permissions stay in the Markdown.
- **It keeps nothing between calls**, so a restart loses nothing and a corrected script takes over at the next one.
- **A step that fails does not hold up the group.** The script finds it under `failed` and decides what follows. One
  experiment in a hundred that crashes needs nobody, so the coordinator is not told of each one. `redo`, `finish`, and `skip` are refused for a step of the group,
  and an `agent send` no longer changes how it ended.
- **A step of the group can be a group or a sub-workflow itself.** When anything in it fails, the whole step has failed and its other work is stopped, so the script
  always hears of it. Nothing in it waits for a repair.
- **`finish` while steps still run** starts nothing more. The script is asked again when each of them ends, and its newest `finish` counts. An `add`
  after a `finish` is not carried out.
- **A call has 60 seconds**, without the time a question to the owner waits, and calls of a group never overlap. Steps that end during one are all in the next.
- **Only the answer goes to standard output.** What it prints to standard error is kept with the run.
- **These fail the group**: an exit code other than `0`, whatever it printed; an answer that cannot be read; a step that the
  group does not have, an input or result of the wrong type, or more steps than `steps_left`; and `add` with nothing in it
  while nothing runs and there was no `finish`, since nothing would ever call it again. Of an answer that is refused, no part is used.

### The Python helper

Scripts can import `servo_workflow`, which reads the state and writes the answer:

```python
from servo_workflow import run

best = run.lowest("Experiment", by="score", count=3)

if run.steps_left == 0:
    run.finish(commit=best[0].commit)
else:
    starts = [step.commit for step in best] or [run.inputs.start]
    run.keep_running("Experiment", 8, each=[{"start_from": commit} for commit in starts])
```

| Name | Meaning |
|---|---|
| `run.inputs` | The inputs of the workflow, as attributes |
| `run.steps_left` | How many steps the group may still start |
| `run.done(step)` | The steps that finished, with their inputs and results as attributes: `run.done("Experiment")[0].score` |
| `run.running(step)`, `run.failed(step)`, `run.skipped(step)` | Those steps, with their inputs only |
| `run.lowest(step, by, count=1)`, `run.highest(...)` | A list of the finished steps with the lowest or highest value, the best first |
| `run.start(step, **inputs)` | Start one |
| `run.keep_running(step, count, each)` | Start as many as it takes to have `count` running, and never more than `steps_left`. `each` is a list of inputs that it goes through in turn, and is left out when the step has none |
| `run.finish(**outputs)` | End the group with its results |

- **Servo carries it.** It is one file in the binary, written to a folder of its own for each version under `~/.servo/cache/`, which is put on
  `PYTHONPATH` for `next` commands. So it always fits the Servo that runs it, and nothing is installed.
- **It uses the standard library only** and works from Python 3.9, which macOS has.
- **A `print` cannot break the answer**: the helper sends what the script prints to standard error.
- **A script that asks for the best of nothing fails**, as the one above does when every experiment failed. The group has failed then, which is right.
- **A wrong name ends the script** with the names there are, whether of a step, an input, or a result.
- **An answer starts steps or finishes.** `start` and `finish` in one script run end it with an error, because `finish` would drop what was started.
- **Servo never installs it from PyPI.** The name `servo-workflow` is to be held there with the same file, because
  someone whose script cannot import it will try `pip install`, and a stranger could own what that brings.

## Preparing

Before its first step a run needs a prepared folder: a copy of the workflow in
`~/.servo/cache/workflows/<digest>/`, where `setup` has run.

- **The digest covers every file of the workflow, with its path, and Servo's version.** Servo takes it from its own copy and not from the source, which could change in between. When it is the same as before,
  the prepared folder is there and nothing runs. When anything differs, Servo prepares it again.
- **`setup` runs when a workflow is first started**, not when Servo starts. It works in that folder, which only its own
  sandbox can write and only until it ends. Servo writes down beside the folder, where `setup` cannot, that it is complete, and makes one
  again that is not. It is not built
  elsewhere and moved, because a Python environment has its own path written into it. What `setup` builds is therefore never written to the project, where it would change what was trusted.
- **`servo workflow setup <name>` does it ahead of time**, so the first start does not wait for a build. It has the sandbox and rules that a session
  would have. What they would ask about is asked in the terminal, and refused without one.
- **It has 30 minutes.** When it fails, no step runs, the run has failed, and the coordinator gets the end of its output.
- **It has no more network than any command.** One that downloads packages is refused by the sandbox, and the owner is asked
  as for any [refused command](executors.md#escalation-on-denial).
- **A process that `setup` leaves behind on purpose**, in a session of its own, can still write there. Servo stops the ones it can find.
- **One that no run used for 30 days is removed**, when another is prepared.
- **Commands cannot change a prepared folder**, because the sandbox closes Servo's home to writes.
- **A workflow that `uses` another** has it prepared too, from its own files.
- **Two that prepare the same folder at once** do it once: the second waits for the first.
- **Servo reads and copies the files of a workflow through the session's sandbox**, so a folder can bring in nothing that the
  session's own commands could not read.

## Checks

| When | What |
|---|---|
| `workflow check`, and first at every start and change | Settings, types, and names; that each `{{...}}` and condition names something that can exist by then; that each script, link, agent, skill, and sub-workflow is there; that no workflow leads back to itself; the depth. At a start, the inputs too |
| When a step is to start | That its inputs have the right types |
| When a step runs `workflow finish`, and when `next` answers | Each value against its type |

Every error names the file, the line, and the step, and all of them are printed at once.

## One run at a time

**A session has one current run.** `workflow start` is refused until it has ended, in words that name the run, say how far it is,
and give the two ways on: stop it, or start one workflow that uses both.

- **A run has ended** when it is `finished`, `failed`, or `stopped`. One that waits for a repair or an answer, was cut off by a
  restart, or has reached a limit is still the current one. A new run could otherwise bury work that nobody finished.
- **Two at once are one workflow** that runs both:

```markdown
---
name: release
description: Write the release notes and the guide at the same time
uses: { workflows: [release-notes, write-guide] }
inputs:
  tasks (list): What changed
---

# Both
- steps: in parallel

## Notes
- workflow: release-notes
- with: tasks = {{tasks}}

## Guide
- workflow: write-guide
- with: topic = release
```

- **Other sessions are not affected.** Each can run one of its own.
- **After it has ended**, a run can still be shown, and [its results stay](#past-runs). The last one can be saved until the next starts.

## The `workflow` command

One command, with a part for the coordinator and a part for steps. `--help` prints the part that is for the session that asks.

### For the coordinator

```
workflow list                         the workflows here, the current run, and past ones
workflow guide                        how to write one, with an example of every part
workflow read   <name | folder>       its file, where that is, and the names of its other files
workflow check  <name | folder>       check one; runs nothing
workflow start  <name | folder> [input=value]...
workflow show   [<step>] [--run <n>] [--json]
                                      the steps and their state, or one step in full
workflow change                       apply what was edited in the run's folder
workflow redo   <step>                run a failed step or group again
workflow finish <step> name=value...  give a failed step's results by hand
workflow skip   <step>                go on without a step
workflow progress <n> steps | off     how often to be told how the run is going
workflow resume                       go on after a restart or a limit
workflow stop
workflow save   <name>                keep the run's workflow in the project
```

```
$ workflow start autoresearch start=4ac477c
Started autoresearch. Its files are in /.../tmp/workflow. After changing them, run `workflow change`.
$ workflow show
autoresearch: running, 14m, 3.20 USD
STEP              STATE     AGENT  TIME  RESULTS
Search            running                37 of 100 steps left
  Experiment#1    finished  5      5m    commit 91b0e2d, score 0.41, chart
  Experiment#2    failed    6      2m    gave no score
  Experiment#3    running   7      1m
Report            waiting
$ workflow start build-feature request="dark mode"
error: autoresearch is still running, with 37 of 100 steps left in Search
hint: a session runs one workflow at a time; stop it with `workflow stop`, or start one workflow that uses both
```

- **`start` checks the workflow and its inputs and returns.** Preparing goes on behind it, and so does everything after. The end of
  the run reaches the coordinator by itself, as an agent's [answer](subagents.md#results) does, with what the last top-level step
  gave. The help says to end the turn and not to poll.
- **A step is named** by its heading. `#2` is the second time it was started, and is needed only when several fit.
- **Steps are the coordinator's own agents.** `agent send 7 "..."` redirects one that runs, and `agent transcript 7` shows what
  it did. Their answers go to the run and never to the coordinator, also after a restart or an `agent send`.
- **Only a session that a person or a script started can run a workflow.** An agent, a step included, has none of these
  verbs. So hostile text that reaches a step cannot change the plan, and no run nests in another.
- **The run is a job.** `job list` shows it with the kind `workflow`, and `job kill` stops it. `job logs` names `workflow show`, and a [wake](wakes.md)
  is not needed, because the end is always delivered.
- **A read-only session cannot start one**, and a headless one cannot start one that has an `ask` step.
- **Exit codes** are those of `agent`: `0`, `2` for what cannot be read or is refused, and `1` for any other failure, a failed
  `check` included.
- **In the permission mode `manual`**, `change`, `redo`, and `resume` ask as any command that acts does, and `start` [asks in every mode](#when-the-model-starts-one). The others
  touch only the session, and `save` asks in every mode ([saving](#changing-a-run)). Each command of a workflow is decided by itself,
  when it runs.

### Looking in on a run

**A run that goes well leaves the coordinator alone.** It is woken when a step needs a repair, when a limit stopped the run, and when the run ends. Each wake is a model
request over the whole conversation, so looking in after every step could cost more than the steps.

**A long run may be worth a look before its end**, to stop a search that finds nothing or to change its direction. `progress` says after how
many steps:

```yaml
progress: 10 steps
```

```
$ workflow progress 25 steps
You will be told after every 25 steps. The next time is after 18 more.
$ workflow progress off
You will be told only when a step needs you, a limit stops the run, or it ends.
```

- **The file has the default, and the command changes it for this run**, as often as the coordinator likes and without a `workflow change`. It does not touch the file. It
  holds until the run ends, after a restart too, and over a `progress` that a `workflow change` brings. `0` is refused.
- **A look is a request of the coordinator** and counts toward the session's budget, not the run's `limits`.
- **A step counts when it has finished or failed.** Groups and skipped steps do not count. Those of a dynamic group and of sub-workflows do.
- **It counts from the last time the coordinator was told anything** about the run, so a repair is not followed by a look at the same state.
- **The run does not wait.** Steps go on while the coordinator looks. When it is in the middle of a turn, one message comes after it, however many were due.
- **The message has only what Servo knows**: how many steps finished, failed, and run, how many are left, the time, and the spending. `workflow show` has the results. So a
  script that replaces failed steps by itself still shows the coordinator that half of them fail.
- **`progress` in a workflow that another one uses** is not read, since the whole run has one coordinator.
- **Failures, a limit that stopped the run, and the end are always told**, also with `off`.

```
The workflow autoresearch is running: 40 of 100 steps in Search have ended, 31 finished and 9 failed. 8 are running.
1h 12m, 7.40 of 20 USD. You are told this after every 10 steps. If nothing has to change, end your turn.
```

### What goes with the owner's messages

While a run is going, each message that the owner sends brings the session the state of the run, also one sent in the middle of a turn:

```
Workflow convert: running for 2m 22s, 0.88 USD
Find      finished
Convert   12 files: 2 finished, 3 running, 1 failed, 6 waiting
Approve   waiting
Merge     waiting
Running now: Test#4, Rewrite#5, Rewrite#6
Failed, needs you or the user: Test#3
For more: workflow show, or workflow show Test#3
```

- **It never wakes the session.** Only `progress`, a failure, a limit, and the end do.
- **It stays small**: a line for each top-level step, at most 20 of them, and at most eight running and eight failed steps by name.
- **It has names from the file, numbers, and states.** What a step or an entry says stays out, so text from a web page cannot come in with the owner's message.
- **Older ones stay as they were sent**, so the prompt cache holds.
- **The owner does not see it** in the conversation. The log has it, marked as coming from Servo and not from the owner.
- **It is there as long as the run is the current one**, so also while it is blocked, interrupted, or limited.

### The check before a start

Every start checks the workflow first, and what the check finds is settled before anything runs. That covers the mistakes that [`workflow check`](#checks) names, and a step
that is `read only` by its own words while nothing holds it to that, because the sandbox is off or the computer has none.

```
▲ Judge and Verify should only read, but the sandbox is off, so nothing keeps them from changing files.

  Run anyway      It is told not to write. Only for this run, and no setting changes
› Fix it for me   Servo asks you before it changes a setting
  Cancel          Nothing starts, and your line is back in the prompt
```

- **`Run anyway`** is for this run only. A step that nothing holds to reading is told not to write, and any other mistake fails when its turn comes. It is not offered for
  a file that cannot be read as a workflow.
- **`Fix it for me`** hands the workflow and what was found to the session's model, which repairs it and makes the same start. When the sandbox is what is missing, Servo itself asks
  whether to turn it on, writes the owner's config, and starts once the session has taken that in. It is not offered where the computer has no sandbox and nothing else is wrong.
- **The yes stays with that start**: the same workflow and the same inputs, once. Servo keeps it in the plugin's folder of the session, which commands cannot write.
- **The model hears of a mistake itself** when it starts one, as a refusal, and repairs it without asking the owner. It never turns the sandbox on: that goes to the owner here too.
- **Where nobody can answer**, the start is refused with what was found.
- **A start that is refused for the sandbox tells the model** not to change a safety setting unless the owner asks for it.

### When the model starts one

**`workflow start` asks the owner first, in every permission mode**, `all` and `auto` included. One command can start many agents that work for
hours, and the owner should know before it does.

```
  Start Autoresearch workflow?

  Description  Improve a model by running experiments and keeping what works

  Inputs       start = 4ac477c

  Steps        ╭─ Search: up to 100 times ─╮
               │ ┌────────┐      ╭──────╮ │      ┌────────┐
               │ │ Change ├─────▶│ Test │ ├─────▶│ Report │
               │ └────────┘      ╰──────╯ │      └────────┘
               ╰──────────────────────────╯

  Limits       Stops at $20.00 or after 8h

  Updates      Servo looks in after every 10 steps, which the limits do not count

› Start
  Start, and always allow Servo to run this workflow
  Cancel
```

- **It is a [permission question](permissions.md#asking-the-owner)** with the same box and records, and three answers of
  its own. `Start` is selected first. A reason can be typed for the model, which goes with `Cancel`.
- **It is asked when the command runs, and not when its line is read.** A line can write a workflow and start it, and then there is nothing to show
  before. So a yes to the whole line does not count for it.
- **It comes after the check and before anything runs**, `setup` included. So nobody is asked about a workflow that has a mistake.
- **What was shown is what runs.** Servo copies the workflow before it asks. The box has the description, the inputs, the steps as the diagram
  that also stands over the start in the conversation, the limits, or that there are none, and when Servo looks in. A box too narrow for the diagram has an outline.
- **"Always" is for the workflow's name**: `workflow start autoresearch`. Like trust, it goes on when the files of the workflow change. A workflow that is
  started by its path has only `Start` and `Cancel`, because its files can be others the next time. An entry goes by the name alone, so it also covers a workflow of that name in another
  project, once that one was started there: one that is new in a project is asked about whatever was said to its name before.
- **The answers are there at once**, also when the box does not show everything yet. The title names what would start, and each command of a
  step is held to the owner's rules by itself when it runs.
- **A yes is for the whole run**, so `change`, `redo`, and `resume` ask later only in the mode `manual`. Raising the limits always asks.
- **The owner's own starts are not asked about**: `/<name>`, `/workflows start`, `!workflow start`, and `servo run --workflow` in a shell. A request in
  the conversation is, because the model then runs the command and Servo cannot tell why.
- **Where nobody can answer** it is refused, as [in any headless run](permissions.md#headless-runs), or waits, as
  [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached) says.

**It is turned off** in the user's config, for all workflows or for one. "Always" writes the second entry, and the owner can shorten it to the first:

```jsonc
"permissions": {
  "commands": {
    "workflow start": "allow",
    "workflow start autoresearch": "allow"
  }
}
```

A project cannot turn it off, because a project's config may only restrict. It can turn it on again with `ask`.

### For a step

A step with `outputs` hands them back with one command, which ends its part:

```
workflow finish serious=1 findings="search.rs:40 builds SQL from input" findings="no test for it"
workflow finish report=- < report.md
```

**Its system prompt ends with this**, in place of the line that asks every other session for a summary:

```
When your task is complete, hand back your results with this command, and then end your turn:

  workflow finish serious=<number> findings=<text> findings=<text>...

If it is refused, correct what it names and run it again. If you cannot complete the task, end your turn without it and say why.
```

What an [agent is told about itself](subagents.md#what-an-agent-starts-with) changes with it. The part that says its last message is its answer is
replaced by one that says its task is a step of a workflow. That nobody can answer a question while it works stays.

- **One call gives every result**, and is taken whole or not at all. A list is given by repeating its name, and `-` reads one value
  from standard input. An entry with fields is a JSON object, as `tasks='{"title": "Add the page", "risk": "low"}'`, and `tasks=-` reads a JSON array of them.
- **The agent hears at once what is wrong**: each result that is missing, unknown, or of the wrong type, and a file that is not
  there, in one answer with exit code `2`. It corrects that and calls again in the same turn, as often as it needs.
- **Servo never sends it back to try again.** When the agent [has ended](subagents.md#results) and its last call was refused, or there
  was none, the step has failed and the [coordinator decides](#when-a-step-fails).
- **The step has finished when the agent has ended** after a call that succeeded. An agent that ends its turn to wait for a job of its own, such as a long test run, has not
  ended. Until it has, a later call replaces the results. After that the command is refused, whatever is sent to the agent.
- **It always has the command**, also when its definition names the commands it may use and leaves this one out.

```
$ workflow finish serious=two findings="no test for it"
error: serious has to be a number, not "two"
hint: nothing was handed back; run it again with every result
```

The command is the only part of the prompt that differs because of the step, and it comes last. So steps that are set up alike share the
provider's prompt cache up to there.

A step without `outputs` keeps the usual ending, and its last message is its `answer`. It does not have the command, and neither has any other agent. A helper that a step starts is an ordinary agent.

### In the prompt

The command index has one line, `workflow`, "Use when the user wants to orchestrate multi-agent workflows. Run a workflow of agents and commands, watch it, and change it while it runs." After it comes a
block like the one for [agent definitions](subagents.md#definition-files), left out when there are no workflows:

```
`workflow start <name> [input=value]...` runs one of these, one at a time, and `workflow read <name>` prints its file:

- autoresearch (start): Improve a model by running experiments and keeping what works
- build-feature (request, [mockup]): Plan a feature with me, build it, review it, and document it
```

Names in brackets are optional inputs, and a description is shortened to 60 words. The format is not in the prompt. `workflow guide`
prints it for a model that is about to write one.

## When a step fails

A step fails when its agent fails, is stopped, or reaches a limit of its own; when it ends without a `workflow finish` that succeeded; when a command exits with anything but `0` and nothing reads its `passed`; when
a loop runs out; or when a `next` script goes wrong.

- **What needs the step waits, and the rest goes on**, once its [`retry`](#retrying) is used up. In a [dynamic group](#dynamic-groups) nothing waits, because the script decides.
- **The coordinator is told**, in the two parts that an [agent's result](subagents.md#results) has: what Servo knows, then the words
  of the step or its output as data. For a step that did not hand back its results, Servo says what its last `workflow finish` was refused for,
  or that there was none, and its last message says why it gave up. Failures that are ready together arrive together.
- **It can look into what went wrong**: `workflow show <step>` prints the inputs, the task, and what a command or script printed, and `agent
  transcript` everything that the agent did.
- **It can repair the run in four ways**: `redo`, `finish` with the results given by hand, `skip`, or `stop`. It can also change the workflow first, or
  continue the step's own session with `agent send`, and the step has finished if a `workflow finish` then succeeds.
- **A group is repaired as a whole, and keeps what it has:**

  | Group | `redo` | `finish` |
  |---|---|---|
  | A loop that ran out | Does what the last round left out, then goes on with the next, once a change raised its number. Until then it is refused | Without values: takes the last round as it is |
  | A dynamic group whose script failed | Calls `next` again. Every finished step still counts | With values for its `outputs` |

- **A step that is run again** gets the next number, as `Build#2`, and a new agent.
- **An `ask` step cannot be finished by hand**, so the coordinator does not answer for the owner. One that is refused because nobody answered has failed, and none
  of its choices is taken.
- **With nobody there**, as in `servo run` and in a run that an [automation](automations.md#starting-a-workflow) started, a run that cannot go on ends as failed once the coordinator's turn ends without a repair.
  With an owner, it waits.

## Changing a run

A run has its own copy of the workflow. `workflow start` puts it into `runs/<n>/<name>/` in the session's temporary folder, where the
coordinator edits it as any file, and nothing happens until `workflow change`. `workflow show` puts the folder back when it is gone.

- **A change is checked whole and applied whole**, and `workflow change` prints what differs. One mistake, and the run goes on as it was.
- **It applies to steps that have not started.** A finished step is final. A running one keeps what it was told. In a loop it applies
  from the next round, and in a dynamic group from the next call.
- **A step that has started or finished cannot be removed or renamed.** A new one cannot stand before one that has started, unless a round of a loop still follows.
- **A workflow that this one `uses` stays as it was** when the run started.
- **Raising or removing one of the `limits` asks the owner**, and is refused when nobody is there. Lowering them does not.
- **The run's own steps cannot reach the folder**, because each has a temporary folder of its own.

**`save` writes the run's workflow** to `.servo/workflows/<name>/`, through the session's sandbox. It refuses a name that is taken unless the run
came from it. For a name that the project was not trusted with, `save` asks the owner to trust it, and is refused when nobody is there.

## The owner's side

**`/workflows`** is for workflows what [`/agents`](subagents.md#the-owners-side) is for agents. The terminal draws it as a screen over the
transcript: the current run with its steps, then every workflow that can be started, with its description, inputs, and where it comes from, then past runs.
Enter on a past run shows its steps and results.
Enter on a step opens its live transcript, where the owner can type a message to it, or a command's output. Enter on a workflow shows its steps. `x` stops the
whole run, whatever is selected, after a confirmation that says so. One step is stopped on `/agents`. On a step
that failed, `r` runs it again and `s` skips it. The coordinator is told what the owner did, at its next request.

- **It opens on the current run**, on a step that failed, waits for the owner, or runs. `Esc` goes on to the list of all workflows and past runs.
- **Many entries are folded**: the step has a count, and rows for the ones that run or failed. What has ended and what waits is one row each.
- **A row names the step and then its input**: `Test: src/parser.js`. A workflow's name is shown as words, so `review-change` is Review Change, everywhere but where it is typed.
- **Beside the steps stands a preview** of the one under the cursor: the last five lines of the agent's transcript or of the command's output, as they come.

### The definition

`d` on that screen shows the files a workflow is made of, `WORKFLOW.md` first, then its scripts, agents, skills, and references, and then the agent definitions and skills from
elsewhere that its steps name. `Enter` on one opens it with line numbers, and `c` copies it.

- **From a step it opens at that step**: `WORKFLOW.md`, scrolled to its heading.
- **Of a run it shows the copy that the run goes by**, which can differ from the folder by now.
- **What cannot be shown says why**: a file that is not text, or is too large.

A workflow in a reply, in a block of code, has [colors of its own](plugin-system.md) once it passes the check of its text: the name in the indigo, the steps, the settings, and each `{{value}}`. The
box says `workflow`.

### The diagram

`v` on that screen, or `/workflows visualize [name]`, draws the run as a diagram that fills the terminal and stays up to date. One smaller than the terminal stands in its middle. With a name it draws that workflow, running or not.

- **It always goes from left to right, and scrolls in both directions.** The arrow keys go from box to box, and the view follows.
- **Each entry is a box of its own.** `f` folds them into one box with counts. More than 20 start folded.
- **It is where the owner acts, too**: `Enter` opens a step, and `r` and `s` do what they do in the list.
- **Servo writes Mermaid from the steps** and draws it with the renderer for Mermaid in replies. `c` copies the text. One that is wider than the renderer draws, and a surface
  without screens, shows that text.
- **A dynamic group** is one box with a count, because its order is not in the file.

### In the conversation

`❯` marks every line of a workflow, in a blue indigo that nothing else has: its start, a step that failed, a question, what the owner did, and its end. Steps that go well leave no line.

```
   ╭───────╮     ╭ Convert: each file ───────╮     ╭───────╮
   │ Find  │     │ ╭─────────╮     ╭───────╮ │     │ Merge │
   │ agent ├────▶│ │ Rewrite ├────▶│ Test  │ ├────▶│ agent │
   ╰───────╯     │ ╰─────────╯     ╰───────╯ │     ╰───────╯
                 ╰───────────────────────────╯

❯  Started Convert workflow: Find, Convert, Merge
│  This session now coordinates it, and wakes by itself when a step needs a decision and when the run ends.
└→ You can keep working here. One workflow runs at a time: /workflows shows it and stops it.

❯  Convert workflow asks: Merge the converted files into main?
└→ go ahead: use a merge commit
```

- **The plan stands above the line of a start**, drawn from the file as [the diagram](#the-diagram) is. Where it is too wide from left to right it goes from top to bottom, and
  one that fits neither way, or takes more than 60 rows, is left out. `workflow.started` has it as Mermaid, so it stays as it was when the file changes.
- **The line that a person typed for a start stands above all that comes of it**, with the values that the form added. `workflow.asked` has it, so it is there when the session is opened again.
- **Rows that belong together are joined** by a line that ends in an arrow. They come with every start, whoever started it.
- **A question stays up until it is answered or its run stops**, also when the turn that it came in ends. Resuming an interrupted run asks it again.
- **An answer stands below its question.** When something else was said in between, the question is repeated above the answer.
- **The row over the prompt names the run first, and the step it is at**: `Workflow: Convert (Test #2) / Agents: 4 / Background Jobs: 1`. While the run waits for the owner, `Needs your input` stands in place of the step.
- **A workflow's name has its color everywhere** that the terminal shows it, in lines, questions, titles, and lists.

| Command | Behavior |
|---|---|
| `/workflows` | The screen, or the text of `list` on a surface that has none |
| `/workflows list` | The current run, the workflows, and past runs as text. `ls` is the same |
| `/workflows start <name> [input=value]... [text]` | Start one, as `/<name>` does |
| `/workflows stop` | Stop the current run |
| `/workflows visualize [name]` | The [diagram](#the-diagram) of the current run or of a workflow. `vis` and `viz` do the same |
| `/workflows save <name> [--global]` | Keep the run's workflow. The owner's own request is the yes to trust it. `--global` writes to `~/.servo/workflows/`, which commands cannot |

**`/<name>` starts a workflow**, as `/<name>` loads a skill:

```
/autoresearch start=HEAD
/build-feature add a dark mode to the settings
```

- **It starts at once**, without a model request and without [a question](#when-the-model-starts-one), because the owner typed it. The run's end arrives in the conversation like any other.
- **Words like `start=HEAD` come first**, and only a name that is an input counts as one. What follows is text for the first required input that
  has no value yet, or else for the first optional one. So `/build-feature fix a=b in the parser` is all text. Text that no input is left for is refused.
- **Servo asks for required inputs that are missing or wrong** in a form that takes the prompt's place. It lists every input, opens on the first that is needed, and starts the workflow after
  the last. `Esc` goes back to the prompt, whose line then has what was filled in.
- **Completion offers the inputs and their values** after the name: files for a file, the choices of a fixed choice. A file is shown as a file mention, and the `@` can be left out.
- **While a run is current it is refused**, as `workflow start` is.
- **It gives way** to a command of Servo or a plugin with that name, as a skill does. **A skill keeps its name before a workflow**, because typing it
  is the only way a person loads a skill, and a workflow has `/workflows start`. A warning at the start names each that gave way.
- `/help` lists workflows in a section of their own.

**From the shell:**

| Command | Behavior |
|---|---|
| `servo workflow [ls] [--json]` | The workflows a session here could start: `NAME`, `SCOPE`, `INPUTS`, and `PATH`, then those shadowed by another, broken, or held back until the project is trusted |
| `servo workflow show <name> [--json]` | Its steps as an outline, with inputs, what it uses, and its limits |
| `servo workflow check <name\|folder> [--json]` | The check, which runs nothing. Exits `1` with every error when there are any |
| `servo workflow setup <name>` | [Prepare](#preparing) the workflow and those it `uses` ahead of the first start, printing what `setup` prints. When it is prepared, that is said and nothing runs. Exits `1` when it fails. Refused under `SERVO_BASH`, and in a project that is not trusted |
| `servo run --workflow <name> [--input name=value]...` | A headless session that starts the workflow, waits for it, and ends with the coordinator's answer |

- **An [automation](automations.md#starting-a-workflow) can name a workflow**, and Servo starts it without a model.
- **There is no `servo workflow run`**, because `servo run` has the limits, the output formats, and the exit codes already.
- **`servo run --workflow` exits** `1` when the workflow failed, was stopped, or waits for a repair that the coordinator did not make, and `4` when a limit ended it, whatever the coordinator says
  about it. Otherwise the codes are those of `servo run`.
- **Under `SERVO_BASH`** it is refused, since the model could otherwise start one without the question. So a step cannot start another workflow this way either.
- **It is refused** with a task, `--resume`, `--agent`, `--detach`, `--attach`, `--from`, or `--read-only`, and for a workflow with an `ask` step, since nobody could answer. What the
  [check](#the-check-before-a-start) finds is refused too, before there is a session.

## The graph

Servo keeps a run as one graph, which `workflow show --json` prints. It is for reading: the Markdown and the scripts are what is written.

```json
{
  "version": 1,
  "workflow": "autoresearch",
  "state": "running",
  "inputs": {"start": "4ac477c"},
  "cost_usd": 3.2,
  "steps": [
    {"id": "Search", "kind": "dynamic", "state": "running", "after": []},
    {"id": "Experiment#3", "kind": "agent", "in": "Search", "state": "running", "agent": "7",
     "after": ["Experiment#1"], "inputs": {"start_from": "91b0e2d"}, "outputs": {}}
  ]
}
```

- **States of a step** are `waiting`, `running`, `finished`, `failed`, `skipped`, and `interrupted`. A run is `preparing`, `running`, `blocked` when only a repair or an
  answer lets it go on, `interrupted`, `limited`, `finished`, `failed`, or `stopped`.
- **`interrupted` is for work that was cut off**, by a restart or by a limit above the step: the run's, the session's, or an automation's. The run is then `limited`. It is not a failure: nobody is asked to repair it, and
  a `next` script does not see it as failed. `workflow resume` starts such a step again, which
  uses up none of `steps_left`.
- **A session with a run is [finished](detached-sessions.md#what-counts-as-running)** only when the run is not `preparing` or `running`, and no `ask` step waits. One that is
  `blocked`, `limited`, or `interrupted` keeps nothing alive.
- **`after` names what a step waited for**: the steps whose results it uses and the one before it. An app draws the graph from it.

## Limits

| Limit | Value |
|---|---|
| Steps in a run | 1,000, sub-workflows and repeats included. The run fails at the next one |
| Agents at once | [`agents.max_running`](subagents.md#limits), shared with the session's other agents |
| Helpers | A step can start agents, as [`agents.max_depth`](subagents.md#limits) of 2 allows |
| Spending | The workflow's `limits` over all of its steps and their helpers together, then the session's [budget](subagents.md#budgets), which holds in any case |
| `time` | The time in which the run is `preparing` or `running`, without what it waits for the owner |
| A `run` command | 30 minutes without a `time limit` |
| Files that steps hand on | 1 GiB for a run |

At one of its `limits` a run starts nothing more, its steps are stopped at once and are `interrupted`, and it is `limited`. `workflow resume` goes on once the limit is
raised.
`cost`, `tokens`, and `requests` need the `budgeting` plugin, and a workflow that sets one is refused without it. The plugin has no settings but
being turned off.

## Trust

Servo runs the scripts of a workflow by itself, so [project trust](config.md) covers the project's `.servo/workflows/`. Workflows of an
untrusted project are not listed or run.

**A workflow is trusted by its name**, as a [skill](../adr/0131-skills-are-trusted-by-name.md) is. A grant for the project covers the workflows that it has then, and changing, adding, or
removing files of one never asks again. The agent definitions and skills in its folder are trusted with it.

- **One with a new name asks once**, when it is first started, and is listed until then as not trusted yet. The rest of the project stays trusted.
- **What was trusted is the name in that project.** Another project asks for itself.
- **Workflows in `~/.servo/workflows/` need no trust**, as the owner's skills need none.
- **What this gives up**: a pull or a command can change the scripts of a trusted workflow, and Servo does not say so. The sandbox and the owner's rules hold what they do.

The decision made when a run starts holds for all of its steps. One in the session's temporary folder needs no
trust, since the session wrote it, and everything it runs is held to the same rules as the session's own commands.

## Records and recovery

- **The state of each run** is under the session's `SessionCtx::plugin_dir()`, which commands cannot write: the
  workflow's files as they were at the start and at each change, the graph, results, output, and the files that steps handed on.
- **The session's log has what happened, and no content**: the name and digest of the workflow, and each step with its agent and how it ended, as
  `plugin.event`. That an agent is a step of a run is part of its session, which raises the version of the log.
- **The state decides what a run does next**, and the log is a record. Servo writes that a step is about to start before it starts it, and the agent carries which step
  it is. So a crash in between neither loses a step nor starts it twice.
- **After a restart** a run is `interrupted`, and so are its agents. The coordinator is told at the owner's next turn, and nothing goes on by
  itself. `workflow resume` runs again the steps that were cut off, in the worktree that they had, and tells them
  that earlier work may be there. Finished steps stay finished. `next` is called once, in case the crash was during a call.
- **A prepared folder that is gone** is made again from the state.
- **A fork of the session** does not carry its runs.

### Past runs

A report that a run made would be lost if the next run replaced it, so each session keeps its runs.

- **What stays**: the steps, their results, their output, and the files that they handed on. `workflow list` numbers the runs, and `workflow show --run 2` prints
  one, with the path of each file. The session's commands can read those files, and copy one into the project.
- **Files go first when there is too much**: the oldest, once a session's runs hold more than 1 GiB. The steps and results stay, and say that a file is gone. Those of the
  current run are never removed.
- **They go with the session, or before it**: the files of finished runs are the last thing that [storage](storage.md#what-can-be-trimmed) trims from a session that is not open. What should last longer belongs in the project, where a step can write it.

## Performance targets

| What | Target |
|---|---|
| `workflow start` until it answers or asks, for a workflow of 1 MiB, without the trust check | 200 ms |
| From the end of one step to the start of the next, without `next` | 100 ms |
| What 10 MiB of workflows add to the trust check at a session's start | 50 ms |

## SDK additions

The owner approved these additions. These are built:

| Item | What it is |
|---|---|
| `SessionOps::host_job`, `HostedJob`, `HostedWork`, `JobPost` | A job that a plugin runs, with one account and one set of limits for all that works for it. `HostedWork::beside_message` is what goes with a message of the owner |
| `ChildSpec` with `step`, `job`, and `assignment` | An agent that answers to a plugin. `Assigner` takes what it hands back and hears of its end |
| `SessionOps::run_line`, `PluginLine` | A command that no model ran, under the session's rules, hooks, and sandbox |
| `PluginLine::with_file`, `LineFile` | A command whose output goes into a file of the plugin, byte for byte. Workflows copy files with it |
| `SessionOps::start_worktree`, `end_worktree`, `ChildSpec::shared_worktree`, `PluginLine::with_worktree` | A worktree that a run owns, for its agents and commands |
| `ChildHandle::assign` | An agent that has ended goes on for another step |
| `Assigner::attachments` | The images that go with a child's task |
| `SessionOps::allow_start`, `StartRequest` | The question at a start |
| `SessionOps::leave_note` | A line that the session reads with the next request, which wakes nothing |
| `WorkflowSupport`, `WorkflowHost` | Definitions and skills by name or from a folder, and trust of one name. The CLI provides it |
| `FrontendServices::fill_in`, `InputForm` | The form for inputs, `ui.form` over a connection |
| `FrontendServices::show_agent` | The view of an agent over the page of a command, `ui.agent` over a connection |
| `Page::diagram`, `Diagram` | A diagram that the person moves through. The surface draws it, and `Diagram::mermaid` is its text. A terminal shows that text for one of more than 200 boxes or 150 arrows |
| `PagePart::Preview` | The dim box with the last lines of a step |
| `SlashCommandOptions::yielding_last`, `SlashCommand::inputs` | A command that gives way to skills too, and the names that are colored as its inputs |
| `WorkflowNews` | The records in the log, which every surface words alike |

The rest is as planned:

| Addition | Purpose |
|---|---|
| A job that a plugin runs | A kind `workflow` beside commands and agents, with an ID, a stop at the session's end, and an end that is delivered as an agent's is. It keeps a headless run going. A plugin has nothing that outlives a command today |
| An agent that answers to a plugin | Every ending goes to the run and none to the parent, recorded so that it holds after a restart. Every ending goes to the parent today |
| A link from an agent to the run it is a step of | Each child has plugin instances of its own, so a step's `workflow finish` has no way to the run today |
| Background commands | Standard input, standard output apart from standard error, no socket or token, and a temporary folder of its own in place of the session's, for `BackgroundProcesses` |
| One account for several agents | Spending of a run's steps and helpers, checked before each request, and a limit on time |
| A plugin asks the permission rules about a command | For `workflow start`, with text of its own and as an `ask` in every mode, and for each `run`, `setup`, and `next`, with the files that a yes covers handed to the command. Today only lines of `bash` are checked, and nothing asks in the mode `all` without an entry |
| A command that may write one named folder | `setup` writes its prepared folder, which is in Servo's home, where nothing can be written today |
| Where a value stands in a command line | The check has to refuse `{{...}}` where it would run as code, also behind `env`, `xargs`, and `find -exec`. The parser is in core |
| Asking about a refused `setup` | The sandbox's question about a refused host is only for `bash` calls today |
| A message to the coordinator from a run that goes on | A step that failed, how the run is going after `progress` steps, and what the owner did. Only agents and core can send one today |
| Writing `plugin.event` | For the record in the log |
| Granting trust to one name | At the first start of a new one, and for `save`. A plugin knows only whether the project was trusted when the session opened |
| Rules and a sandbox without a session | For `servo workflow setup` |
| The last line of a child's prompt | A step ends with its command and not with a request for a summary, which is fixed in core today |
| Hooks for a command that no model ran | The owner's `tool_before` hooks see each `run`, `setup`, and `next`, and can refuse it. Today they see what goes through `bash` |
| Who a command is offered to | The coordinator, a step, and any other agent see different parts of `workflow`, or none |
| Definitions and skills from a folder | `agents/` and `skills/` of a workflow. Reading a definition is in the `agents` plugin today, and plugins depend only on the SDK |
| The graph as a type | For the terminal and later apps, which draw it |

Core also changes how names are settled. Today two slash commands that both give way to others, a skill and a workflow of the same name, stop
Servo from starting. The skill is kept and the workflow is named in a warning.

## Security

- **Text from outside is the main danger**: a web page or an issue that a step read. Results are typed, marked as data, and never part of a
  command line as anything but one argument. Neither a step nor a command of the workflow can change the plan.
- **The coordinator can**, and so can what its own commands run, because `workflow` is one of its commands. That is why a change prints what it applied.
- **The question at a start is about cost and intent**, and is no security boundary. The model can change a run that was approved, and can start agents one by one.
- **A script that the owner runs with `!`** can start a workflow without the question, because what it does counts as the owner's.
- **The owner's hooks see the commands of a workflow.** One that `tool_before` refuses does not run, and the step has failed with the hook's reason.
- **An `ask` step is no security boundary.** The coordinator can change a workflow so that it does not ask. What it may do is decided by the
  [permission rules](permissions.md), which hold for every step.
- **Agent definitions and skills in a workflow speak with the authority of a system prompt.** They come only from a trusted project, from the
  owner's own folder, or from what the session wrote itself.
- **Without a sandbox, as on Linux until `F39`**, a command can change a prepared folder or another session's files, as it can do anything else
  that the owner can.

## Failure modes

| What happens | What Servo does |
|---|---|
| `python3` is missing, or does not run, as on a Mac without the developer tools | The start is refused and says so |
| A script never ends | It is stopped at its time limit, and the step has failed |
| The disk is full while preparing | The run has failed before its first step, and the unfinished copy is removed |
| The coordinator's session is closed | The run stops with it, as every job does, is `interrupted`, and can be resumed |
| A skill or a command has the workflow's name | `/<name>` is theirs, and a warning says so |
| The model of a step does not exist | The check refuses it, or the step fails when the provider does |
| Two steps change the same file | Nothing stops them without `worktree`. Merging branches is a step of its own |

## Testing

End-to-end tests with a scripted model are the acceptance test for `F58`.

| Area | Cases |
|---|---|
| Choices | Each case of letters, one that is not a choice, a condition on one that does not exist |
| `keep agent` | Three rounds, in a `for each`, after `redo`, after a change, after a restart, after a compaction |
| Order | One after another, in parallel, `for each` with `at once` and over a written list, `repeat` with and without `in parallel`, `if`, a loop that ends in the middle of a round, one that runs out |
| Values | Each type, right and wrong; an image by a false name; a result that copies the delimiter; one with quotes, `$(...)`, and a leading `-` in a command; a file that the step cannot read, one through a link, and one under a file rule |
| Isolation | A `run` command that calls `workflow` and `agent`, and one that writes to the run's folder and to the session's temporary folder; a result in each place where it could run as code; a link in a workflow; hostile code beside `setup` |
| Dynamic | A step that is a group, a loop, or a sub-workflow and fails inside; grow, finish, finish while steps run, failed steps, each refused answer, a crash, a script corrected during a run, two steps that end during one call |
| One at a time | A second start refused while running, blocked, limited, and interrupted; allowed after each end; two workflows in one |
| The question at a start | Each answer, in each mode; a script that calls `workflow start`; `servo run --workflow` from a `bash` call; an entry for all and for one; a project that allows and one that asks; files changed while it waits; a line that writes a workflow and starts it; a folder; nobody there; none for the owner's own starts |
| Repairs | Each of the four, on a step, a loop, and a dynamic group, a change that has a mistake, a change during a loop, an `ask` step |
| Levels | A sub-workflow, a used one with its own, a fourth level; a circle of one, two, and three workflows, one that a change would make, and `servo run --workflow` from a step and a command |
| Preparing | A first start, a second, a changed script, a new Servo, a `setup` that fails or needs the network; `servo workflow setup` before a start, twice, without a terminal, and beside a session that prepares the same |
| Finishing | Every result at once; one missing, unknown, and wrong; corrected in the same turn; a turn that ends after a refused call and after none; a second call that replaces, and one that is refused after a good one |
| Many | Each of the words that count, with none, some, and all, and with entries that failed; `keep if` with none kept; `stop when` with agents and commands at work; fields of a list; `{{all ...}}`; `2 times in a row` |
| `retry` | Each form, on a step, an entry, a loop, and a command; how many failed at the end |
| Limits by an input | A default, one given, `0`, and a fraction |
| Messages of the owner | The state with a message, in the middle of a turn, with 200 entries, with an entry that holds an instruction, blocked, and after the end |
| Trust | A file of a trusted workflow changed, before a session and during one; a new name, with a yes, a no, and nobody there; a workflow of an untrusted project, a saved one |
| Hooks | One that refuses a `run`, a `next`, and a `setup` |
| Limits | The run's, the session's, and an automation's, each told once and gone on from |
| Recovery | Killed between writing down a step and starting it, during `next`, and at a limit; killed with steps running, waiting, and undelivered; resumed; the prepared folder gone |
| Worktrees | A group's, over rounds and for each entry; a read-only first step; nothing changed; a restart in the middle |
| `progress` | Never by default; from the file; changed and turned off during a run; due several times in one turn; right after a repair; in a dynamic group with failures; after a restart |
| Past runs | Shown with their files, the oldest files gone, after a restart |
| Diagram | Each shape in the format, a run and a file, folded and not, wider than the renderer draws, 80 columns, monochrome |
| Surfaces | `/workflows` with each key; the form with each type, a wrong value, and `Esc`; completion of names and values; `/<name>` with text, inputs, a missing one, and a taken name; `servo run --workflow` with each exit code; the plugin turned off |

## Out of scope

- **Agents that talk to each other while both work.** Results go on when a step ends.
- **Merging branches by itself.** A step does it, and the coordinator settles what it cannot.
- **Choosing a step's agent or model from a result.** Text that a step read could then decide which permissions the next one has.
- **Tournaments, tasks that wait for other tasks, and agents that hand over to each other** as settings. A [dynamic group](#dynamic-groups) can do them.
- **Starting by time or event.** That is [automations](automations.md).
- **Several runs in one session.** Revisit when one workflow that uses both is not enough.
