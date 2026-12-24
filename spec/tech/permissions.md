---
type: Technical Spec
title: Permissions
description: "The planned permission check: command and file rules, the all and manual modes, how the owner answers and what a session remembers, headless runs, and questions from agents."
tags: [spec, tech, permissions, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Permissions

**Status**: Approved by the owner on 2026-12-22, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F38`) · **Decisions**: [ADR-0054](../adr/0054-command-permissions.md), [ADR-0018](../adr/0018-sandbox-escalation-in-the-tool-path.md), [ADR-0015](../adr/0015-macos-containment-policy-and-egress.md)

Permissions decide whether a command the model wrote may run, before it runs. The owner
writes rules about commands and files, picks a mode for everything else, and answers when
Servo asks. Agents inherit all of it.

The sandbox is a separate thing. It limits what a running command can reach, and permission
to run never widens it.

The owner approved the config keys, flags, commands, events, and SDK names below. A change to
one goes back to the owner before it is built.

## Configuration

```jsonc
"permissions": {
  "mode": "all",                 // "all" or "manual"
  "commands": {
    "rm": "deny",
    "git push": "ask",
    "cargo test": "allow"
  },
  "files": {
    "migrations/**": "ask",      // writing
    "**/*.pem": { "read": "deny", "write": "deny" }
  },
  "read_only_commands": true     // the built-in list, see below
}
```

- **`commands`** maps a command glob to `allow`, `ask`, or `deny`. A glob names a command and
  anything may follow it. `*` matches any characters. The command's name ignores case where
  the file system does, because `RM` runs `rm` on macOS.
- **`files`** maps a path glob to one of the same values, which covers writing, or to an
  object with `read`, `write`, or both. `*` stays within one path part and `**` crosses
  them. A relative glob starts at the root of the checkout the command runs in, so
  an agent in its own worktree is covered by the same rules, and `~/` at the home directory. Matching
  ignores case where the file system does, and both the written path and the file it leads to
  through links are matched.
- **A trusted project may only restrict.** It can add `ask` and `deny` to either map, choose
  `manual`, or turn `read_only_commands` off. Anything looser is a config error naming the
  file and key.
- An invalid glob or value stops the start, naming the key. `/reload` applies changes from
  the next command.

## How a command is decided

The check runs on every `bash` call, after `tool_before` hooks, which may rewrite the
command, and before anything starts. The line is parsed into a syntax tree and each simple
command in it is decided on its own. [ADR-0054](../adr/0054-command-permissions.md) defines
what is looked through and what counts as unreadable.

The command and each file it names are decided separately, so an answer about `rm` says
nothing about the file being removed. For a command, the first row that applies decides:

| # | Condition | Result |
|---|---|---|
| 1 | A `deny` matches it | Refuse |
| 2 | An answer for this session covers it | Run |
| 3 | An `ask` matches it | Ask |
| 4 | An `allow` matches it | Run |
| 5 | It is on the read-only list, or is a Servo command that only touches the session | Run |
| 6 | The mode is `all` | Run |
| 7 | The mode is `manual` | Ask |

For a file, only rows 1 to 4 apply, with file rules and file answers. A file no rule matches
raises no question of its own.

The line gets the strictest result of its commands and files. One refusal refuses the whole
line, and several questions become one question about the line. Nothing runs until the line
is settled.

**A line that cannot be read** is asked about in `manual`, and in `all` when any `ask` or
`deny` exists. It can be answered only with no or once, since no glob describes it. Beyond
what the ADR lists, these make a line unreadable:

- **Arithmetic on a variable** that the line did not set from a number itself. Bash
  evaluates the value as code: `x='a[$(cmd)]'; echo $((x))` runs `cmd`. The same holds for
  array subscripts, `[[ ... -eq ... ]]`, and `-v` in `test`, `[[`, and `printf`.
- **A shell reading its script from standard input**, such as `curl ... | bash`. A literal
  here-document or here-string is parsed instead.
- A function or `alias` that takes the name of a command the line then uses.

`trap` with literal text is parsed like `eval`. Running a file, as `source venv/bin/activate`
or `bash build.sh` do, is an ordinary command: a rule can name it, and what the file does is
not seen.

A refused command never starts. The model is told what was refused, which rule or answer
did it, and the owner's reason if there is one.

**Servo commands** take part like any other, by their name and arguments. `job start -- npm
install` is also checked as `npm install`. The ones that only touch the session, such as
`context`, `skill`, `ask-user`, `agent list`, and `job logs`, are row 5. So is an MCP tool
tagged read-only and not destructive. `agent start`, `job start`, and every other MCP tool
are not. A command says which of its verbs act when it registers, and one that does not say
is treated as acting.

**A Servo command is checked again when it is invoked**, because a script can call one where
no parser sees it. Each `bash` call, job, and `!` command gets its own token in its
environment, and the shim sends it back:

- A token of a running call that already settled this command: it runs.
- A token of a running call that did not: it is decided now. A question pauses the shell's
  timeout, as `ask-user` does.
- A token of a call that has ended, or none: it is decided by the rules and the mode, and
  refused if it would need a question. A loop left in the background cannot use the approval
  of a later call.

## The read-only list

In `manual`, a short built-in list of commands that cannot change anything runs without a
question. `/permissions` prints it, and `read_only_commands: false` turns it off.

- **An entry is a command with the options it accepts.** Any other option makes the command
  an ordinary one. The list names what is safe instead of what is dangerous, because plain
  tools have surprising options: `sort -o`, `find -delete`, `find -fprint`, and `rg --pre`
  all write or run something.
- **It must be the real tool.** The name is written without a path, and resolves to a file
  that the command itself could not have written: outside the project, the temporary
  directories, and every other writable path. `./bin/cat` is not `cat`.
- **No assignment on the line.** `PATH=./x ls` and `GIT_EXTERNAL_DIFF=./x git diff` run
  something else.
- **`git` must not run a program the model can change.** Git runs programs its configuration
  names, so its entries count only where the sandbox protects every file that configuration
  is read from, included ones too. That alone is not enough, since a protected
  `core.fsmonitor=./scripts/monitor` names a file in the project. So for these commands:
  - Servo turns off the file-system monitor, hooks, and fetching of missing objects, and sets
    `safe.bareRepository=explicit`, so a repository planted inside the project cannot supply
    its own configuration.
  - A command that would run an external diff, a text conversion, a filter, or a signature check
    named there is an ordinary one. Filters are not just turned off, because that would show
    wrong differences. Git LFS's own filter entries are allowed, when `git-lfs` is the real
    tool.
- **Operands count too.** `uniq in out` writes its second operand, so `uniq` takes one.
- **Any output redirection** other than to `/dev/null` or another descriptor takes a command
  off the list. So does an unknown word where an option could stand.
- **Rules come first.** An `ask` or `deny` on a command or a file still applies.

The list: `cd`, `pwd`, `ls`, `cat`, `head`, `tail`, `wc`, `stat`, `file`, `du`, `df`, `echo`,
`printf`, `true`, `false`, `test`, `basename`, `dirname`, `realpath`, `readlink`, `which`,
`type`, `date`, `uname`, `whoami`, `grep`, `rg`, `find`, `sort`, `uniq`, `cut`, `tr`, `diff`,
`cmp`, `comm`, `jq`, and `git` with `status`, `diff`, `log`, `show`, `blame`, `rev-parse`,
and `ls-files`. `sed`, `awk`, `xargs`, and `env` are left out because their arguments are
programs.

## File rules

A file rule is enforced twice, because each way misses something.

**Before the command runs**, the parser checks the paths written in it:

- **Reading:** every literal argument and input redirection that matches a `read` rule.
- **Writing:** output redirections, and the arguments of commands known to write: `rm`,
  `mv`, `cp`, `ln`, `touch`, `mkdir`, `rmdir`, `tee`, `truncate`, `chmod`, `chown`,
  `install`, `rsync`, `dd`, `sed -i`, and `git` with `add`, `rm`, `mv`, `restore`,
  `checkout`, and `clean`.
- **Paths start from the call's `dir`** and follow a literal `cd`, `pushd`, or `git -C`
  within its own subshell. After a `cd` that might not have happened, such as one behind
  `||`, both places are tried.
- **Globs are expanded against the disk**, so `rm migrations/*` matches. So does removing or
  moving a folder that holds a guarded path, such as `rm -rf migrations`.
- A path built from a variable is left to the sandbox, so `rm "$f"` does not raise a question
  each time.

**While it runs**, the `macos` sandbox blocks the same paths, whatever program touches them:

- Each `ask` and `deny` becomes a deny rule in the profile, by pattern, so files made later
  are covered.
- **Renaming is blocked too.** A rule about a path does nothing once the file has another
  name. Matched files cannot be moved, removed, or hard-linked, and neither can a named folder
  leading to them. For a glob with a fixed start, such as `db/**/*.sql`, no folder below
  `db` can be moved out.
- **A glob that starts with `**` holds in every place the command can write**, not only the
  project. Otherwise moving `certs` to the temporary directory would free the keys in it. All
  three gaps were reproduced on 2026-12-22, and these rules closed them.
- **A stopped `ask` path raises a question** that can offer it, whether or not the command
  failed, since `rm x || true` hides the failure. It uses the queue and the box in this spec,
  so an agent's reaches the owner, and `--approve` never answers it. The whole command runs
  again, so anything it already did happens twice, and the question says so.
- **A `deny` path is never offered.** When a refusal includes one, the sandbox's own question
  does not offer to run without the sandbox either. When every refusal is one, no question is
  raised.
- When the owner approves a path before the run, that run is given the path, so the sandbox
  does not ask again. A job started by the line is given it too.
- **A read-only agent** gains nothing from an approved path. Its sandbox keeps the project
  unwritable.

**Without a sandbox** only the first half works. `/permissions` and `servo doctor` say that
file rules are checked in commands only.

File rules add to `sandbox.read_deny` and to the paths Servo always protects. They cannot
remove either.

## Asking the owner

The question takes the prompt field's place, in the box sandbox reruns use. It shows the
whole line with the part that raised it marked, the rule or mode behind it, and the agent if
one asked. `No` is selected first.

| Answer | Effect |
|---|---|
| No | Refuses the line. The owner can type a reason for the model |
| Once | Runs this line |
| This session | Runs it, and remembers a glob for this session |
| Always | Runs it, writes an `allow` entry to the user config, and applies it at once. If the write fails, the line still runs, the answer counts for this session, and the owner is told why |

- **For "session" and "always"** Servo suggests a glob and the owner can edit it before
  accepting. The suggestion is the command and its subcommand, such as `cargo test`, or the
  command alone when it has none. While it is edited, the box shows whether it still covers
  the command. A file question suggests the path.
- **"Always" is left out** when an `ask` entry raised the question, because that entry would
  still win, and when the question is about a file.
- **A line with several questions** is answered once for all of them. "Session" and "always"
  then ask for one glob per command.
- **A question can wait as long as it needs.** The shell's timeout has not started, or is
  paused for a Servo command that a script called.
- **Interrupting the turn** answers no.

## What a session remembers

"This session" means the session itself, not the running process. Its answers and its mode
are written to its log and are in force again whenever it is resumed.

- An answer is recorded as the glob or path and the time. Folding the log gives the current
  set, as it does for the model and the effort level.
- **It covers the session's agents**, at every depth, including ones already running. An
  answer to an agent's question is recorded in the top session's log, so it is shared by all
  of them and survives with it.
- **A `deny` always wins over it**, including one added after the answer was given.
- **A fork and a new session start with none.** They are different sessions. A fork copies its
  source's log, so reading stops at the point where it was made. It keeps the source's mode,
  so forking a `manual` session does not loosen it.
- **`/permissions forget <glob>`** drops one answer, and `/permissions forget --all` drops
  them all, from the next command.
- The sandbox protects the log and the user config from the model, as today. Without a
  sandbox nothing does (see [Security](#security)).

## Modes

| Set by | Applies to |
|---|---|
| `permissions.mode` | Every new session |
| `--permissions <mode>` on `servo` and `servo run` | That session |
| `/permissions <mode>` | This session, and its agents from their next command |
| `Ctrl+P` in the prompt field | The same, moving to the next mode. It can be rebound |

- The status row shows the mode unless it is `all`. It is the `permission_mode` component of the
  [status row](title-and-status-rows.md), and the count of waiting agents is `agents_waiting`.
- The owner can choose a looser mode than a project asks for, in their own session. The
  status row and `/permissions` then name the project's mode as well.
- A mode the owner chose is saved with the session. A resume uses it, unless
  `--permissions` says otherwise.
- `auto` joins the list with `F124` ([auto permissions](auto-permissions.md)).

`/permissions` with no argument shows the mode and where it came from, every entry with its
source, this session's answers, the read-only list, and what it shows today about sandbox
reruns.

## Headless runs

`servo run` has nobody to ask, so a command that needs an answer is refused.

- The model is told that nobody can approve it, and may find another way.
- At the end, stderr lists each refused command and its rule, and `--json` carries the same
  list. The exit code stays the turn's.
- **`--on-ask fail`** ends the run at the first one instead, with exit code `5`. It is a stop of the
  new kind `permission`, since `servo run` picks its code by a stop's kind
  ([ADR-0051](../adr/0051-stop-kind-and-plugin-cli-verbs.md)). The default is `--on-ask refuse`.
- `--approve` is unchanged. It answers sandbox reruns and nothing here.

**A nested `servo run` gets no more than its parent.** One started from a `bash` call takes
the calling session's mode, rules, and answers from its dispatcher. From there, a looser
`--permissions`, resuming another session, and changing a `permissions` key with
`servo config` are refused. A line that runs `servo` with a `SERVO_` variable changed or
removed is refused too. A script can still remove the variable where no parser sees it, which
is the limit `SERVO_BASH` has today.

## The owner's own commands

A command typed with `!` is never checked. It runs without file rules, in the same sandbox as
today, and its token marks it as the owner's.

## Questions from agents

A child never prompts by itself. Its question goes to the surface that has its top session
open, labelled with the agent.

- **It waits for a good moment.** The status row says at once how many agents are waiting. The
  box opens when the prompt field is empty and no other box is up. With text in the field,
  `Ctrl+Y` opens it and keeps the text. It can be rebound.
- **Questions queue**, oldest first, and show their place in the queue. An answer for the
  session settles any other waiting question it covers.
- **The agent holds no slot while it waits** ([subagents](subagents.md#limits)), and the
  others keep working.
- With no surface attached, a session that has a [host](detached-sessions.md#while-nobody-is-attached)
  waits for one, unless `session.on_ask_detached` says otherwise. The headless rule applies only to
  `servo run`.
- An agent that is stopped or interrupted takes its question with it.

## Hooks

The `permission_request` hook runs for a command question as it does for a sandbox rerun,
with a new kind and the parsed commands. It can answer `deny`, `allow` once, or leave it to
the owner. It runs only when the result is `ask`, so it cannot override a `deny`. `allow`
counts only from a handler in the user's config, because a project may not loosen anything.
A hook that fails leaves the question to the owner.

## Records

| Event | Holds |
|---|---|
| `permission.requested` | The line, each parsed command, the rule or mode behind each question, and the files |
| `permission.resolved` | The answer, who gave it, and the owner's reason |
| `permission.remembered`, `permission.forgotten` | A glob or path, in the top session's log |
| `permission.mode_changed` | The mode the owner chose |
| `tool.vetoed` | The refusal the model sees, as today |

These are new events, because the existing approval events are typed for a sandbox rerun.
Everything recorded and shown goes through redaction, and the log's schema version goes up. A
question that was open when Servo ended is settled on resume as a refusal that says the
command never started.

## Components

| Component | Responsibility | When it fails |
|---|---|---|
| Parser (core) | Turns a line into commands, words, redirections, and paths | Unreadable is a result, not an error |
| Rules (core) | Holds merged entries, the mode, and session answers, and returns a decision with its reason | A bad entry stops the start |
| Question queue (core) | Orders questions over a tree and routes answers | No surface: wait, or refuse in `servo run` |
| `macos` executor | File rules as profile rules | The command does not run |
| `tui` | The box, the notice, the status row, `/permissions` | Leaving keeps what is waiting. Ending the session refuses it |

**The parser cannot take Servo down.** `brush-parser` recurses, and a stack overflow ends the
process. On 2026-12-22, 3,000 nested subshells overflowed an 8 MB stack, and 16,000 parsed in
256 MB. So a line longer than 64 KiB, or nested more than 200 deep by a quick count, is
unreadable without being parsed. Nesting can be hidden from that count, so parsing also runs
on its own thread with 512 MB of reserved stack, more than 64 KiB of text can use. A parse
that takes longer than one second is unreadable. A thread cannot be stopped, so until that
one ends, and whenever the thread cannot be made, every line is unreadable.

## SDK additions

| Addition | Purpose |
|---|---|
| Permission types | Mode, decision, answer, and the reason for a decision |
| `SessionDriver` | Read the state, set the mode, forget an answer, and answer a question with a scope and a glob |
| `Command` | Which verbs act, and which only touch the session |
| Executor context and `Grant` | File rules, and a grant for one of their paths |

Each is additive. The new events are separate from the approval events for that reason.

## Security

- **This is a guardrail in front of the sandbox.** A script the model wrote, `make`, or a
  changed `PATH` runs programs no rule sees. File rules still hold for those on macOS.
- **Without a sandbox, a determined model can get around all of it.** It can write a script
  that edits its own session log or the user config. `none` is the default off macOS.
  `/permissions` says which case applies.
- **File rules do not cover programs outside the sandbox**: MCP servers, hooks, and plugin
  commands run on the host. A file that is in git history can also be read from there.
- **A question can mislead.** The box shows the exact line with control characters spelled
  out, and never the model's own description of it as fact.
- **An edited glob can be too wide.** The box shows what it covers, and "always" shows the
  entry before it is written.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Deciding a line of up to 1 KiB with 200 entries | p99 at most 1 ms | Criterion bench |
| Deciding a 64 KiB line | At most 100 ms, or unreadable | Criterion bench |
| Fifty file rules in the sandbox profile | At most 5 ms added to starting a command | Executor bench |

## Testing

End-to-end tests with a scripted model must cover every row. They are the acceptance test
for `F38`.

| Area | Cases |
|---|---|
| Deciding | Each row of the decision table; the strictest part of a line; nested, quoted, and substituted commands; wrappers; unreadable lines with and without rules |
| Read-only list | Every entry with an accepted option and with a refused one; a redirection; an unknown word; an assignment; a program of the same name in the project; `git` with and without a sandbox, with each kind of helper as a script in the project, with an included configuration file there, and with Git LFS; a rule that overrides it; turned off |
| Files | Reading and writing, before the run and from a script; rename, hard link, symbolic link, and a folder moved out; `dir` and `cd`; `rm x \|\| true`; a file made later; an answer about a command does not settle a file; an approved path is not asked about twice; a `deny` path is never offered; no sandbox |
| Answers | Each answer; an edited glob; "always" writes the config and keeps its comments; "always" left out when it should be |
| Memory | An answer and a mode survive a resume and a crash; a later `deny` wins; a fork has none; `forget`; an agent's answer is shared |
| Modes | Config, flag, command, and key; an agent already running; a project's stricter mode |
| Headless | Refused and listed; `--on-ask fail`; a nested run takes the parent's mode and rules; each loosening is refused |
| Agents | Two waiting questions; typing is not interrupted; one answer settles both; stop while waiting; two levels deep |
| Hooks | Deny, allow, failure, no effect on `deny`, and `allow` from a project handler ignored |
| Owner's commands | `!` is not asked about or stopped by a file rule; a background loop cannot use its token |
| Parser | A corpus of real commands; deep nesting, open and hidden, never ends the process |

The parser gets a fuzz target that compares the commands it finds with what `bash` runs.

## Decisions

| Decision | Why |
|---|---|
| The strictest rule wins | A mistake in order cannot allow something |
| Answers belong to the session and survive a resume | A resumed session is the same session |
| Answers are kept in the log | One record, and it cannot disagree with the session |
| File rules are checked twice | The parser asks early; the sandbox catches the rest |
| The read-only list names accepted options | An unknown option asks |
| Questions from agents wait until the field is empty | A key press meant for a prompt cannot approve something |

## Out of scope

- **A verb that explains a decision without running anything.** Revisit if globs prove hard
  to get right.
- **Remembering sandbox reruns.** That widens containment, not permission.
- **Network rules.** `sandbox.network` has them.

The `auto` mode has [its own spec](auto-permissions.md).
