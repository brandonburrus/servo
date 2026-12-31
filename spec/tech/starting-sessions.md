---
type: Technical Spec
title: Starting and resuming sessions
description: "Start options: resuming from bare servo with -r, sessions found from anywhere in a checkout, --cwd, model and worktree flags for the terminal, what happens when a session's folder is gone, and further options such as --read-only, --fork, and --simple."
tags: [spec, tech, sessions, cli]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Starting and resuming sessions

**Status**: Approved by the owner on 2026-12-24, and `session.read_only` on 2026-12-25; built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F169`, `F172`) · **Decisions**: [ADR-0092](../adr/0092-a-session-is-found-from-its-checkout.md), [ADR-0093](../adr/0093-a-run-can-be-trusted-without-saving-it.md), [ADR-0094](../adr/0094-a-closed-session-can-be-moved.md)

`servo run` can continue a session, choose a model, and make a worktree. Plain `servo` can do none
of these when it starts, and neither can work in a folder other than the one it was typed in. This
spec gives both the same start options.

## Commands

```
servo [-r|--resume [SESSION]] [-m|--model M] [--effort LEVEL] [--permissions MODE]
      [--worktree[=NAME] | --no-worktree] [-p|--prompt TEXT]
servo run -r|--resume [ID] <task|->
servo --cwd DIR [command]
servo run --cwd DIR <task|->
servo run --max-time TIME <task|->
servo session move ID DIR
```

```sh
servo -r                                  # a running session, or the latest one
servo -r 01MAN5                           # one session, by the start of its ID
servo -r "rate limiter" -m openai/gpt-5   # by its title, on another model
servo run -r 01MAN5 "now run the tests"
servo --cwd ../api doctor
servo -p "/review the last commit"         # opens the terminal and sends it
servo run --max-time 30m "fix the flaky test"
servo session move 01MAN5 ~/code/new-name
```

## Resuming

**There is one operation with two spellings.** `servo -r` and `servo session resume` take the same argument,
find the same session, and take the same flags. `resume` is the documented name. Joining a session that is
running is [a part of it](detached-sessions.md#leaving-and-coming-back) and has no command of its own.

- **An ID or the start of one matches in either case**, here and in every other command that takes one.
- **On plain `servo`** the word after `-r` is always the session, since no command can follow it. It is
  an ID, the start of one, or words from a title, matched as `/resume` matches them and in the same
  sessions: those of the repository with all of its worktrees. Words that fit several exit `2` and list
  up to 10 of them with their folders and count the rest. Words that fit none exit `2`, and so does an empty value,
  which is a variable that was not set.
- **On `servo run`** the word after `-r` may be the task, so the number of words decides:

| Typed | Session | Task |
|---|---|---|
| `run -r "task"` | The latest | `task` |
| `run -r ID "task"` | `ID` | `task` |
| `run -r=ID "task"` | `ID` | `task` |
| `run "task" -r` | The latest | `task` |
| `run -r -q ID "task"` | Refused: an ID stands right after `-r` | |
| `run -r ID` | Refused: the task was forgotten | |

- **The last row is a guard.** With a `-r` that has no `=`, a single word that looks like an ID is refused
  with exit code `2`. Otherwise it would be sent to the model as a prompt. It looks like one when it
  starts with `01`, has six characters or more, and has only the letters and digits that IDs use, in
  either case. Without `-r`, or with `-r=ID`, nothing is checked. The hint says how to send such a word anyway: pipe it to
  `servo run -r -`.
- **Titles are not matched on `servo run`**, so a script never continues a session by a guess.
- **`--permissions`, `-m`, and `--effort` apply to the resumed session**, and are stored with it as
  `servo run` does. `--worktree` is refused, since a session keeps its folder.

### Which session is taken without an ID

It is the latest one that a person started in this **checkout**. A session belongs to the checkout when
the nearest folder that holds `.git`, looking up from the session's folder, is the same as from this one.
Trust finds a project's root the same way.

- **A linked worktree and a submodule are checkouts of their own**, also when they are inside this one.
  A run never continues in files the owner is not looking at. The pickers, `/resume` and
  [`/sessions`](sessions-screen.md), do show the other worktrees, because the owner sees the
  folder before choosing.
- Outside Git it is this folder alone.
- `servo session ls` covers every worktree of the repository, with a `DIR` column when a session is in another
  one, and lists agents' sessions too, which are never taken without an ID.
- An [archived](session-library.md#archiving) session is passed over.
- **A [running](detached-sessions.md#leaving-and-coming-back) session comes first** in the terminal: one of this
  checkout, or else one of another worktree, since Servo's own worktrees are where a detached session often works.
  It asks when there are several. The latest saved one of another worktree is taken only when this checkout has
  none. `servo run -r` never asks. It takes the latest, and is refused
  when that one is running, naming `servo session resume` and `servo session stop`.
- The session runs in its own stored folder, not in the one the command was typed in.

### When the folder is gone

A session whose folder no longer exists cannot be continued, and no request is sent for it.

- **By ID or title** it is refused with exit code `2`, naming the folder. The hint says to put it back, or to use
  [`servo session move`](#moving-a-session).
- **Without an ID** it is not considered, since it belongs to no checkout. When nothing is left, the hint
  names `servo session ls --all`, which still lists it.
- **In the terminal**, `/resume` and `/sessions` say the same in a line and stay where they are. A
  [preview](sessions-screen.md#preview) shows its last messages and takes none.

### Moving a session

`servo session move <id> <dir>` gives a stored session another folder, for a project that was renamed or moved
([ADR-0094](../adr/0094-a-closed-session-can-be-moved.md)). It prints `Moved <id> from <old> to <new>`.

- **`<id>`** is an ID or the start of one, never a title. **`<dir>`** is any folder that exists, stored with its links
  resolved. It need not be the same repository, because a new clone is a common case. The same folder says so and exits `0`.
- **It is refused with exit code `2`** when a process has the session or one of its agents open, for an agent's own session, and when
  commands that a killed Servo left behind cannot be settled.
- **No file is moved.** Config, trust, and the sandbox of the new folder apply from the next resume.
- **Agents move with it.** Each one whose folder is the old one or inside it gets `session.moved` in its own log, for the same place under
  the new one. One whose place does not exist there stays as it is and is named in the output.
- **An agent is continued in the new place too.** Where it works is in its parent's `agent.queued`, which is not rewritten, so a `cwd` or
  `worktree.source` there that is at or below the `from` of a later move of the parent is read as the same place under its `to`. An agent with
  a worktree then goes on from its branch. A new clone that does not have the branch refuses it, naming the branch.
- **The locks of the session and its agents are held until the last write.** Agents are written first and the session last, so after a crash
  the same command finishes the move. It passes over an agent whose last move is already this one.
- **The session's permission answers are dropped**, as for a [fork](permissions.md#what-a-session-remembers), since they were given for other
  files. Its mode stays.
- **The model is told once**, with the next message, that its folder changed from one to the other. Instruction files that it was
  shown before the move are shown again.
- **`/undo` starts over in the new folder**, or it could write the old folder's files over the new ones. The `checkpoints` plugin records which
  checkout its history is of, and in any other one the first snapshot is a new baseline, with no restore point. A history that names none is of
  the folder in `session.created`.
- **A fork starts from the present folder of its source**, also one made at a turn from before the move, and its model is told as well.
- **A move is not activity**, as a rename is not, so it does not make an old session the latest one.
- **Refused from a `bash` call**, and left out of the agent's help.

## `--cwd`

Servo acts as if it had been started in that folder. Config, trust, skills, instructions, the sandbox,
worktrees, and finding a session all follow. A session started there stores the folder with links
resolved, as one started after `cd` does.

- **It stands before any command**, as `-c` does, and is also taken after `run`. Giving it twice is
  refused.
- **With `-r` and no ID**, it chooses whose latest session continues. **To continue a named session** it is
  refused with exit code `2`, since that one has a folder already. This holds for `-r`, `run -r`, and
  `session resume`. Other commands that take an ID, such as `session rename`, are not changed by it.
- **Every other path is still found from the folder of the shell**: those of `--attach`,
  `--output-schema`, and any flag added later, and a relative `SERVO_HOME` or `SERVO_CONFIG`. `Tab`
  completes a path there. More important, a relative `SERVO_HOME` would otherwise read the user's config
  and trust from inside the other project.
- A path that is missing, or is not a folder, exits `2`.
- **There is no short form.** `-C` would be one key away from `-c`, which sets config.
- **It is refused from a `bash` call**, before a command and after `run`, for the model of a session and its agents alike.
  As for `-c`, nothing else is read first. It is left out of the agent's help. An agent that has to work elsewhere uses `cd`,
  which the [permission check](permissions.md) follows.
- **Permission entries hold with it too**, since a command can unset `SERVO_BASH`. The check reads `servo --cwd DIR run` as
  `servo run` in that folder, so `"servo run": "deny"` is not passed by, and it holds the folder against `read` rules.

## Choosing at the start

Plain `servo` takes `-m`, `--effort` (or `--thinking`), `--worktree[=NAME]`, and `--no-worktree` with
the meaning they have on `servo run`. They are about the session it opens: `/new` goes back to config,
as it does for `--permissions`.

### What the SDK gains

These carry the choices to a frontend, and all of them add to what is there:

- `FrontendStart.effort` and `FrontendStart.worktree`, beside the `model` it has.
- `FrontendStart.prompt`, an `Option<String>`: a line for the surface to submit as if typed, for [`--prompt`](#--prompt). `task` stays what it is, text
  that goes to the model as it stands.
- `Opened.notes`: what to tell the owner about where a session works, such as the worktree made for it. Nothing is wrong,
  so they are not `warnings`.
- The module `resume`, with the title matcher and the search for a checkout. The CLI and `/resume` both use it, so the
  same words name the same session in both.
- `FOLDER_MOVED_NOTE`, the opening words of the developer message that tells the model its session was
  [moved](#moving-a-session). A plugin that remembers what the model was shown starts again from there, as
  `context-files` does.

## `--prompt`

`servo -p TEXT`, or `--prompt TEXT`, opens the terminal and sends the text.

- **It is as if the owner had typed it in the prompt field and pressed `Enter`.** So `/name` runs a slash command, `!command` runs a
  command, and `@` files and skills work. A command that opens a picker opens it.
- It is sent once the terminal is ready and the trust question is answered. Leaving at that question sends nothing, and going on without the
  project's config puts the text back in the prompt, unsent: it was written for the project with that config.
- `worktree.auto` acts when it would for a typed line: before a message or a `!` command, and not before a slash command, so
  `servo -p /help` makes no worktree. `--worktree` makes its own at the start, as always.
- It goes with every option above. With `-r` it is the next message of that session.
- Empty text, and giving it twice, exit `2`.
- **It is not a headless run.** Other agents use `-p` for one, so without a terminal, and before a command, it exits `2`
  and the hint names `servo run`.
- **Refused from a `bash` call**, as plain `servo` is. That also matters for `!`, whose commands are never
  [checked](permissions.md).

## `--max-time`

`servo run --max-time TIME` stops a run that takes too long. No other limit stops one that hangs.

- **A whole number with `s`, `m`, or `h`**, at least `1s`: `90s`, `30m`, `2h`. Anything else, or giving it twice, exits `2`.
- It is the time on the clock from the start of the first turn, with commands, agents, and waiting for the provider.
- **At the limit** the run stops as `Ctrl+C` stops it, agents and commands included, also while it waits between turns. The session can be
  resumed. Stderr says `Error: time limit reached: 30m, the limit on this run`.
- **It exits `4`**, as for the other limits, and not `3`, because the run knows that the limit stopped it. In the log and in `--json` the turn
  ends as `interrupted`, so no wire type changes and a script tells the two apart by the exit code.
- It works with the `budgeting` plugin off, since it counts nothing. It is allowed from a `bash` call.

## Further options

These come after the ones above (`F172`).

```sh
git diff | servo run "review this"              # what is piped in goes with the task
servo run --read-only "why does this test fail?"
servo -r 01MAN5 --fork                          # try something else from there
servo --worktree=hotfix --base origin/main
servo --agent reviewer --attach shot.png --name "Login page"
servo --simple                                  # is it my setup?
servo run --trust --deny "git push" "fix the flaky test"
```

### Piped input

`servo run` with a task that is an argument also reads what is piped in.

- **The piped text goes to the model after the task**, between `<stdin>` and `</stdin>`. With `-` the input
  is still the task, and with `--output-schema -` it is still the schema.
- Empty input adds nothing. Input that is not text, or is over 1 MiB, exits `2` before a session is made, and
  the hint names `--attach` or a file.
- **Servo waits until the pipe closes.** After 2 seconds a line on stderr says that it is reading standard
  input, so a script that left a pipe open can be understood. `</dev/null` avoids it, also in a
  `while read` loop, whose lines Servo would otherwise read.

### `--read-only`

- On `servo` and `servo run`. No command can write to the project, as for a [read-only
  agent](subagents.md#read-only-agents), and the agents it starts are read-only too.
- **The sandbox enforces it where it can.** Where it cannot, as with the `none` executor, the session starts with a
  warning that writes are not blocked, and the model is only told not to write. Its agents start the same way, whatever
  `agents.allow_unenforced_read_only` says. That setting is for an agent of a session that can write, and for `--agent`
  with a read-only definition and no `--read-only`: both are refused without it.
- A `/reload` that would end the enforcement is refused, since the session was started with it.
- The committed event `session.read_only` stores it ([protocols](protocols.md#event-schema)), so a resume stays read-only without
  the flag, and a resume where nothing enforces it warns again. With `-r` it can be added to a
  session but not taken away. A fork does not take over the record, so it can write again. `--agent` with a definition
  that is `read_only` is stored the same way.
- It is refused with `--worktree`, as for agents.
- **A nested run of a read-only session is read-only too.** `permissions.inherit` carries it as `read_only`.

### `--fork`

- With `-r` only, on `servo` and `servo run`. It is [`servo session fork`](fork-worktrees.md) at the latest finished
  turn and then a resume of the copy, so the original does not change.
- It follows what a fork does about files, so the copy gets a [worktree of its own](fork-worktrees.md), which is
  removed with the copy when the start fails. It is refused from a `bash` call. Where a fork will ask which files to start with (planned), `servo run` exits `2` and names
  `servo session fork --files`.
- **A running session can be forked**, so `servo run -r --fork` is not refused where `servo run -r` is.

### `--base`

- With `--worktree` only. The new branch starts at that commit, which is a branch, a tag, or a commit that Git
  already knows here. The default stays `HEAD`.
- **It never fetches.** A name that Git does not know exits `2`, and the hint names `git fetch`.

### `--agent`, `--attach`, and `--name`

- Plain `servo` takes `--agent NAME` as [`servo run`](surfaces.md#cli-surface) does.
- `--attach PATH`, repeatable, puts each file in the prompt field as if it had been
  [attached there](terminal-attachments.md), and sends nothing. `FrontendStart::attachments` carries them.
- `--name TITLE` names a new session, as planned for `servo run`. With `-r` it is refused, naming `servo session rename`.

### `--simple`

Servo starts without what the owner or the project added to it, to tell whether that is the cause of a problem.

- **Still on**: `core`, `tui`, `secrets`, `sandbox`, `budgeting`, `compaction`, `context`, `reviewer`, and the plugin of
  the model's provider, with their settings. So the sandbox, permission rules, command review in `auto`, redaction, and
  budget limits hold, and a stored session reads as it did. A project's own rules that only tighten these still apply.
- **Off**: every other plugin, and with them skills, hooks, MCP servers, instruction files, and agents.
- **Hooks are off, also one that blocks commands.** That is the one protection `--simple` drops.
- A plugin that another flag needs stays on: `worktree` with `--worktree` or `--fork`, `agents` with `--agent`, and
  `workflows` with `--workflow`.
- The terminal is given the line as `FrontendStart::notice`. It says `Simple start: skills, hooks, MCP servers, and instructions are off` for as long as it is open, and
  `servo run` says it once on stderr.
- **Refused from a `bash` call**, because of those hooks.
- It is for one start and is not stored. `-r --simple` opens an existing session that way.

### `--trust`

`servo run` exits `2` in a project that is not trusted and whose config needs it. `servo trust grant` is saved, which a
CI job or a one-time look at a repository does not want.

- **On `servo run` only**, for that run and the agents it starts. Nothing is written to the trust store, also not for a
  worktree that the run makes. A line on stderr says that the project is trusted for this run. Plain `servo` asks.
- On a resume it covers the folder of the session. In a detached run it lasts as long as the host.
- It covers the project's content as it is when the run starts, and such a worktree while its trusted files are the same.
- **It does not approve the project's MCP servers.** Each still needs `servo mcp approve`.
- **Refused from a `bash` call**, as `servo trust` is.

### `--allow` and `--deny`

- **On `servo run` only**, repeatable. Each adds one entry to `permissions.commands` for that run, with the
  [same globs](permissions.md#configuration), and is what `-c` can do today with a JSON object.
- **Any other `deny` still wins.** `--allow` replaces only the owner's own entry for exactly the same glob, a `deny`
  included, since the owner typed both. A project's entries stay.
- The same glob in both exits `2`, and so does an invalid one.
- They are not stored, so a resume does not have them. In a
  [detached run](detached-sessions.md#servo-run---detach) they end with the run, and the owner's own
  entries are read again.
- **From a `bash` call** `--deny` is taken and `--allow` is refused, because a nested run gets no more than its
  parent.

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F169`, and the last row for `F172`.

| Area | Cases |
|---|---|
| `-r` on `servo` | Alone; an ID, the start of one, and one that fits several; a title that fits one, several, none, and one in another worktree; without a terminal; from a `bash` call |
| `-r` on `run` | Each row of the table; an ID in lower case; a one-word task that is no ID; a task from standard input; the latest one running |
| Latest | From the top of a checkout and a subfolder; a session in another worktree, in one inside this checkout, and in a submodule; outside Git; only agents' sessions; an archived one; a newer one that cannot be read, and one whose folder is gone |
| Flags | Each one on a new and on a resumed session, and what a later resume has; `--worktree` with `-r`; `--no-worktree` with `worktree.auto`; `/new` after each |
| `--cwd` | Before several commands and after `run`; a folder with other config, not trusted, missing, and a file; a relative path, and a link, which is stored resolved; twice; with `-r` alone, an ID, and a title; `--attach`, `--output-schema`, and a relative `SERVO_HOME` beside it; from a `bash` call before a command and after `run`, both refused; without `SERVO_BASH`, a `deny` for `servo run` and a `read` rule on the folder, which hold in both places |
| Folder gone | By ID in the terminal and headless, with no request sent; without an ID; from `/resume` and `/sessions` |
| Move | To a renamed folder, another clone, a link, the same folder, a missing one, and a file; a session that is open, one with an open agent, an agent's own, and an unknown ID; twice; a crash between two logs; agents in the folder, inside it, in a worktree, and in a place that is gone; then listing, resuming, continuing an agent with and without a worktree, forking at a turn before the move, inspecting, usage, and `/undo` with changed files in another clone; which session is the latest; an answer given before; into a folder inside the old one, twice; from a `bash` call |
| `--prompt` | Text, a slash command, one with a picker, `!`, an `@` file, and a skill; with each other option; in a project that is not trusted, with yes and no; with `worktree.auto`, for a message, `!`, and a slash command; empty, twice, without a terminal, before a command, and from a `bash` call |
| `--max-time` | During a request, a command, an agent, and a wait between turns; `Ctrl+C` before the limit, which exits `3`; one that ends just before; a resume afterwards; with `budgeting` off; each wrong form |
| Further options | Piped input that is empty, large, not text, never closed, and beside `-` and a schema; `--read-only` with a write, on an executor that cannot hold it, which warns, after a resume, and in an agent; `--fork` of an idle and a running session; `--base` with a branch, a commit, and an unknown name; each flag on plain `servo`; `--simple` with a deny rule in user and in project config, a hook, a skill, and an MCP server, and from a `bash` call; `--trust` with an unchanged trust store afterwards, in an agent and a worktree, with an MCP server that is not approved, and from a `bash` call; `--allow` against a `deny` of the owner and of the project, the same glob in both, and each from a `bash` call |

## Decisions

| Decision | Why |
|---|---|
| The checkout, not the folder or the repository | A subfolder is the same work, and another worktree is not ([ADR-0092](../adr/0092-a-session-is-found-from-its-checkout.md)) |
| Titles only where a person is looking | A script should not act on a near match |
| A forgotten task is an error | It costs a request and puts a stray message in the session |
| No `--cwd` from `bash` | One rule for both places. `cd` does the same, where the permission check already follows it |
| `--simple` keeps the sandbox, permission rules, redaction, and budgets | A flag for finding problems must not be a way around them. Hooks go, since they are often the problem |
| `--cwd` is global | Trust, skills, the sandbox, and `servo doctor` all answer for a folder |

## Out of scope

- **Another worktree by name.** `--cwd` with its path does it.
- **More than one folder in a session.** `sandbox` settings say what else a command may write.
