---
type: Technical Spec
title: Starting and resuming sessions
description: "The planned start options: resuming from bare servo with -r, sessions found from anywhere in a checkout, --cwd, model and worktree flags for the terminal, and what happens when a session's folder is gone."
tags: [spec, tech, sessions, cli]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Starting and resuming sessions

**Status**: Approved by the owner on 2026-12-24, except [what is still open](#still-open); nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F169`) · **Decisions**: [ADR-0092](../adr/0092-a-session-is-found-from-its-checkout.md)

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
  them with their folders, and words that fit none exit `2`.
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
  either case. Without `-r`, or with `-r=ID`, nothing is checked.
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
- **From a `bash` call it is taken only after `run`.** An entry such as `"servo run": "deny"` matches the
  words a command starts with, so `servo --cwd ../api run` would pass it by. The form before a command is
  refused as `-c` is, before anything else is read. After `run`, the [permission check](permissions.md)
  holds the path against `read` rules, as any argument.

## Choosing at the start

Plain `servo` takes `-m`, `--effort` (or `--thinking`), `--worktree[=NAME]`, and `--no-worktree` with
the meaning they have on `servo run`. They are about the session it opens: `/new` goes back to config,
as it does for `--permissions`.

## Still open

**The SDK types** that carry these choices go to the owner before they change: `ResumeTarget` knows only the
latest session and an ID, and `FrontendStart` has a model but no effort level or worktree. The title
matcher is private to the terminal's crate and has to move to where the CLI can use it.

The owner accepted these commands as ideas. Each contract goes to the owner before it is built.

| Command | For | To settle |
|---|---|---|
| `servo session move <id> <dir>` | A session whose folder was moved or renamed | A new event, since `session.created` holds the folder today; whether the new folder has to be the same repository |
| `servo --prompt <text>` | Opening the terminal with a first message | Whether `@` files, skills, and slash commands are read from it; with `-r` |
| `servo run --max-time <time>` | A run that hangs, which no other limit stops | The form of the time, and whether the exit code is `4` |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F169`.

| Area | Cases |
|---|---|
| `-r` on `servo` | Alone; an ID, the start of one, and one that fits several; a title that fits one, several, none, and one in another worktree; without a terminal; from a `bash` call |
| `-r` on `run` | Each row of the table; an ID in lower case; a one-word task that is no ID; a task from standard input; the latest one running |
| Latest | From the top of a checkout and a subfolder; a session in another worktree, in one inside this checkout, and in a submodule; outside Git; only agents' sessions; an archived one; a newer one that cannot be read, and one whose folder is gone |
| Flags | Each one on a new and on a resumed session, and what a later resume has; `--worktree` with `-r`; `--no-worktree` with `worktree.auto`; `/new` after each |
| `--cwd` | Before several commands and after `run`; a folder with other config, not trusted, missing, and a file; a relative path, and a link, which is stored resolved; twice; with `-r` alone, an ID, and a title; `--attach`, `--output-schema`, and a relative `SERVO_HOME` beside it; from a `bash` call before a command, which is refused, and after `run`, with a `deny` for `servo run` and with a `read` rule on the folder, which both hold |
| Folder gone | By ID in the terminal and headless, with no request sent; without an ID; from `/resume` and `/sessions` |

## Decisions

| Decision | Why |
|---|---|
| The checkout, not the folder or the repository | A subfolder is the same work, and another worktree is not ([ADR-0092](../adr/0092-a-session-is-found-from-its-checkout.md)) |
| Titles only where a person is looking | A script should not act on a near match |
| A forgotten task is an error | It costs a request and puts a stray message in the session |
| `--cwd` only after `run` from `bash` | A permission entry must not be passed by with a flag in front |
| `--cwd` is global | Trust, skills, the sandbox, and `servo doctor` all answer for a folder |

## Out of scope

- **Another worktree by name.** `--cwd` with its path does it.
- **More than one folder in a session.** `sandbox` settings say what else a command may write.
