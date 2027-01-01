---
type: Technical Spec
title: Automations
description: "Automations: a file that says what starts a task and where it goes, checks that a model can write, dispatch between sessions, limits and permissions for runs nobody watches, and the small service that starts them."
tags: [spec, tech, automation, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Automations

**Status**: Approved by the owner on 2026-12-24, with changes on 2026-12-26 and 2026-12-28, and [built](#what-is-built) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F100`) · **Decisions**: [ADR-0083](../adr/0083-automations-run-from-a-small-service.md), [ADR-0104](../adr/0104-an-automation-can-use-auto.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

An automation starts work without the owner: every morning, when CI breaks, or when a script the
model wrote finds something. Nobody is there when it runs, so most of this design is about what it
may do, what it may spend, and how the owner finds out.

Every run is an ordinary [detached session](detached-sessions.md). It can be opened, answered, and
stopped from any surface, and is in every list.

The owner approved the file and its keys, the triggers, where a run goes, the limits, and the commands, as below.

## What is built

All of this. The queries to GitHub are checked against its published schema and tried against a stand-in.

## The file

One file in `~/.servo/automations/` for each, named after it. The settings are on top, in the form
of an [agent definition](subagents.md#definition-files), and the task is the text below.

```markdown
---
description: Fix CI when it breaks on my pull requests
cwd: ~/servo
on:
  - github: { repo: brandonburrus/servo, event: ci_failed, mine: true }
goes_to: dispatch
worktree: true
on_ask: 24h
limits: { cost: 2, day_cost: 10, day_runs: 20, time: 1h }
---
CI failed on one of my pull requests. Find out why, fix it, and push to the same branch.
If the failure is a flaky test, say so and change nothing.
```

| Key | Meaning | Default |
|---|---|---|
| `description` | One line for lists | Required |
| `cwd` | The folder a run starts in | Required |
| `on` | What starts it, one or more of the [triggers](#what-starts-it) | Required |
| `goes_to` | `new`, `continue`, or `dispatch` ([below](#where-a-run-goes)) | `new` |
| `worktree` | Whether a new session gets one | `false` |
| `on_ask` | What a question does: `wait`, `refuse`, or how long it waits before it is refused, such as `10m`, also while a surface is attached | `24h` |
| `model`, `effort`, `agent` | As the flags of `servo run` | The owner's config |
| `permissions` | `all`, `auto`, or `manual` ([below](#permissions-of-a-run)) | The owner's mode, with `manual` for `auto`, which is the default |
| `workflow`, `inputs` | A [workflow](#starting-a-workflow) to run in place of a task | None |
| `limits` | See [limits](#limits) | See there |
| `missed` | `once` or `skip`, for a time at which the machine was off or asleep | `once` |
| `tell` | `always`, `problems`, or `never`. A question always tells, and so does a [fix that keeps failing](#when-a-fix-fails-too) | `problems` |

- **Only this folder counts.** A project cannot bring an automation, trusted or not.
- **A project's instructions still apply** in a run, as in any session in `cwd`: its `AGENTS.md`,
  skills, config, and hooks, as they are at that time. The page that turns an automation on says so.
- **An unknown key or a bad value** turns the automation off and says why. The others go on.

## What starts it

| Trigger | Starts a run |
|---|---|
| `cron: "0 9 * * 1-5"`, `every: 2h`, `once: 2027-01-04T09:00` | At that time, in the machine's own time zone. `every` is at least 5 minutes. A `cron` line with both a day of the month and a weekday runs when either fits |
| `check: watch-prices.py` | For each new item that a script prints |
| `github: {...}` | When a check fails (`ci_failed`), a review is asked for (`review_requested`), an issue or pull request is assigned to the owner (`assigned`), an issue or pull request gets a label (`labeled`), or a comment is written (`commented`) |
| `git: { branch: main }` | When a branch in `cwd` has new commits |
| `files: { paths: ["docs/**"] }` | When matching files change, once they have been still for 10 seconds |
| `session: { ends: true }` | When a session of the owner's in `cwd` has ended: its [host](detached-sessions.md#when-a-host-ends) is gone. A pause between two turns is not an end |

**All but the times are checks**: something that is asked again and again and answers with items.
Four come with Servo, and `check` runs a script. `every` sets how often, 5 minutes unless it says
otherwise, at least 1 minute, and at most 1 day. Checks are asked one after another, once every time that has come has started its run.

### A check script

The file is in `~/.servo/automations/`, beside the automation. Its name ends in `.py`, `.js`, `.mjs`, or `.cjs`, it
starts with `#!`, and Python or Node runs it. The model can write it. An automation can have several.

```json
{"id": "order-4182", "title": "Price fell below 40", "text": "The price of X is 38.90.", "url": "https://..."}
```

- **It prints one JSON object on each line**, of at most 16 KiB. `id` is what makes an item new.
  Servo remembers the last 1,000, and a script that prints more fails. The first 20 new ones of a check are taken, and the rest are new
  again at the next one.
- **What the first check finds is remembered and starts nothing**, so turning one on does not start
  twenty runs. Turning it on again counts as a first check when it was off for more than a day.
  `servo automation run` starts one by hand.
- **It has 60 seconds**, and a folder of its own for notes (`SERVO_AUTOMATION_STATE`), which is also
  its working folder.
- **It has a sandbox made for it**, stricter than a session's. It writes only to its notes. It reads
  the system, its own file, and what the automation names with `reads: [~/data/prices.csv]`, and
  nothing else in the owner's home or the project. So it cannot import code that something else can
  change.
- **Its interpreter is fixed when it is approved**: the program that `#!` leads to, by its whole
  path. `env` and shims are resolved then. One inside a project or another folder that commands can
  write is refused. An upgrade within one Homebrew package, such as Python 3.14.11 to 3.14.12, is the
  same interpreter. A move to another package, such as `python@3.15`, is a change.
- **It has no network and no secrets** unless the automation names them: `hosts: [api.example.com]`,
  which means port 443, and `secrets: [shop-token]`, each as a variable of the same name in
  capitals and `_` for `-`. A name that would be a variable with a meaning, such as `PATH`, is refused. The owner's own denied hosts still win. A script with a host can send that host anything
  it can read, and the page says so.
- **Of the owner's environment it gets** `PATH`, `HOME`, `LANG`, and `TZ`, and no more. Servo adds its
  own for the notes, the secrets, and the hosts, and [what the interpreters need](#what-an-interpreter-needs).
- **After 5 failures in a row** the automation is turned off, and the owner is told with the
  script's last line of error. Fewer than that are only shown. A line that cannot be read is a failure too.

### GitHub

It asks with the login of the owner's `gh`, and does not work without one, also where the owner has Servo's own
[sign-in](github.md#signing-in): the service runs outside of a session, and the login that the owner approved is that of `gh`. Servo's own code does it,
outside the sandbox, and only reads. The `gh` it uses is found when the automation is turned on, and
has to be in a folder that commands cannot write. Only github.com is asked.

- **It asks for the 50 that changed last**, issues and pull requests or, for `ci_failed`, open pull requests with the checks of their newest commit, and
  the default branch unless `mine` is set. It asks who can write only about the authors of new items.
- **`mine: true`** keeps to what the owner opened. It is refused with `review_requested`, which is about what others opened.
- **`commented`** covers comments, reviews with a text, and comments on lines. `labeled` needs `label`. `assigned` counts when the owner
  assigned it to themselves too.
- **A text is cut at 16 KiB.**
- **What is out of date does not start.** An item in line whose branch has a newer commit, or whose checks pass by then, is dropped, and the log says so.
- **Without a login or without `gh`** the check waits an hour. That is no failure of the check and turns nothing off.

**Only text by people who can write to the repository counts**, unless the automation says `by:
anyone`. That is asked of whoever wrote each text and not of whoever caused the event. When a member
labels a stranger's issue, the run learns the number, the label, and who set it, and that the title
and text were left out because of who wrote them. `by: anyone` is refused where there is no sandbox.

### What never starts a run

- **What an automation did itself.** Servo cannot see each comment or push a run makes, so it goes
  by who and when. Passed over are events on GitHub by the owner's own login while a run of any
  automation was working, or within a minute after; commits that a branch gained, and files that
  changed, in that time and folder; and the end of a session that an automation started or last
  wrote to. A run works while a turn, an agent, or a job of it does. One where all that is left waits for the owner
  does not, or a day of the owner's own work would go unseen. A failed check on GitHub has [a rule of its own](#when-a-fix-fails-too). The log names each one it passed over, since now and then it is something the owner did.
- **What was there already** when the automation was turned on.

### When a fix fails too

A check on GitHub often fails long after the run that pushed has ended, so neither who nor when can tell. `ci_failed` goes by the commit:

- **One commit is one item**, however many of its checks fail. The item lists those that had failed when it was found.
- **A failure on a commit that a run made goes back to the session of the automation's last run for that branch**, whatever
  `goes_to` says. That session knows what it tried. If there is none, it goes where `goes_to` says. An automation with a
  [workflow](#starting-a-workflow) starts it anew, in a new session, and that is a try too.
- **After the first run for a branch there are two more.** Then the branch starts nothing, and the owner is told once, also with
  `tell: never`. The list says `Gave up` until the tries start over.
- **The tries start over** when the checks of the branch pass, when a commit fails that the owner made and no run did, or when the automation is turned on
  again. A commit of anyone else, such as a bot that formats each push or an author that GitHub knows no user for, does not start them over. They are counted for each automation,
  repository, and branch.
- **A run's commits are those made in its own checkout while it worked**: by a commit, an amend, a rebase, or a merge, as the log
  of that checkout's `HEAD` says. What it fetched is not its own, and neither is what the owner commits in another checkout of the repository. In a
  checkout that both use at once, a commit counts as the run's. The service reads them from that log when it looks at the run and at its end, so none are lost when it was away.
- **What it made elsewhere**, in a clone of its own or on GitHub, is not known to be a run's. Such a failure starts a run as a stranger's or the
  owner's would, and the limits of the day hold.
- **Each is a run like any other**: it has its own limits, counts toward the day, and is allowed nothing from before.

## Where a run goes

| `goes_to` | What happens |
|---|---|
| `new` | A new session. It gets the task, the item, and the last run's answer, up to 4 KiB |
| `continue` | One session, made by the first run and kept. Each run is a message in it. `session: <id>` names one of the owner's instead |
| `dispatch` | Servo decides for each item, as below |

### Starting a workflow

An automation can name a [workflow](workflows.md) (`F58`) and have no text below its settings:

```markdown
---
description: Review each pull request that asks for me
cwd: ~/servo
on:
  - github: { repo: brandonburrus/servo, event: review_requested }
workflow: review-pull-request
inputs: { url: "{{item.url}}" }
---
```

- **Servo starts it, not a model**, so the [question at a start](workflows.md#when-the-model-starts-one) is not asked. The owner approved the automation, which names it.
- **It is found as in a session in `cwd`**, and refused there when the project is not trusted or was not trusted with a workflow of that name.
- **What was approved is what runs.** The digest covers the workflow and every one that it uses, wherever they are, so a change turns the automation off as any other does. The
  page shows the steps as an outline, the limits, and `wake`.
- **`{{item.url}}` is a field of the item**, as text, and so are `{{item.id}}`, `{{item.title}}`, and `{{item.text}}`. An input can have other text around it. It counts as coming from outside, as a step's result does. It can fill a text, a number, a `yes/no`, or a fixed choice, and never a
  `file` or an `image`, because an item could then name any file of the owner's. The run fails when the item has no such field, and an automation that only a time starts has none.
- **Only `goes_to: new`** goes with it, because another session can have a run of its own.
- **Turning the automation on checks the workflow and its inputs.** A text below the settings is refused. `agent` and `model` are for the session that
  gets the workflow's end, and not for its steps.
- **Both limits hold**, the automation's and the workflow's. An `ask` step waits for the owner as any question does, by `on_ask`. One that is
  refused has failed.
- **A run that cannot go on has failed**, once the session had its turn to repair it. It does not wait for the owner, because the run of the automation would end first.

### Dispatch

**Dispatch asks a small model once.** It is given the item, the task, and the automation's
last 20 sessions that still exist, each with a number, its title, state, age, and the first 500
characters of its last answer. It answers yes or no to whether there is nothing to do, and to whether the item is about the same matter
as each session. The yes it is surest of counts, and no yes at all is a new session.

- **It can do nothing else.** It has no commands, sees no other session, and an answer that cannot be read counts as a new session.
- **The model** is `model.decision`, or else `model.summarizer`. A [decision model](auto-permissions.md#two-kinds-of-model)
  gives no reason. It costs well under a cent, counts toward the automation's day, and is asked at most 100 times in one.
- **Nothing to do** starts nothing, and is in the automation's log with the reason.
- **What a time starts** goes to a new session, because there is nothing to choose by.

**What an earlier run was allowed does not carry over.** A turn that an item starts ignores what the
owner answered with `this session` in an earlier one, in a session that goes on as well as in one
that dispatch chose. When `session: <id>` names one of the owner's, the stricter of its mode and the
automation's holds for that turn. A hostile item could otherwise ask to go where a push was allowed
last week.

**What the owner said does not carry over either.** In `auto` an earlier "yes, push it" would excuse the push that a later item
asks for. So in a turn that an item starts, the reviewer gets the approved task as the owner's words, with what the owner says
during that run, and nothing older. What the owner refused in the session stays refused.

**The item is never the owner speaking.** The task in the file is the owner's, since they approved
it. The item arrives marked as coming from somewhere else, as
[`--from`](detached-sessions.md#sending-from-a-script) does, and so does the last run's answer.

**`continue` begins a new session** when `cwd`, `worktree`, `model`, `effort`, `agent`, or `permissions` changed since, because
a session keeps what it was made with. With `session: <id>` those of the session hold, so all of them but `cwd` and `permissions` are refused in the file, and `cwd` has to be the
session's folder.

**An item for a session that is busy waits** for the turn to end. One for a session that waits for
the owner waits with it, for as long as `on_ask` says, and then goes to a new session. With `on_ask: wait` it stays in
line until the owner answers. Its limits and its `on_ask` go with each message, as its [terms](#where-it-lives).

## When nobody is there

- **A run has the owner's own rules and sandbox**, and a [mode](#permissions-of-a-run) that its page shows.
- **A time in `on_ask`** stops the run at the question and tells the owner. It goes on when they
  answer, from any surface. After that time the answer is no, and the run goes on with that.
- **`on_ask: wait`** does the same, and waits until the owner answers.
- **`on_ask: refuse`** answers no at once. The model is told that nobody is there, and may find
  another way.
- **A question is never answered yes by itself**, in any of them.
- **A run can start agents and jobs**, inside its limits, and they end with it. It cannot make,
  change, or start an automation.

A run can tell the owner something itself, with `notify <text>`. Servo shows it, outside the sandbox, as it shows
its own system notifications: `osascript` in a sandboxed command cannot. The title is `Automation <name>`, so that
the text is never taken for Servo's. The text is redacted, made one line without hidden characters, and cut at 200
characters. `tui.notifications.detached: "off"` turns it off too.

Only a run has the command (`Command::automation_only`): the session that an automation started, and one that a run goes on in, for as long as
the run is at work. There the prompt stays as it is, for the cache, and a message of the harness names the command. It is missing from the
prompt, the `PATH` shims, and the dispatcher of every other session, of a run's agents, and of a run that the owner
resumes once its host has ended.

### Permissions of a run

| The owner's mode | A file without `permissions` | A file with it |
|---|---|---|
| `all` | `all` | What it says |
| `manual` | `manual` | What it says |
| `auto` | `manual` | What it says |

- **[`auto`](auto-permissions.md) has to be in the file.** The owner who chose it for sessions they watch has not chosen it for runs that
  nobody does. Since `auto` is the default, a file without `permissions` asks unless the owner set `all`. A file may name a looser mode than the owner's, because only the owner turns one on, and the page shows it first.
- **In `auto` the reviewer decides what no rule does.** What it flags is refused with a reason, and what it flags again is a
  question, for `on_ask`. Its reviews count toward `cost`. It still sees which commands ran in the session before.
- **The reviewer gets the task as the owner's words**, since they approved it. Of the item it gets one fact, that something from outside started
  this run, and which kind of trigger. It gets neither the item's text nor the last run's answer, because each could argue for the command.
- **It has to be there.** Turning the automation on and each start check it as [`auto` does](auto-permissions.md#failures): without a key, or without a
  known price while `cost` limits the run, there is no run.
- **A project can only make the mode stricter**, as in any session: one that asks for `manual` gets it.
- **`all` asks nothing** but what an `ask` rule names. The page says so in words when a run has it.
- **In a session of the owner's**, which `session: <id>` names, the stricter of the two modes holds, as [above](#dispatch).

### When a run ends

A run ends when its session has [finished](detached-sessions.md#what-counts-as-running), or at a
limit, a failure, or a stop. **Then everything it started ends too**, agents and jobs included, so
nothing goes on spending. What was at work in the session before the run began is left alone. Its limits also hold for any later turn in that session that the owner did
not start.

### Limits

| Limit | Default | When it is reached |
|---|---|---|
| `cost` | 2 USD for one run, its agents included | The run stops, and its work stays |
| `day_cost` | 10 USD for the automation in a day | No more runs start until midnight, and the owner is told once |
| `day_runs` | 20 | The same |
| `time` | 1 hour, without the time it waits for the owner | The run stops |
| `automations.day_cost` in config | 25 USD for all of them in a day | The same as `day_cost`, for all |

- **A run sets its whole `cost` aside** from the day when it starts, and gives back what it did not
  use at its end. So a day costs no more than its limit, but for what the requests in flight use. A
  run that waits keeps its share.
- **Midnight does not free that share.** What a run spends counts for the day on which it is spent. What the
  runs that have not ended may still spend is set aside from the new day before any other starts, for
  the automation and for all of them. `day_runs` counts a run on the day it started,
  and not one whose session could not be started.
- **One run at a time** for each automation. Others wait in line, at most 10, and the oldest goes
  when an eleventh comes, which its log says. A run that waits for the owner does not hold up the
  line. At most 5 can wait like that, and until one ends no other starts.
- **A model with no known price** needs `tokens` and `day_tokens` in place of the two costs, or the
  automation is refused.
- **They cannot be left out**, only changed.
- **The owner can go past a limit of the day**, by owner decision, because a run by hand is often a test. `Run now` and
  `servo automation run` say which limit it is and how much of it is used, and ask `Run <name> anyway?`. Such a run still has
  the limits of a run and counts for the day. What starts by itself never goes past one, and where nobody can be asked the run
  is refused. A run that is at work, or five that wait for the owner, refuse another either way.

## Making one

**In a conversation.** The owner asks for it, and the model writes the file and any script in the
session's own temporary folder, tries the script there, and calls `automation propose <file>`.
**Servo reads both once, and everything after that uses this copy**: the page, what was approved, and
what is saved. The model can change its own files and change nothing. A link, or a script named with a path, is refused.

**The same command changes one.** A file with the name of an automation that exists is a change to it.
The page starts with what is different, and the version that was approved goes on until the owner
turns the new one on.

The owner then sees one page:

- when it runs, in words, with the next three times
- the task and the script, whole, with long lines wrapped and hidden characters spelled out, and the
  script in the colors that code has in a reply
- **every setting**, with those that differ from the default first: the folder, what it may reach
  and read, which secrets it is given, `by: anyone`, the agent it runs as, a session it goes on in,
  whether it waits, and whether it tells
- that the project's instructions and hooks apply as they are at the time
- how its commands are allowed: its mode in words, and with `auto` the model that reviews them
- what it may cost at most in a day
- what is different, when there is one with that name
- `Save and turn on`, `Save`, or `No`, with `No` selected. In the terminal the first two work only
  after the end of the page has been shown. In the Mac app they work at once, as every card there does

Only a session with an owner there can propose one, and never an agent or a run of an automation.
**Without a sandbox, a script that the model wrote cannot be proposed**, and `automation enable` refuses one too. The owner can still
add one by hand, and the page then says that nothing holds it.

**`automation enable <name>` asks for one that is saved.** The model runs it, the owner sees the same page with `Turn on` and
`No`, and need not leave the conversation. It is refused where `propose` is.

**A time without AM or PM** is the model's to read by the time of day, or to ask about with `ask-user`. The help of `propose`
says so.

**By hand.** Any editor works, or `servo automation add <name>`, which opens one on a template.

**What was approved is what runs.** Turning one on records the whole text of the file, which later shows
what is different, and a digest of its script, the interpreter, and the definition that `agent` names.
A change that was saved and not turned on waits in `<name>.new.md`, with its script in `<script>.new`. The service reads the script, checks it, and
runs that copy. When any of them changes, by whoever, the automation stops, and its state says
`changed`. `servo automation enable` shows the same page with what is different, and asks again.

## Commands

```
servo automation ls [--json]
servo automation show <name> [--json]        its settings, task, script, state, next times, and last runs
servo automation add <name>
servo automation enable | disable <name>
servo automation run <name> [--item JSON]    one run now
servo automation test <name> [--json]        run its check once and start nothing
servo automation log <name> [--limit N] [--json]
servo automation rm <name> [--yes]
servo automation serve                       the service itself, where none can be installed
```

- **`/automation`** opens a page with the same, and the [Mac app](mac-app.md#automations) has a page of them.
  `servo rpc` offers them as [`automations.*`](rpc.md#about-automations-and-workflows), and writes a new one from a form,
  with a name and a line about it taken from the first sentence of its task.
- **For the model** there is `automation propose`, `enable`, `ls`, and `show`. Everything else is refused for
  it. `show` prints the task and the script. A sandboxed command can read the files as well, and can write none of them. `state.json`, `log/`, and `checks/` stay closed: they hold the answers of runs and the notes of scripts.
  So `servo automation ls` and `show` in the model's shell say that the sandbox keeps the state closed, and name
  `automation ls` and `automation show`, which Servo answers itself. `servo doctor` skips its check there. For a person, a state that cannot be opened is a problem, and both say so.
- **What could not be done** is said in a box that stays until the owner closes it, in `/automation`.
- **The next start of `servo` says what ran**, on the [attention line](../DESIGN.md#the-attention-line):
  `4 automation runs since last time, 1 did not finish · /automation`. It counts scheduled runs that ended since the last start,
  and goes with the first line that is sent. By owner decision this is in place of a note in every open terminal when a run fails
  or finishes. One that waits for the owner still counts in `2 sessions need you`.
- **`ls`** shows for each: on, off, `changed`, or why it was turned off; the next time or check; the
  last outcome; and what it spent today.
- **`test`** runs the check as the service would, with the same sandbox and time limit, on a copy of the script's notes, and prints the items
  it found and which of them are new. It starts no run and marks nothing as seen. It works while the
  automation is off, and one that was never approved, or has changed, asks first as `enable` does. For an
  automation that starts at a time it prints the next three.
- **`enable`** has no `--yes`, and is refused where nobody can be asked. A script could turn one on otherwise.
- **`rm`** removes the file and its script, unless another automation has it too, after a yes or no, and keeps the sessions.

## The service

A small program, `servo automation serve`, waits for times and runs checks. launchd starts it on a
Mac, and a systemd user unit on Linux. Both run only while the owner is logged in.

- **It is installed when the first automation is turned on**, after a line that says so, and removed
  when the last is turned off.
- **It holds nothing that would be lost.** A run is a session with its own host, started as `servo
  run --detach` does. When the service stops, they go on, and only new runs wait. The line is on
  disk. An item counts as seen only once it is in the log of a session, or was turned away.
- **It decides about an automation as it is at that moment.** Before each start it reads again, under the
  lock, whether the owner turned it off or changed it.
- **A run that cannot be looked at is not over.** It stays until it can be read, and failed when its
  session is gone, or no longer works and could not be read for a day. A session that was started and is
  not known by its ID is looked for among the sessions for 10 minutes.
- **After sleep or a restart** it looks at what was missed. A time counts as missed only when it was due
  before the service was awake, not when a busy moment made it a little late. Each automation with `missed: once` runs
  once, however many times passed. A run that a restart cut off is reported, and is not repeated.
- **It has the owner's environment**, read from their login shell when it starts, as the [Mac
  app](mac-app.md#carrying-servo) does, for the sessions it starts. A provider key in it is used by
  those and never by the service or a check. A shell that gives none within 10 seconds is asked again, after
  1 minute and then ever less often, up to once an hour, and the service's log says once that `PATH` and
  the keys are missing. A dispatch question is asked by a process of its own that then ends.
- **Its program is one that no command can write.** `enable` refuses a `servo` in a trusted project, in the
  Servo home, or in the temporary folder, since the service runs outside the sandbox.
- **It is one small process that waits.** It looks every 5 seconds, and leaves the work to a process of its
  own that ends with it, so nothing that a session needs stays in memory.
- **One at a time.** A lock makes a second one end. `servo doctor` says whether it runs, and
  whether the `servo` that it was installed with is still there, and is silent when no automation is on and no service is there. Each Servo home has a service of its own.
- **A folder that macOS guards**, such as Documents, Desktop, or Downloads, may be closed to a program
  that launchd starts. `enable` has the service try to read `cwd`, and says what to allow when it cannot.
- **`servo uninstall` removes it first**, before it stops the sessions.
- **After an update of Servo** it starts again by itself, once no check is running.

## Where it lives

| Part | Holds |
|---|---|
| `servo-agent-plugin-automations` | The file and its page, the triggers, the line, the limits of the day, the state, the log, the loop of the service, `automation`, and `/automation`. It depends on the SDK alone |
| The CLI | `servo automation`, which calls the plugin as `servo mcp` does, and what the plugin asks of its host. A build without the plugin has neither |
| The `sandbox` plugin | The sandbox of a check script |
| Core | The terms of a message to a session, and enforcing them in its host |

- **The plugin cannot start a session, so it asks its host** through [`RunHost`](#names-in-the-sdk). The CLI answers with what
  `servo run --detach` and `servo session` use. The [web interface](web.md) shares the installer.
- **A check script has a sandbox of its own**, because a session's lets a command read everything but what is protected or denied, and use the network.
  This one starts from nothing: the folders of the system, the interpreter, the approved copy of the script, its notes,
  and what `reads` names. What is protected stays closed, also when `reads` names it. An executor says whether it can do this, and one that cannot counts as no sandbox.

### What an interpreter needs

A prototype, on which this is built, ran Python from Homebrew, python.org, pyenv, uv, and Apple, and Node from Homebrew and nvm,
on macOS 15 and 26. All of them work with this:

- **Servo works out the files at each start**: the program, every library that it and its extension
  modules link to, its standard library without `site-packages`, and the links on the way to each. A
  Homebrew upgrade moves these, so a list from the approval would go stale. On macOS Servo reads the links from
  the program itself, because `otool` is not on every Mac, and on Linux it asks `ldd`.
- **Of the system** it reads the folder `/` itself, the time zones, `/dev/null`, and the random devices. [On Linux](executors.md#linux-containment)
  it reads `/usr` and the libraries too.
- **Servo brings the certificates**, the system's own roots in one file that `SSL_CERT_FILE` names. Without it
  most kinds of Python find none. Apple's Python asks the service `com.apple.TrustEvaluationAgent`
  instead, which only it may reach.
- **`TMPDIR` is a folder in the notes**, and `OPENSSL_CONF` is `/dev/null`, since Homebrew's Node does not
  start without its config otherwise.
- **With `hosts`** it gets the variables of the sandbox's proxy, and `NODE_USE_ENV_PROXY=1`, without which
  Node ignores them. That was tried with Node 24 and 26.
- **Packages from `pip` or `npm` are not there.**

### Names in the SDK

Approved by the owner on 2026-12-26.

**`RunHost`** is a trait that the CLI implements and hands to the plugin:

| Method | What it does |
|---|---|
| `servo_home()`, `user_home()` | The two folders that names in a file start from |
| `outlook(RunRequest)` | What a run would have, without starting it: its mode, its model and whether that has a price, and whether there is a sandbox |
| `start(StartRun)` | Starts a new session |
| `send(SessionId, Input)` | Begins a run in a session that is there, and gives its `TurnId`. `busy` while the session is at work or waits for the owner |
| `status(SessionId, TurnId)` | Gives a `RunStatus`: how the run stands that began with the session, or else with that turn, what it cost, and the commits made in its checkout |
| `glance(SessionId)` | The same at a look, for the loop: working, waits for the owner, over, or gone |
| `stop(SessionId)` | Ends the run and everything it started |
| `ask_model(DecisionRequest)` | Asks the [dispatch](#dispatch) question, with no commands, and gives a `ModelAnswer`: the decision and what it cost |
| `gh(cwd)`, `github(cwd, gh, repository)` | The `gh` with the owner's login, and what reads a repository with it |
| `tell(title, line)` | Notifies the owner of something that belongs to no session |
| `sessions(cwd, since, known)` | The sessions of a folder that are open, changed since a time, or are among those named, for `session: { ends: true }` |
| `runner(line, cwd)` | The `Runner` that the first line of a script leads to: the program, its Homebrew package or its digest, and whether a sandbox will hold the script |
| `check(CheckScript)` | Runs a check script in its sandbox, and gives a `Checked`: what it printed, how it failed, that there is no network, or that its program is another one |
| `install_service()`, `remove_service()` | Adds or removes [the service](#the-service) |

**`ReadScope`** is what a sandbox lets a command read. `ExecutorContext::reads` is `Open`, the default, or `Only` with a list of paths.
`ExecutorFactory::enforces_read_scope()` says whether an executor holds to it, and is `false` unless the executor says otherwise. [The prototype](#what-an-interpreter-needs) needed nothing beyond a list of paths.

**`RunTerms`**, which a headless run already has, also goes with a message, as the optional `SendInput::terms`. `SendInput::beside` is what comes with it from
outside. A message with terms is refused as `busy` while anything is at work. The fields for this are all optional:

| Field | Meaning |
|---|---|
| `permissions` | The run's [permission mode](#permissions-of-a-run) |
| `ask_timeout_ms` | How long a question waits before it is refused |
| `max_active_ms` | How long the run may work, without the time it waits for the owner. `max_time_ms` counts that time too |
| `automation` | The automation whose run it is, with the item and the kind of trigger |
| `tells` | Which ends the owner is told of |

## Records

- **A session that an automation started** says so in its `session.created`, with the automation's
  name and the item's `id`. Lists show the name. A run in a session that was there says so with its message.
- **Each automation has a log**, `~/.servo/automations/log/<name>.jsonl`: every item, where it went
  and why, the session, how it ended, and what it cost. What an automation did itself is in it as `ignored`. It keeps the last 1,000 lines.
- **What a check knows** is in `checks/<name>.json`, apart from the state because it grows, and the notes of its script are in
  `checks/<name>/tmp/`.
- **`state.json`** in the same folder has what was approved, with the text of each script, the line, when runs worked, their
  commits and the tries for each branch, and the day's totals. Only one process writes it, under a lock in
  [`locks`](executors.md). When it is missing or damaged,
  every automation is off until the owner turns it on again. One that a later version of Servo wrote is
  left as it is, and nothing starts until that version runs again.

## Security

- **The model cannot make one alone.** The sandbox keeps commands from writing to Servo's home and the folders of
  launchd and systemd, also when the workspace holds them, and `automation propose` asks the owner.
- **Without a sandbox, as on Linux where bubblewrap cannot run, that is not so.** A command there can write these
  files, turn an automation on, or install a service of its own, as it can do anything else that the
  owner can. What is left is that the owner sees each run in the lists. The docs say this before
  they say how to turn one on there.
- **A run can send what it reads.** Its commands have the [network of any session](executors.md#macos-containment), open by default. A check script has none.
- **A run that a stranger can have a say in has no network** ([ADR-0149](../adr/0149-commands-read-servos-files-and-use-the-network.md)), by owner
  decision, whatever the owner's config allows. That is each run of an automation with `by: anyone` or a script with `hosts`, and each run
  whose item, or the issue or pull request that it is about, is by somebody who cannot write to the repository (`RunItem::by_stranger`), also when its words
  were left out, since the run could fetch them. `RunTerms::offline` carries it, so a run that goes on after a crash is held to it, its agents are too, and the network is back
  once the run is over. [`search`](web-search.md#privacy-and-security) and [`fetch`](web-pages.md#what-is-never-opened) are refused in it, and so is a call to an MCP server (`Command::has_network`). A person can still allow a command to run outside the sandbox. Where there is no sandbox, nothing holds a command to it.
- **What a stranger wrote is the main danger**: a comment, a web page that a script read, a commit
  message. It is marked, the sandbox and the owner's rules hold, only people who can write count by
  default, nothing allowed earlier carries over, and the day has a limit.
- **What a stranger had a say in stays so.** A later run in the same session has no network either, whoever its own item is by. Servo
  remembers the last 1,000 such sessions. The answer of such a run is passed on only to a run that has no network itself.
- **A `git` item names its commits by their hashes only**, because anyone can have written the messages. The run can read them with `git log`.
- **An answer carried from run to run** is marked as text that the owner did not write.
  `continue` keeps everything, which the docs name as the reason to prefer `new`
  for anything a stranger can reach.
- **With `auto`, a model stands where the owner would.** It can be wrong, and an item may be written to mislead it. It never sees the item, so it
  cannot tell that a command is what a stranger asked for, only that a stranger may have. The sandbox and the rules hold as before, and the docs advise `manual` with `by: anyone`.
- **Running as the owner on GitHub**: a run that comments or pushes does so with the owner's login.
  The docs say to add an `ask` rule for `gh` and `git push` where that should not happen unseen.

## Failure modes

| What happens | What Servo does |
|---|---|
| `cwd` is gone, or its project is no longer trusted | No run. The state says so, and the owner is told once |
| No model, or the key is locked in the keychain | The run fails at its start, and the owner is told |
| `gh` is missing or logged out | The automation says so and tries again every hour |
| No network | The check is tried again at its next time. It does not count as a failure of the script |
| The clock changes | A time that is skipped runs once. One that comes twice runs the first time |
| The service cannot be installed | `enable` fails and says why. `run` still works |
| The disk is nearly full | No run starts |
| A run's host crashes | The run is `failed` in the log, and its share of the day is given back but for what was spent |
| The session to go on in was deleted, or is held by another process | A new one is made, and the log says why |
| The model that dispatch needs is not there | The item goes to a new session |
| The model that reviews in `auto` stops answering during a run | Each command it would review is a question, for `on_ask` |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Memory of the service with 20 automations | At most 20 MB | End-to-end test |
| Processor use while it waits | At most 0.1% | End-to-end test |
| A time to its session's first request | p95 at most 5 seconds | End-to-end test |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F100`. Time comes from a
clock that the test moves.

| Area | Cases |
|---|---|
| File | Each key; a bad one; changed by hand while on; two automations with one script |
| Times | Each form; a day the clock changes; asleep over one time and over many, with `once` and `skip` |
| Checks | New, seen, and first items; 21 items; a script that imports a file of the project, reads the owner's home, and has a changed interpreter; a line that is not JSON; a timeout; 5 failures; `test` on each of these, and that nothing is marked as seen; a script that writes elsewhere, uses the network, and reads a secret, allowed and not |
| Ready-made | Each event of GitHub, from someone who can write and someone who cannot; a stranger's issue that a member labels; a run that comments, pushes to the branch it watches, and changes the files it watches; a commit of the owner's while a run waits for them; a session that pauses and one that ends; `gh` logged out; a branch, files, and a session that ends; a session of an automation starts nothing |
| A fix that fails | Back to its session, with each `goes_to`; that session deleted; a workflow; the third failure told and the next not started; a pass, a commit of the owner's, and one of a bot in between; a commit the owner makes in another checkout meanwhile; one that the run fetched; a rebase and an amend; two checks of one commit; two automations on one branch; a restart of the service |
| Where it goes | Each `goes_to`; dispatch to a session, to a new one, to none, and with an answer that is not allowed; an item that tells the dispatcher what to do; a session that is working, and one that waits for the owner; a session where the owner allowed something before; a session of the owner's with a looser mode |
| Nobody there | `wait` answered later, from the terminal and from a notification; `wait` that runs out; `refuse`; an agent that asks |
| Permissions | Each mode of the owner's without the key and with each value; a flagged command with `wait` and `refuse`; an item that says the owner allowed something; a push the owner asked for in an earlier run; a refusal from an earlier run; a project that asks for `manual`; a reviewer without a key or a price, and one that stops answering; the mode on the page |
| Limits | Each one; a day that five waiting runs and one more would pass; a run that waits over midnight, and what may still start then; an agent and a job that outlive the run; a turn after the run that nobody asked for; the eleventh in line; the sixth that waits; the 101st dispatch; a model with no price |
| Making one | Proposed and approved, saved, and refused; files that change while the page is open; a link; hidden characters; every setting on the page; a changed agent definition; without a sandbox; from an agent, from a run, and headless; a script that changed after approval |
| Service | Items in line through an update and a restart; a `state.json` that is missing, broken, or written twice; installed and removed; killed during a run and during a check; a restart; a second one; an update |

## Decisions

| Decision | Why |
|---|---|
| A script that the model can write is a trigger | The owner's choice. It covers whatever Servo does not ship |
| Wait or refuse is set for each automation | The owner's choice |
| New, continue, and dispatch | The owner's choice, dispatch included. A request with one fixed form of answer cannot be talked into more |
| `auto` only when the file says so | The owner's choice. [ADR-0104](../adr/0104-an-automation-can-use-auto.md) |
| Two more tries for a fix that fails | The owner's choice. The session that tried knows most, and a loop ends |
| No webhook yet | The owner's choice. Nothing listens for a call from outside |
| Files, not entries in config | A task is text, and one file can be read, shared, and kept in version control |
| Never from a project | A repository must not start work, or spend money, on the owner's machine |
| Nothing allowed earlier holds for a new item | What the owner allowed was for what they saw |
| A check reads almost nothing | It runs again and again with nobody there, and code it could import could be changed later |
| A run takes its agents and jobs with it | Its limits would otherwise end before its spending |
| An upgrade within one Homebrew package changes nothing | The owner's choice. Each upgrade would otherwise stop every check that uses Python |
| Changed means off | What runs without the owner has to be what the owner saw |
| `notify` is a command, and only in a run | The owner's choice. Letting `osascript` through the sandbox would open more of the system to every command, and in a session with its owner there is nothing to notify about |
| Limits have defaults and cannot be left out | Nobody watches |
| One service, only when needed | Checks need something that waits. [ADR-0083](../adr/0083-automations-run-from-a-small-service.md) |

## Out of scope

- **Webhooks**, parked by the owner. Checks and GitHub cover most of it by asking.
- **Automations that start each other**, and steps and branches in one. An automation can [start a workflow](#starting-a-workflow), which has both.
- **Running when the machine is off**, and more than one machine sharing automations.
- **A session that wakes itself.** That is [`wake --in`](wakes.md) for a time and a [goal](goals.md) for an end. [Loops](../ROADMAP.md) (`F176`) are parked.
