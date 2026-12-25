---
type: Technical Spec
title: Starting and resuming sessions
description: "The planned start options: resuming from bare servo with -r, sessions found from anywhere in a checkout, --cwd, model and worktree flags for the terminal, what happens when a session's folder is gone, and further options such as --read-only, --fork, and --simple."
tags: [spec, tech, sessions, cli]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Starting and resuming sessions

**Status**: Approved by the owner on 2026-12-24, except [what is still open](#still-open); not on `main` yet · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F169`, `F172`) · **Decisions**: [ADR-0092](../adr/0092-a-session-is-found-from-its-checkout.md), [ADR-0093](../adr/0093-a-run-can-be-trusted-without-saving-it.md)

`servo run` can continue a session, choose a model, and make a worktree. Plain `servo` can do none
of these when it starts, and neither can work in a folder other than the one it was typed in. This
spec gives both the same start options.

## Commands

```
servo [-r|--resume [SESSION]] [-m|--model M] [--effort LEVEL] [--permissions MODE]
      [--worktree[=NAME] | --no-worktree]
servo run -r|--resume [ID] <task|->
servo --cwd DIR [command]
servo run --cwd DIR <task|->
```

```sh
servo -r                                  # the latest session of this checkout
servo -r 01MAN5                           # one session, by the start of its ID
servo -r "rate limiter" -m openai/gpt-5   # by its title, on another model
servo run -r 01MAN5 "now run the tests"
servo --cwd ../api doctor
```

## Resuming

**There is one operation with three spellings.** `servo -r`, `servo session resume`, and
[`servo session attach`](detached-sessions.md#leaving-and-coming-back) take the same argument, find the
same session, and take the same flags. `resume` is the documented name, and `attach` is its alias.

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
  Nothing continues in files the owner is not looking at. The pickers, `/resume` and
  [`/sessions`](sessions-screen.md), do show the other worktrees, because the owner sees the
  folder before choosing.
- Outside Git it is this folder alone.
- `servo session ls` covers the same folders, and lists agents' sessions too, which are never taken
  without an ID.
- An [archived](session-library.md#archiving) session is passed over.
- **Once sessions are [detached](detached-sessions.md#leaving-and-coming-back)**, a running one in this
  checkout comes first in the terminal, which asks when there are several. `servo run -r` never asks. It
  takes the latest, and is refused when that one is running, naming `servo session send`.
- The session runs in its own stored folder, not in the one the command was typed in.

### When the folder is gone

A session whose folder no longer exists cannot be continued, and no request is sent for it.

- **By ID or title** it is refused with exit code `2`, naming the folder.
- **Without an ID** it is not considered, since it belongs to no checkout. When nothing is left, the hint
  names `servo session ls --all`, which still lists it.
- **In the terminal**, `/resume` and `/sessions` say the same in a line and stay where they are. A
  [preview](sessions-screen.md#preview) shows its last messages and takes none.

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
- `Opened.notes`: what to tell the owner about where a session works, such as the worktree made for it. Nothing is wrong,
  so they are not `warnings`.
- The module `resume`, with the title matcher and the search for a checkout. The CLI and `/resume` both use it, so the
  same words name the same session in both.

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

Today `servo run` ignores what is piped in when the task is an argument, and the model answers without it. No
line says so.

- **The piped text goes to the model after the task**, marked as input that came with it. With `-` the input
  is still the task, and with `--output-schema -` it is still the schema.
- Empty input adds nothing. Input that is not text, or is over 1 MiB, exits `2` before a session is made, and
  the hint names `--attach` or a file.
- **Servo waits until the pipe closes.** After 2 seconds a line on stderr says that it is reading standard
  input, so a script that left a pipe open can be understood. `</dev/null` avoids it, also in a
  `while read` loop, whose lines Servo would otherwise read.

### `--read-only`

- On `servo` and `servo run`. No command can write to the project, as for a [read-only
  agent](subagents.md#read-only-agents), and the agents it starts are read-only too.
- **The sandbox enforces it.** Where it cannot, as with the `none` executor, the start is refused with exit code `2`.
  `agents.allow_unenforced_read_only` is about agents and changes nothing here.
- It is stored with the session, so a resume stays read-only without the flag. With `-r` it can be added to a
  session but not taken away. A fork does not take over the record, so it can write again. `--agent` with a definition
  that is `read_only` is stored the same way.
- It is refused with `--worktree`, as for agents.

### `--fork`

- With `-r` only, on `servo` and `servo run`. It is [`servo session fork`](fork-worktrees.md) at the latest finished
  turn and then a resume of the copy, so the original does not change.
- It follows what a fork does about files. Once forks have a worktree of their own, so does this one, and it is
  refused from a `bash` call. Where a fork would ask which files to start with, `servo run` exits `2` and names
  `servo session fork --files`.
- **A running session can be forked**, so `servo run -r --fork` is not refused where `servo run -r` is.

### `--base`

- With `--worktree` only. The new branch starts at that commit, which is a branch, a tag, or a commit that Git
  already knows here. The default stays `HEAD`.
- **It never fetches.** A name that Git does not know exits `2`, and the hint names `git fetch`.

### `--agent`, `--attach`, and `--name`

- Plain `servo` takes `--agent NAME` as [`servo run`](surfaces.md#cli-surface) does.
- `--attach PATH`, repeatable, puts each file in the prompt field as if it had been
  [attached there](terminal-attachments.md), and sends nothing.
- `--name TITLE` names a new session, as planned for `servo run`. With `-r` it is refused, naming `servo session rename`.

### `--simple`

Servo starts without what the owner or the project added to it, to tell whether that is the cause of a problem.

- **Still on**: `core`, `tui`, `secrets`, `sandbox`, `budgeting`, `compaction`, `context`, and the plugin of the model's
  provider, with their settings. So the sandbox, permission rules, redaction, and budget limits hold, and a stored
  session reads as it did. A project's own rules that only tighten these still apply.
- **Off**: every other plugin, and with them skills, hooks, MCP servers, instruction files, and agents.
- **Hooks are off, also one that blocks commands.** That is the one protection `--simple` drops.
- A plugin that another flag needs stays on, such as `worktree` with `--worktree`.
- The terminal says `Simple start: skills, hooks, MCP servers, and instructions are off` for as long as it is open, and
  `servo run` says it once on stderr.
- **Refused from a `bash` call**, because of those hooks.
- It is for one start and is not stored. `-r --simple` opens an existing session that way.

### `--trust`

`servo run` exits `2` in a project that is not trusted and whose config needs it. `servo trust grant` is saved, which a
CI job or a one-time look at a repository does not want.

- **On `servo run` only**, for that run and the agents it starts. Nothing is written to the trust store, also not for a
  worktree that the run makes. A line on stderr says that the project is trusted for this run. Plain `servo` asks.
- It covers the project's content as it is when the run starts, and such a worktree while its trusted files are the same.
- **It does not approve the project's MCP servers.** Each still needs `servo mcp approve`.
- **Refused from a `bash` call**, as `servo trust` is.

### `--allow` and `--deny`

- **On `servo run` only**, repeatable. Each adds one entry to `permissions.commands` for that run, with the
  [same globs](permissions.md#configuration), and is what `-c` can do today with a JSON object.
- **Any other `deny` still wins.** `--allow` replaces only the owner's own entry for exactly the same glob, a `deny`
  included, since the owner typed both. A project's entries stay.
- The same glob in both exits `2`, and so does an invalid one.
- They are not stored, so a resume does not have them.
- **From a `bash` call** `--deny` is taken and `--allow` is refused, because a nested run gets no more than its
  parent.

## Still open

**The event that records `--read-only`** goes to the owner before it is built. Today only an agent's record can say that
it is read-only. A nested run of such a session has to be read-only too.

The owner accepted these commands as ideas. Each contract goes to the owner before it is built.

| Command | For | To settle |
|---|---|---|
| `servo session move <id> <dir>` | A session whose folder was moved or renamed | A new event, since `session.created` holds the folder today; whether the new folder has to be the same repository |
| `servo --prompt <text>` | Opening the terminal with a first message | Whether `@` files, skills, and slash commands are read from it; with `-r` |
| `servo run --max-time <time>` | A run that hangs, which no other limit stops | The form of the time, and whether the exit code is `4` |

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
| Further options | Piped input that is empty, large, not text, never closed, and beside `-` and a schema; `--read-only` with a write, on an executor that cannot hold it, after a resume, and in an agent; `--fork` of an idle and a running session; `--base` with a branch, a commit, and an unknown name; each flag on plain `servo`; `--simple` with a deny rule in user and in project config, a hook, a skill, and an MCP server, and from a `bash` call; `--trust` with an unchanged trust store afterwards, in an agent and a worktree, with an MCP server that is not approved, and from a `bash` call; `--allow` against a `deny` of the owner and of the project, the same glob in both, and each from a `bash` call |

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
