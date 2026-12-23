---
type: Technical Spec
title: Named shells
description: "The planned shell parameter of the bash tool: commands that name a shell share a folder and exported variables, kept by Servo between fresh processes."
tags: [spec, tech, execution]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Named shells

**Status**: Approved by the owner on 2026-12-22, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F34`) · **Decisions**: [ADR-0060](../adr/0060-named-shells-are-saved-state.md)

Each `bash` command starts clean, so a model that needs a virtual environment activates it again on
every command. A named shell keeps the folder and the exported variables from one command to the
next. Only commands that name it are affected.

The owner approved the parameter and the event fields below. A change to one goes back to the owner
before it is built.

## The parameter

```json
"shell": { "type": "string", "description": "Name of a shell. Commands with the same name share a folder and exported variables. Omit to start clean." }
```

It replaces the `session` parameter that was planned, because in Servo a session is the
conversation. A name has 1 to 32 lower-case letters, digits, `-`, or `_`.

```
bash { "shell": "py", "command": "cd services/api && source .venv/bin/activate" }
exit=0 0.1s shell=py cwd=/work/app/services/api

bash { "shell": "py", "command": "pytest -q" }
exit=0 4.2s shell=py cwd=/work/app/services/api
```

## How it works

**No process stays alive.** Each command is a fresh `bash`, as today. When it ends, it reports its
folder and exported variables to Servo, and the next command in that shell starts with them.

| Kept | Not kept |
|---|---|
| The folder | Variables that were not exported |
| Exported variables, changed and removed ones included | Functions, aliases, and `set` or `shopt` options |
| | Running programs. Those are [jobs](../adr/0036-session-owned-background-jobs.md) |

- The tool's description says that only the folder and exported variables are kept, so
  `deactivate` is not there after activating a virtual environment.
- **The report uses its own channel**, a named pipe in the session's folder, not the command's output.
  A trap writes to it when the shell exits. Commands that fail, call `exit`, or have a syntax error
  still report, and nothing reaches the disk.
- **When a command does not report**, the shell keeps what it had before, and the result says
  `shell=py (state not saved: ...)`. That happens when it replaces itself with `exec` or sets its own
  exit trap. A report from a command that timed out or was interrupted is ignored, since it was
  stopped partway.
- **A command that the sandbox refused and that runs again** starts from the state before the first
  run, and only the last run's report counts.
- **A command waits for no one.** A background process it leaves behind cannot hold the report open.
- **`dir`** overrides the folder for that command, and where the command ends is kept.
- **A folder that no longer exists** fails the command, naming it. `dir` gets out of it.

**What Servo sets always wins**, for every command:

- Everything Servo or the sandbox puts in a command's environment is set again and is not part of
  the shell's state: `SESSION`, `SERVO_*`, `PAGER`, `GIT_PAGER`, `TERM`, `TMPDIR`, and the sandbox's
  proxy settings. The session's `bin/` comes first on `PATH`.
- A variable on Servo's strip list is withheld again even if a command exported it.
- **`bash` itself is found once, from Servo's own `PATH`.** Otherwise a program called `bash` in a
  virtual environment would run in its place.

**Never kept**, because they can run code before the checked command or change what it means:
exported functions, `BASH_ENV`, `ENV`, `SHELLOPTS`, `BASHOPTS`, `PS4`, `CDPATH`, and every `LD_*` and
`DYLD_*` variable. For example, `SHELLOPTS=xtrace` with a command
in `PS4` runs it first.

## Limits

- **Eight shells.** A ninth replaces the one used longest ago, and the result says which.
- **256 KiB of variables** for each. Over that, the state is not saved.
- **They last as long as the process.** After a resume a name starts clean, and its first result says
  `shell=py (new)`. Variables can hold secrets that a command fetched, so they are never written to
  disk.
- **A fork and an agent start with none**, and agents do not share their parent's.
- **`!` commands** do not use them.

## Permissions and the sandbox

A fresh process for each command is what lets the other designs hold: the sandbox profile, an
approved path, and the call's token all belong to one command.

- **Paths are checked from the shell's folder**, since that is where the command starts, and `~` is
  read from the shell's `HOME`.
- **Variables count.** `export GIT_EXTERNAL_DIFF=./x` in one command changes what `git diff` runs in
  the next. So the [read-only list](permissions.md#the-read-only-list) and
  [plain project edits](auto-permissions.md#plain-project-edits) apply in a named shell only when
  every variable it changed is one Servo knows to be harmless: `VIRTUAL_ENV`,
  `VIRTUAL_ENV_PROMPT`, `PS1`, `PWD`, `OLDPWD`, and `PATH`. For `PATH`, the command must resolve
  through the shell's own value to the real tool, and `git` never counts, because it finds its own
  helpers on `PATH`.
- **A rule sees the command as written.** A rule for `git push` works the same in every shell.
- **The question to the owner and the `auto` reviewer** are given the shell's folder and the names of
  the variables it changed.

## Records

`tool.started` has a `shell` field that nothing has set until now, and `tool.finished` gains one. It
also says whether the state was
saved, and why not. Names and values of variables are not recorded.

The transcript shows the shell's name beside the command.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Added to a command by naming a shell | p95 at most 5 ms | The latency bench |

A trial on 2026-12-22 measured 2 ms on macOS with bash 3.2.

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F34`.

| Area | Cases |
|---|---|
| Kept | A folder; exported, changed, and removed variables; a value with newlines; a virtual environment |
| Not kept | Unexported variables, functions, and aliases; a command with no `shell` is unaffected |
| Endings | Failure; `exit`; a syntax error; `set -e`; `set -C`; `exec`; its own trap; a kill; a timeout of a program that exits cleanly; a sandbox rerun; a background process left behind; `PATH` removed |
| Servo's own | Each variable it or the sandbox sets or withholds; each one never kept; a `bash` first on `PATH` |
| Limits | A ninth shell; too many variables; a folder that is gone; a resume, a fork, and an agent |
| Permissions | A relative path after `cd`; a read-only command after a harmful variable and after a harmless one; a `PATH` that puts a project program first, and `git` with any changed `PATH`; the network allowlist on; a changed `HOME`; an approved path |

## Out of scope

- **Typing into a running program**, such as a debugger or `ssh`. The owner set it aside for now
  (`F134`). It needs a terminal and a live process, and its own answer to what a permission means
  for text typed into a program.
- **Passing a shell to a job.** `job start` uses the session's environment, as today.
