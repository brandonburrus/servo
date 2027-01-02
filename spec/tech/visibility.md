---
type: Technical Spec
title: Agent visibility
description: "The /diff, /cost, and /usage screens, the cost and line counts of the title line, terminal notifications, and the headless limit, structured answer, and unsaved session flags."
tags: [spec, tech, tui, cli, notifications]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Agent visibility

**Status**: Approved by the owner on 2026-12-22. The [headless flags](#headless-runs) are built (`F91`). So are [notifications](#notifications) (`F154`), and the system notification for a session that [nobody is attached to](detached-sessions.md#while-nobody-is-attached) (`F136`). [`/diff`](#diff), [`/cost`](#cost), and the figures of the [title line](#the-title-line) are built (`F125`), and so is [`/usage`](#usage) (`F26`) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F125`, `F154`, `F91`, `F26`) · **Decisions**: [ADR-0029](../adr/0029-publish-the-budgeting-plugin.md), [ADR-0034](../adr/0034-checkpoints-plugin.md), [ADR-0053](../adr/0053-discover-models-and-capabilities.md)

Once several agents run at once, the owner needs to see what changed, what it cost, and when
something needs them, without watching the terminal. This spec covers that, and the flags
that let a script do the same.

The owner approved the commands, flags, config keys, key bindings, and SDK names below. They approved a mock of `/diff` and `/cost` on
2026-12-26, with the changes to the earlier design that it lists.

## `/diff`

`/diff` (`S80`) opens a screen over the transcript that shows changed files. It never changes one.
The [design](../DESIGN.md#the-diff-screen) owns how it looks.

| Command | View | Compares |
|---|---|---|
| `/diff` | Last turn | The files when the last turn started, with when it ended, or with now while it runs |
| `/diff uncommitted` | Uncommitted | `HEAD` with the files now, new files included |
| `/diff session` | Session | The files before the session's first turn, with now |
| `/diff branch` | Branch | Where this branch left the default branch, with the files now |

`Tab` and `Shift+Tab` move between the views from inside. A line under their names says in
words what is compared, such as what the owner asked in the last turn.

- **"Last turn" is the last turn that ended or is running.** If it changed no files, the
  screen says so and names the key for the uncommitted view.
- **It shows what changed while the turn ran, whoever changed it.** That includes the owner's
  own edits, jobs, and agents working in the same checkout. The line about the view says so.
- **What git brings is not a change** in the turn and session views: commits that arrive by a pull,
  a merge, a rebase, or a branch switch. Commits made in the session, or by its agents, are, until
  they come back merged from a remote
  ([ADR-0163](../adr/0163-what-git-brings-is-not-a-change.md)).
- **An agent's own worktree is a row of its own**, below the files, for each agent that has
  one with changes. Enter goes into it, as one more level. No view of the session includes
  its files. The row is there until the agent's branch is gone.
- **The turn and session views need checkpoints.** With `checkpoints` off they are not
  offered, and `/diff` opens on uncommitted changes and says why. The other two, and the work of
  agents, need the `worktree` plugin in the same way. Outside a git checkout, or with neither
  plugin, there is nothing to show, and `/diff` says that. A file that is
  [too large](storage.md#writing-less) for a checkpoint is in neither view, and a turn that started
  with no room to keep the files has no turn view, which says so.
- **The branch view needs a default branch**: what `origin/HEAD` names, else `main`, else
  `master`. Without one it is not offered. In a repository with no commits, only the
  uncommitted view is, and every file is new.
- Ignored files are left out, as `git status` leaves them out.

### The screen

The files are listed with their status and line counts, grouped by folder, and the selected one
shows beside the list from 110 columns up. In a narrower terminal the list has the screen
first. Enter opens a file at full width, as a unified diff with syntax colors and line numbers.
In an open file, breadcrumbs on the top edge name the view, the agent, the file, and the change.

| Key | Does |
|---|---|
| `Up`, `Down`, and the [scrolling keys](surfaces.md#scroll-keys) | Move between files, or between lines in an open file |
| `Left`, `Right` | Previous and next file |
| `[`, `]` | Previous and next change |
| `/` | Find text in file names and changed lines |
| `Ctrl+R` | Take the view again |
| `Space` | Start or end a selection of lines |
| `c` | Comment on the line or selection |
| `s` | Send the comments to the prompt field |
| `e` | Open the file at this line in the editor, or from the list at its first change |
| `i` | Open the command that last changed the file in `/inspect`, over the screen |
| `Esc` | End a selection, back, then close |

- **What changed a file** is named above its lines: the description of the last command of the
  session that did, and when. A file that no command changed says that the owner or another
  program did. When the row that would say is gone from the history of `checkpoints`, or while
  a command that may have changed it still runs, nothing is said.
- **Changed lines have a tint**, green or red, where the terminal takes exact tones.
  `tui.diff_tint` turns it off ([config](config.md)). The signs and the dimmed removed lines
  stay either way.
- A binary file shows its size before and after. Binary is decided from the file's contents. A
  `.gitattributes` that marks a file as not to be compared is ignored, since the model could
  write one to hide a change.
- A file that a git filter handles, such as one in Git LFS, says so and shows no lines. The
  filter is a program, and is not run.
- A file over 1 MiB or 20,000 changed lines shows its counts and says that it is too large.
- The view is taken when the screen opens. If files change after that, the screen says so
  and `Ctrl+R` takes it again. It looks every two seconds, and never moves what is on screen by itself.
- Control characters and invisible or direction-changing characters in file contents and names
  are spelled out, as `/inspect` spells them, and never sent to the terminal.
- **A question that arrives while the screen is open** shows as a notice.
  `Esc` leads back to it. The screen holds every key, so nothing typed here can answer it.

### Comments

A comment is a note on one or more lines. Comments stay with the session until they are sent
or deleted, in memory only, and the file list shows how many each file has. One is written under
its last line, `c` on that line edits it, and saving it empty deletes it. The files are not
compared again while one is written.

`s` closes the screen and puts them in the prompt field as pasted text. Pasted text is never
read for `@` mentions, `#` references, `!`, or `/`, so a line of code or a file name cannot
attach a file, reference an issue, or run a command. Nothing is sent until the owner presses Enter:

```
src/parser.rs:90
> +    let t = lex(input).expect("lex");
Return the error instead of panicking.
```

Each quotes at most 20 lines, and one on an agent's own copy starts with the agent's name. If a
commented line has changed since, the comment keeps the text it was written about and says it may
be out of date. That is read from the file itself, when the view is taken and again when `s` is
pressed. Lines that only moved, and are in the file once, give the comment their new number. A line
that was removed is in no file, so nothing is said of it. In a view that does not show the line, the
comment is under the closest line before it and names its own.

### The editor

`e` runs `$VISUAL`, else `$EDITOR`, as `Ctrl+E` does today, with the same rule that it opens
between turns. The line is passed in the form the editor takes:

| Editor | Arguments |
|---|---|
| `vi`, `vim`, `nvim`, `nano`, `emacs` | `+<line> <file>` |
| `hx`, `zed` | `<file>:<line>` |
| `code`, `cursor` | `--goto <file>:<line>` |
| Any other | `<file>` |

The file is always an absolute path in an argument of its own, so a name such as `+q` is not
read as an option. A deleted file cannot be opened, and neither can one of an agent whose worktree
is gone. The source of the view says which folder its files are in (`ChangeSet::root`). The view is
taken again once the editor closes.

### Where changes come from

The screen belongs to the `tui` plugin, which knows nothing about git. Plugins contribute
views:

- **`checkpoints`** contributes the turn and session views, from the shadow repository it
  already keeps for `/undo`. Its restore points are taken around commands, so they miss edits
  made before a turn's first command and after its last. It therefore also takes a snapshot
  when a turn starts and when it ends, through the `TurnEnd` hook, and keeps the one of the
  session's first turn. These have
  their own refs, which `max_history` does not drop: the session's start, and the start and
  end of the latest turn. The first request does not wait for the snapshot at the start, and the
  first command does. A turn that Servo did not see end, after a crash, is compared with
  the files now, and the screen says so. Its restore points also say which command changed a file.
- **`worktree`** contributes the uncommitted and branch views and the work of agents, since it is
  the plugin that runs git. It writes what it compares to a repository of its own in the
  session's folder, which borrows the checkout's objects and goes when the session ends.

**The checkout's configuration is not trusted to run anything.** Every git command for these
views turns off external diff programs, text conversion, hooks, the file-system monitor, and
every configured filter, fetches nothing, ignores what is inside submodules, and never writes
the owner's index.

## `/cost`

`/cost` (`S74`) opens a screen with what this session and everything below it has spent. The
[design](../DESIGN.md#the-cost-screen) owns how it looks.

| View | Rows | Beside a row |
|---|---|---|
| By agent | The session itself, then each agent under the one that started it, each with its own cost | An agent's task, its cost with the agents it started, and its models |
| By message | Each message of the owner's, with the work of agents for it | Who worked on it, when several did |
| By model | The most expensive first, one with no known price before it | The same |

- **`Whole session` is the first row of each view**, and where the cursor starts.
- **Every row has** what the money went on (output, cache reads, cache writes, new input, and what a
  provider like [Copilot](copilot.md#cost) charged without a breakdown), its
  tokens, the share of its input that came from the cache, and what the cache saved.
- **Limits** show what is used of each one that is set: the session's in `Whole session`, and one
  an agent was started with in that agent's row. From 80% they take the warning tone.
- **Cache savings** are what the cached input would have cost at the plain input price, less
  what it did cost, writes included. A negative figure is shown as such.
- **An agent works for the message that was the last one when it was told.** One that is told more
  later counts for the later message from then on.
- **`Enter` goes on to [`/inspect`](surfaces.md)** on its `Cost & time` view, at the message or inside
  the agent. A model has no place there. Where the details are not beside the list, the first
  `Enter` shows them.
- The figures come from the `budgeting` plugin and match `servo usage --session` for each session,
  except where a price is missing. There `servo usage` gives the part it can price. With it
  disabled, `/cost` says that the plugin is needed.
- The screen asks again a second after each answer. A row keeps its cursor when others appear.

**A model with no known price makes the total unknown.** A partial sum would look like the
real cost, so none is given. Priced rows still show their cost. Requests, tokens, and the cache
rate are still given, and savings are not. Every model without a price is named, with
https://getservo.dev/reference/configuration/models/#pricing. A price of `0` is a known price.
A log that cannot be read makes the total unknown too, and is named.

## `/usage`

The owner approved this on 2026-12-24, and a mock of it with days and periods on 2026-12-27.

`/cost` is about this session and what limits it. `/usage` (`S330`) is about what was used over time. The
[design](../DESIGN.md#the-usage-screen) owns how it looks.

- **`Tab` changes the scope**: `This session`, where it opens, `This project`, and `All sessions`. A project is what
  `servo usage --here` counts. Agents are in each scope, so this session has the total of `/cost`.
- **A table has** the requests, the tokens in and out, the share of the input from the cache, and the cost of each
  model and in total. The most expensive model is first, after those without a known price. As in `/cost` a review
  is no request, and the share is cached input over all input, rounded down.
- **This project and all sessions also have days**, those of UTC, the latest first. `Enter` on a day shows its models, and on
  a model its days. On this session `Enter` goes on to `/cost`, by model when it is on one.
- **`Left` and `Right` choose the period**: the last 7 days, the last 30 days (where it opens), or all time.
  `/usage --since <date>` opens on all sessions with that date as one more period.
- **Logs are read in the background**, with a count while it goes on. `Esc` stops it and goes back to this session.
  Each scope is read once and kept until the screen closes. Nothing is asked of a provider.
- **An unknown price** gives this session no total, as in `/cost`. The other scopes give the part that is known as
  `At least $70.56`, since one such model would otherwise hide the total for good. The model is named, with where to set a price.
- **What is not counted is said**: sessions that cannot be read, by ID, and for a project how many have no folder any
  more to tell their project by.

- **A note says how much is an estimate**, because [requests were cut off](usage-records.md#how-it-is-shown).

**Deleted sessions are counted**, in this project and in all sessions, and the line above the table says how many:
`212 sessions and 38 deleted ones, agents included`. [Usage records](usage-records.md#usage-that-outlives-its-session) has what is kept of them.

This session uses `SessionDriver::spending_report`, asked again as for `/cost`. The other scopes ask the library:

```rust
// on SessionLibrary; dropping the stream ends the reading
async fn usage(&self, query: UsageQuery) -> Result<UsageStream>;   // a stream of Result<UsageNews>

pub struct UsageQuery { pub project: Option<PathBuf> }             // None: every session
pub enum UsageNews { Read { done: usize, of: usize }, Report(UsageReport) }
pub struct UsageReport { pub sessions: usize, pub rows: Vec<UsageRow>, pub unread: Vec<Skipped>, pub unplaced: usize }
pub struct UsageRow { pub day: String, pub model: String, pub turns: u64, pub requests: u64, pub usage: Usage, pub cost: Option<u64> }
```

The `servo` binary answers it with the report behind `servo usage`, at the prices of the project or else of the folder it
runs in. With the `budgeting` plugin off it refuses, and names the plugin.

## The title line

The right side of the title line ends with the cost:

```
~/servo ⤷ servo-parser                                      24% context  $1.84
```

- **Cost** is the tree's, as `/cost` totals it. It is left out before the first priced reply,
  when any model used has no known price, and with `budgeting` disabled. It takes the warning
  tone at 80% of a cost limit. It is asked for after each reply, and every two seconds while
  agents work.
- **Line counts** are the session view's added and removed lines, for a template that shows
  them. They are left out when nothing changed or when that view is not available. They are
  counted again after each command, and only while a line shows them.
- They are the values `cost`, `diff.added`, `diff.removed`, and `diff.files` of the
  [title line and the status line](title-and-status-rows.md).
- **A turn closes with its own** ([DESIGN](../DESIGN.md#the-readout)): the lines that it changed, and what its
  messages cost as `/cost` has it by message. That goes on growing while an agent works for
  them. A turn that a resumed session shows has its cost too, and no line counts.
- Money is written in cents, since it is read at a glance. `/cost` has the rest.

## Notifications

Servo can tell the owner that something happened while they are in another window.

```jsonc
"tui": {
  "notifications": {
    "method": "auto",                                   // "auto", "bell", or "off"
    "on": ["needs_you", "error", "finished"],
    "min_work_s": 30
  }
}
```

The keys are user-only. [Detached sessions](detached-sessions.md#while-nobody-is-attached) add one more,
`detached`, for a session that nobody is attached to.

A terminal sends them for the session it shows. The
[system notification](detached-sessions.md#while-nobody-is-attached) for a session that nobody is attached
to has the same events, delays, and wording, and follows `on` and `min_work_s` too. A host sends that only
while no terminal shows its session, so the owner is told of a thing once. `method` is the terminal's alone.

| Event | Fires when |
|---|---|
| `needs_you` | A question or a permission request waits for an answer, from this session or an agent, or a sandbox rerun from this session. An agent's sandbox rerun never waits: the headless policy answers it ([subagents](subagents.md)). Also a keychain that has been locked for two seconds while something reads it |
| `error` | A turn fails, or a limit or a hook fault stops it |
| `finished` | The session is idle, no agent is live, no wake is armed, and every result has been read, and either an agent ran or the work took at least `min_work_s` |

- **Core decides them all, and says so with `session.attention`**
  ([protocols](protocols.md#event-schema)). A surface turns it into a notification. It is sent
  even when the terminal is in front or the work was short, with how long the work took and how many
  agents ended during it. The surface applies the rules about focus and `min_work_s`.
- **Work counts from the last thing the owner asked for**: a message to the session or to one of its
  agents, or an agent they started. A message counts from when it was sent, once it has been read, so
  one that is taken back does not. What the model tells its agents does not count.
- **The session that the owner has open sends them**, also when it is an agent's own, opened by its ID.
- **`finished` is one event for turns and agents.** A turn that ends while agents still run is
  not the end of the work, and neither is the last agent ending, because its result starts
  another turn. Waiting for all of it gives one notification, at the end. Work whose last turn ended
  in an error gives `error` alone.
- **Each terminal goes by its own focus.** One in the background tells the owner also of a session that
  another terminal shows in front, because neither knows of the other.
- **Only when the terminal is not in front.** Servo asks the terminal to report when it gains
  and loses focus. Terminals report only changes, so in one known to support this (Ghostty,
  kitty, WezTerm, and iTerm2) the owner counts as present until the first report. Anywhere
  else, the owner counts as away after 30 seconds without a key, until a report arrives.
- Focus reports are turned off again on exit, after a panic, and while an editor is open.
- **One at a time.** The first event is sent at once. Others within the next five seconds wait
  and become one, which names a question if there is one. A question already notified is not
  repeated.
- **Nothing for what the owner did**: an interrupted turn, a stopped agent, or a command typed
  with `!`.
- **What it says:** the session's title, and one fixed line: `Needs you: permission`,
  `Needs you: question`, `Needs you: keychain`, `Needs you: Auto-Merge is paused`, `Stopped: error`, `Finished in 4m 12s`, or
  `Auto-Merge merged a pull request`. A
  sandbox rerun counts as permission. It can show on a locked screen, so it never holds a command, a
  question, or an answer. The title is redacted, has control and invisible characters removed, and is
  cut to 80 characters.
- Headless runs send none. The `turn_end` and `permission_request` hooks already let a script
  pass the news on, to a phone for example.

### How it is sent

With `auto`, Servo uses the first that applies:

| Terminal | Sequence |
|---|---|
| kitty | OSC 99, with title and body |
| Ghostty, WezTerm | OSC 777, with title and body |
| iTerm2 | OSC 9, one line: the fixed line, then the title |
| tmux, or anything else | The bell |

A terminal is recognized by `TERM`, which also arrives over SSH, and otherwise by `TERM_PROGRAM`, which
a terminal can inherit from the one it was started in. It is never asked, because the reply would arrive as typed characters. tmux
drops these sequences unless it is set to pass them through, and it shows a bell in its own
way, so the bell is used there. An OSC 9 message never starts with a digit and a semicolon,
which terminals read as a progress report. A semicolon in a title becomes a comma in OSC 777, where it
would end the title.

With no terminal attached, [detached sessions](detached-sessions.md#while-nobody-is-attached) says
how the owner is told, and the [Mac app](mac-app.md#notifications) has notifications of its own. A
command-line program cannot send them under its own name.

## Headless runs

### Limits

`servo run` takes `--max-requests <n>`, `--max-tokens <n>`, and `--max-cost <usd>`, with the
meaning they have on [`agent start`](subagents.md#the-agent-command). Giving one twice exits
`2`.

- They cover what **this run** spends, its agents included. On a resumed session, what came
  before does not count, so a log of it that cannot be read does not stop the run.
- Limits from config still apply, and the first one reached stops the run, with exit code `4`.
  With `--agent`, a flag replaces the definition's limit of the same kind.
- They need the `budgeting` plugin, and are refused without it. `--max-cost` is refused when
  the run's model has no known price, with the same link as `/cost`, once a models.dev catalog
  that is due to be fetched has been. If an agent then uses such a model, that request is
  stopped, as a configured cost limit does today.
- Requests are exact. Tokens and cost can pass a limit by what the requests in flight use, as
  configured ones can. The request for a session's title counts toward tokens and cost and is not a request, and a `servo run` that
  the model starts has limits of its own.

### Structured answers

`--output-schema <file>` makes the answer JSON that fits a JSON Schema. `-` reads the schema
from standard input, when the task does not come from there.

- **Only where the provider enforces it.** The schema goes with every request in the
  provider's own form, in strict mode, under the name `answer`. The run is refused before
  anything is stored or sent when the model is known not to support it, and also when nothing
  says whether it does. A declaration in `capabilities.request_params` decides, and where there is
  none, one yes from the endpoint's saved model list or the models.dev catalog
  ([ADR-0053](../adr/0053-discover-models-and-capabilities.md)). The refusal names that key,
  where the owner can add `response_format`. When a fact is missing and the catalog is due to
  be fetched, the run waits for it once, so a first run on a new machine is not refused for
  nothing.
- **The last turn's answer is the result.** A run can hold several turns, because an agent's
  result or a job's wake starts one. The schema goes with every request, so earlier answers fit
  it too, but only the last one is checked and printed, once the run is over.
- **Servo checks the answer anyway**, since a gateway can accept a schema and ignore it. An
  answer that does not fit, a refusal, a cut-off answer, or none ends the run with exit code
  `6`, and stderr has the reasons and then the answer. With `--json` the answer is in
  `run.result` instead. There is no second try. A run that ends
  `1`, `3`, `4`, or `5` is not checked, so exit `0` always means that a fitting answer was printed.
  When it could not be written to standard output, the run exits `1`.
- **Standard output holds only the JSON**, as the model wrote it. Control and direction
  characters are written as JSON escapes, so a terminal does not act on them. `--json` leaves
  out the `model.delta` events that have text, since a reply is redacted once it is whole.
- **`run.result` is the last event** of the log and of `--json`, whatever else is still at work: `valid`, then `value`, or
  `errors`, a list of a path and a message, and the `answer`
  ([protocols](protocols.md#event-schema)). The log has it so that
  [`servo session wait`](detached-sessions.md#waiting-from-a-script) can give it later.
- It replaces a `response_format` from config for this run. It does not apply to agents.
- A schema that is not valid, uses a feature Servo's checker does not know, or refers to
  another file or address exits `2`. Servo loads nothing a schema names. A provider's strict
  mode can accept less than JSON Schema does, such as requiring every property. When it rejects
  the schema, the run exits `2` with the provider's message: a 400 or 422 before any reply of
  this run that mentions `response_format` or `schema`.
- The check has bounds, so that neither the model nor a schema from somewhere else can hang it:
  a schema of at most 256 KiB, an answer that nests at most 64 levels, and 10 seconds.
- **Secrets.** A schema that has a secret Servo knows exits `2`, because it would be sent and
  logged as it is. An answer that had one does not fit, and is shown and logged redacted. A
  secret counts in any spelling JSON has for it, such as `\u0061` for `a`.
- The keys of the schema are sent in alphabetical order, because Servo sorts JSON to keep
  requests byte-identical. A model that should reason before it answers needs property names
  that sort that way.

### Runs that are not saved

`servo run --no-session` keeps no session, however the run ends.

- **While it runs**, the session is an ordinary one in the session store, with a file `unsaved`
  that names the run's top session. Its agents' sessions have the same mark. The sandbox
  protects them, limits read them, and a lock shows that the run is live, all as for others.
- **Nobody else sees it.** It is in no list and no total of `servo usage` ([what it used is
  counted](usage-records.md#usage-that-outlives-its-session) once it has ended), and its id cannot be
  resumed, forked, renamed, or inspected. It asks for no title. What it works in still counts as
  in use: `/worktree` names it there while it is live, and its worktree is not removed under
  it. `--no-session` is refused with `--resume`.
- **When it ends**, `servo run` deletes the session and those of its agents. If that fails, a
  warning says so and the exit code stays. A session that left the store but was not deleted
  whole does not keep the others.
- **A run cut off by a crash or a second interrupt** is deleted by the next `servo` a person
  starts in a terminal or with `servo run`, before that one opens anything. Whether a run is
  over is judged by the lock of its top session alone, because an agent that has ended holds
  none while the run goes on. What the run left running is stopped first, as a resume would,
  and a process that could not be confirmed stopped is named.
- **How one is deleted**: its directory moves to `<servo home>/deleted/`, the top session's
  last, and what Servo wrote is removed there before the scratch files. A command can lock one
  of those, and then only that is left, with a warning. What a crash leaves in that folder goes
  at the next start.
- **Work in git stays.** The worktree the run itself is in stays with its branch. An agent's
  goes as it does at the end of [any session](subagents.md#worktrees): the worktree is removed
  and a branch with commits is kept. An ignored file, or work that could not be committed,
  keeps the worktree, which is then named on stderr. The ref to the commit an agent
  [started from](subagents.md#worktrees) goes when a branch, a tag, or a remote's
  branch has that commit. It is kept and named when nothing else does, since the commit then
  has the only copy of changes the owner had not committed.
- The diagnostic log and any telemetry the owner turned on are written as always.

## SDK additions

```rust
pub trait ChangeSource: Send + Sync {
    fn id(&self) -> &str;
    async fn views(&self, session: &dyn SessionOps) -> Vec<ChangeView>;      // to offer now
    async fn has(&self, session: &dyn SessionOps, view: &ChangeView) -> bool; // also an agent's
    async fn files(&self, session: &dyn SessionOps, view: &ChangeView) -> Result<ChangeSet>;
    async fn hunks(&self, session: &dyn SessionOps, set: &ChangeSet, file: usize, around: u32) -> Result<FileDiff>;
    async fn causes(&self, session: &dyn SessionOps, paths: &[String])       // oldest first
        -> Option<Vec<Option<Vec<ChangeCause>>>>;                            // None: not known
    async fn commands(&self, session: &dyn SessionOps, calls: &[String]) -> Result<Vec<ChangeSet>>; // a set for each that changed a file
}
pub enum ChangeView { Turn, OneTurn { turn_id: TurnId }, Command { call: String }, Session, Uncommitted, Branch, Commit { id: String }, Agent { id: String } } // OneTurn: the last two turns. Neither it, Command, nor Commit is in a list
pub struct ChangeSet { pub view: ChangeView, pub about: String, pub files: Vec<ChangedFile>, pub notes: Vec<String> }
pub struct ChangedFile {
    pub path: String, pub renamed_from: Option<String>,
    pub status: ChangeStatus,                            // Added, Modified, Deleted, Renamed
    pub counts: Option<LineCounts>,                      // None: binary, filtered
    pub sizes: (Option<u64>, Option<u64>),
    pub content: (Option<String>, Option<String>),       // what the source calls each side
    pub filtered: bool,
    pub causes: Option<Vec<ChangeCause>>,
}
pub struct ChangeCause { pub label: String, pub at_ms: u64, pub call: Option<String> } // no label: no command
pub enum FileDiff { Hunks { hunks: Vec<Hunk> }, Binary, Filtered, TooLarge }

pub trait SpendingSource: Send + Sync {
    fn id(&self) -> &str;
    async fn report(&self, session: &dyn SessionOps) -> Result<SpendingReport>;
}
pub struct SpendingReport {
    pub entries: Vec<SpendingEntry>, pub limits: Vec<SpendingLimit>,
    pub sessions: Vec<SpendingSession>,                  // the session first, each other after the one above it
    pub messages: Vec<SpendingMessage>,                  // those the entries name
    pub unpriced_models: Vec<String>, pub unreadable: Vec<SessionId>,
}
pub struct SpendingEntry {                               // one session, message, model, and purpose
    pub session: SessionId, pub message: Option<MsgId>, pub model: String, pub purpose: Option<String>,
    pub requests: u64, pub usage: Usage, pub cost: Option<SpendingCost>, // None: no known price
}
pub struct SpendingCost { pub input: u64, pub cache_reads: u64, pub cache_writes: u64, pub output: u64, pub charged: u64, pub saved: i64 }
pub struct SpendingLimit { pub session: SessionId, pub kind: SpendingLimitKind, pub used: Option<u64>, pub limit: u64 }
pub enum SpendingLimitKind { Cost, Requests, Tokens, Turns }
pub struct SpendingSession { pub id: SessionId, pub above: Option<SessionId>, pub label: String, pub task: String }
pub struct SpendingMessage { pub id: MsgId, pub text: String }
```

- `Registry::change_source` registers one, and each view is given by the first source that has it.
  `changes::git` compares two trees for a source that has them in a git repository.
- **What each command changed** is what differs between its restore point and the state before it. `checkpoints` answers for the commands that `/undo` can
  go back to (`max_history`, 50 by default), with two runs of git for all of them, and waits until the files are kept as the last one left them. A command whose files git has pruned is left out, and so are two calls with the same id. A surface reads it
  with `command_changes`, or `changes.commands` over a connection.
- A surface reads them with `change_views`, `changes`, and `file_changes` of `SessionDriver`, and over a
  [connection](detached-sessions.md) with `changes.views`, `changes`, `changes.file`, and `changes.content`, which has the whole of one file as it was `before`
  or `after`, in parts of 2 MiB, also when it is no text. All of them
  answer while a turn runs. A set that comes back from a surface is checked: a name in it that
  git did not give never reaches git. Three unchanged lines come before and after each change, or as many as
  `around` says, up to the whole file for a surface that folds them itself.
- `Registry::service::<dyn SpendingSource>` registers the one that keeps count.
  A surface reads it with `spending_report` of `SessionDriver`, and over a connection with `spending`.
  `spending_totals` and `spending.totals` give `SpendingTotals`, its sums alone (`cost`, `cost_limit`, and `messages`), which
  stay small in a long session. The terminal asks for them after each reply.
  Money is in trillionths of a dollar, and `Pricing::spending_of` splits what a reply cost.
- `Browser::view` is the view a page to look through opens on, which is how `/inspect cost` does.
- `Palette::tint(role)` gives the fill of a changed line, and `Presentation::diff_tint` says whether to draw it.
- A source that cannot give a view returns an error with a reason the screen shows. `notes`
  carries what the screen says once, such as a turn whose end was not seen.
- A run takes three options: `OpenOptions` has its limits and an output schema, and
  `CreateOpts::unsaved` is only for a new session.

- `Presentation` has `notifications: Notifications`: `method` (`NotifyMethod`), `needs_you`, `error`,
  `finished`, and `min_work_s`. `Notifications::notice` gives the `OwnerNotice` that an event is worth.

Each is additive, and every struct and enum is open to new fields and variants.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| `/diff` opens on 200 changed files | At most 300 ms | End-to-end test on a generated repository |
| Counting lines after a command | Never delays the next request; at most 100 ms of background work on this repository | In-process test |
| `/cost` opens with 50 agents | At most 100 ms | In-process test |

## Failure modes

| Failure | What happens |
|---|---|
| git is missing or fails | The view says why. Title counts are left out |
| A restore point is damaged | The turn and session views say so. The others work |
| The editor cannot start | The screen stays, with the reason and the file's path |
| A log in the tree cannot be read | `/cost` names the session and shows the total as unknown |
| The terminal ignores the sequence | Nothing is shown. `method: "bell"` is the way out, and the docs say so |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F125`, `F154`, `F91`, and `S330`.

| Area | Cases |
|---|---|
| `/diff` | Each view; a turn with no changes; a running turn; edits between turns, before a turn's first command, and after its last; a turn with more changes than `max_history`; new, deleted, renamed, binary, filtered, and large files; each plugin off; no commits; outside a checkout; a question that arrives; an agent's own copy; the command that changed a file |
| Hostile repository | A configured filter, external diff, and text conversion never run; `* -diff` hides nothing; escape sequences and direction overrides in contents and names are spelled out |
| Diff actions | Comments on one line and several; a quoted `@path` attaches nothing and a file named `!x` runs nothing; nothing sent without Enter; a line that changed since; the editor's line forms; a file named `+q`; the editor during a turn |
| `/cost` | Agents and models; limits; savings; an unpriced model anywhere in the tree gives `Unknown` and the link; a price of zero; `budgeting` off |
| `/usage` | This session with an agent; a project and all sessions; into a model and back; on to `/cost`; `--since` and a bad argument |
| Title line | Each figure alone and together; narrow rows; an unpriced model; near a limit |
| Notifications | Each event; one `finished` after agents, and none while one runs; in front, away, and before any focus report; several at once; each terminal's sequence; tmux; nothing from a command or an answer in the text; focus reports off after a panic |
| Headless | Each limit, on a new and a resumed session and with agents; an unpriced model |
| Structured | A fit, a misfit, a refusal; a run with several turns; unsupported and unknown models; a bad schema; one the provider rejects; `--json` |
| Unsaved | Nothing left after success, failure, an interrupt, and a crash; a live one is not deleted by another `servo`; not listed; agents; the worktree stays; what an agent started from |

## Decisions

| Decision | Why |
|---|---|
| `/diff` opens on the last turn | It answers what the model just did |
| An agent's own worktree is a row, and in no view | Its work is not in the owner's folder yet, and would otherwise be missing |
| A snapshot at each end of a turn | Restore points are taken around commands, and miss an edit before the first and after the last |
| An unknown price gives no total | A partial total reads as the real one. Over many sessions `/usage` says `At least` instead |
| Notifications go through the terminal | They work over SSH and return the owner to the right tab |
| Structured answers need provider support | A guarantee, not a request |
| The same limit flags as agents | "Turn" already means the owner's whole prompt and answer |

## Out of scope

- **Changing files from `/diff`.** Accept and reject come with `F115`.
- **Built-in alerts to a phone or chat.** A hook runs the owner's script.
- **A budget over several sessions.** [`/usage`](#usage) shows what they cost and limits nothing.
