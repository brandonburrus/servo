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
  an ID, the start of one, or words from a title, matched as `/resume` matches them. Words that fit
  several sessions exit `2` and list them.
- **On `servo run`** the next word may be the task. With two words, the one after `-r` is the ID. With
  one, it is the task, and the latest session continues. `-r=ID` stays. Titles are not matched here, so
  a script never continues a session by a guess.
- **A single word that looks like an ID is refused** with exit code `2`, because the task was forgotten.
  Otherwise the ID would be sent to the model as a prompt. It looks like one when it starts with `01`, has
  six characters or more, and has only the letters and digits that IDs use.
- **`--permissions`, `-m`, and `--effort` apply to the resumed session**, and are stored with it as
  `servo run` does. `--worktree` is refused, since a session keeps its folder.

### Which session is the latest

It is the latest one that a person started in this **checkout**: the nearest folder that holds
`.git`, with everything below it. `servo session ls` lists the same ones.

- **A linked worktree is a checkout of its own**, and so is a submodule. Without an ID, nothing
  continues in files the owner is not looking at. The pickers, `/resume` and
  [`/sessions`](sessions-screen.md), do show the other worktrees, because the owner sees the
  folder before choosing.
- Outside Git it is this folder alone.
- The session runs in its own stored folder, not in the one the command was typed in.

### When the folder is gone

A session whose folder no longer exists is refused with exit code `2`, naming the folder, before a
request is sent. Without an ID it is passed over with a warning, as an unreadable one is.

## `--cwd`

Servo acts as if it had been started in that folder. Config, trust, skills, instructions, the sandbox,
worktrees, and finding a session all follow.

- **It stands before any command**, as `-c` does, and is also taken after `run`.
- **With `-r` and no ID**, it chooses whose latest session continues. **With an ID or a title** it is
  refused with exit code `2`, since the session has a folder already.
- **Files named by `--attach` and `--output-schema`** are found from the folder of the shell, where
  completing a path with `Tab` finds them too.
- A path that is missing, or is not a folder, exits `2`.
- **There is no short form.** `-C` would be one key away from `-c`, which sets config.
- **From a `bash` call** it gives nothing that `cd` would not, and the
  [permission check](permissions.md) reads the path as one that the command uses.

## Choosing at the start

Plain `servo` takes `-m`, `--effort` (or `--thinking`), `--worktree[=NAME]`, and `--no-worktree` with
the meaning they have on `servo run`. They are about the session it opens: `/new` goes back to config,
as it does for `--permissions`.

## Still open

The owner accepted these as ideas. Each contract goes to the owner before it is built.

| Command | For | To settle |
|---|---|---|
| `servo session move <id> <dir>` | A session whose folder was moved or renamed | A new event, since `session.created` holds the folder today; whether the new folder has to be the same repository |
| `servo --prompt <text>` | Opening the terminal with a first message | Whether `@` files, skills, and slash commands are read from it; with `-r` |
| `servo run --max-time <time>` | A run that hangs, which no other limit stops | The form of the time, and whether the exit code is `4` |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F169`.

| Area | Cases |
|---|---|
| `-r` on `servo` | Alone; an ID, the start of one, and one that fits several; a title that fits one, several, and none; without a terminal; from a `bash` call |
| `-r` on `run` | Each form; the ID with the task forgotten; a one-word task that is no ID; a task from standard input |
| Latest | From the top of a checkout and a subfolder; a session in another worktree and in a submodule; outside Git; only agents' sessions; a newer one that cannot be read, and one whose folder is gone |
| Flags | Each one on a new and on a resumed session, and what a later resume has; `--worktree` with `-r`; `--no-worktree` with `worktree.auto`; `/new` after each |
| `--cwd` | Before several commands and after `run`; a folder with other config, not trusted, missing, and a file; a relative path and a link; with `-r` alone, an ID, and a title; `--attach` and `--output-schema` beside it; from a `bash` call where a rule guards the folder |
| Folder gone | By ID in the terminal and headless, with no request sent |

## Decisions

| Decision | Why |
|---|---|
| The checkout, not the folder or the repository | A subfolder is the same work, and another worktree is not ([ADR-0092](../adr/0092-a-session-is-found-from-its-checkout.md)) |
| Titles only where a person is looking | A script should not act on a near match |
| A forgotten task is an error | It costs a request and puts a stray message in the session |
| `--cwd` is global | Trust, skills, the sandbox, and `servo doctor` all answer for a folder |

## Out of scope

- **Another worktree by name.** `--cwd` with its path does it.
- **More than one folder in a session.** `sandbox` settings say what else a command may write.
