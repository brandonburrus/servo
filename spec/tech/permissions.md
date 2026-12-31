---
type: Technical Spec
title: Permissions
description: "The permission check: command and file rules, the all and manual modes, how the owner answers and what a session remembers, headless runs, and questions from agents."
tags: [spec, tech, permissions, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Permissions

**Status**: Built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F38`) · **Decisions**: [ADR-0054](../adr/0054-command-permissions.md), [ADR-0018](../adr/0018-sandbox-escalation-in-the-tool-path.md), [ADR-0015](../adr/0015-macos-containment-policy-and-egress.md)

Permissions decide whether a command the model wrote may run, before it runs. The owner
writes rules about commands and files, picks a mode for everything else, and answers when
Servo asks. Agents inherit all of it.

The sandbox is a separate thing. It limits what a running command can reach, and permission
to run never widens it.

The owner approved the config keys, flags, commands, events, and SDK names below.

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
- **A project may only restrict.** It can add `ask` and `deny` to either map, choose
  `manual`, or turn `read_only_commands` off. Anything looser is a config error naming the
  file and key. Its restrictions apply whether or not the project is trusted, because they can
  only tighten, as with `sandbox`. The one exception is a project the owner declined to trust under
  `trust.deny_behavior: "no_config"`, whose config is not read at all. Its entries stand beside the owner's and never replace one.
- An invalid glob or value stops the start, naming the key. `/reload` applies changes from
  the next command.

## How a command is decided

Every line is read, in the mode `all` without entries too, because of the [commands Servo always refuses](#commands-servo-always-refuses).
There, a line that cannot be read, or whose reading breaks down, runs.
The default is [`auto`](auto-permissions.md).

The check runs on every `bash` call, after `tool_before` hooks, which may rewrite the
command, and before anything starts. The line is parsed into a syntax tree and each simple
command in it is decided on its own. [ADR-0054](../adr/0054-command-permissions.md) defines
what is looked through and what counts as unreadable.

The command and each file it names are decided separately, so an answer about `rm` says
nothing about the file being removed. For a command, the first row that applies decides:

| # | Condition | Result |
|---|---|---|
| 1 | A `deny` matches it, or it is one that [Servo always refuses](#commands-servo-always-refuses) | Refuse |
| 2 | An answer for this session covers it | Run |
| 3 | An `ask` matches it | Ask |
| 4 | An `allow` matches it | Run |
| 5 | It is on the read-only list, or is a Servo command that only touches the session | Run |
| 6 | The mode is `all` | Run |
| 7 | The mode is `manual` | Ask |

**A path in front of a name counts against a command, never for it.** `ask` and `deny` look at the
last part, so `/bin/rm` is `rm`. An `allow` or an answer covers a command written with a path only
when it is the file `PATH` would find for that name, or when the glob writes the path itself.
Otherwise a script at `./x/cargo` would pass as `cargo`. A line that changes `PATH` is a limit
[ADR-0054](../adr/0054-command-permissions.md) accepts for entries and answers. Row 5 takes no
line that sets a variable, because a name such as `job` could then be another program.

**So do options in front of a subcommand.** `ask` and `deny` also read the command without the options right after its name, so
`git push` covers `git -C api push`. Servo does not know which option takes a value, so it tries both readings and may ask once too
often. An `allow` or an answer covers only the words as they stand.

For a file, only rows 1 to 4 apply, with file rules and file answers. A file no rule matches
raises no question of its own.

The line gets the strictest result of its commands and files. One refusal refuses the whole
line, and several questions become one question about the line. Nothing runs until the line
is settled.

**A line that cannot be read** is asked about in `manual`, and in `all` when any `ask` or
`deny` exists. It can be answered only with no or once, since no glob describes it. The parts
that could be made out are still decided, so a `deny` on one of them refuses the line, and the
question names the others. Beyond what the ADR lists, these make a line unreadable:

- **Arithmetic on a variable** that the line did not set from a number itself. Bash
  evaluates the value as code: `x='a[$(cmd)]'; echo $((x))` runs `cmd`. The same holds for
  array subscripts, `[[ ... -eq ... ]]`, `-v` in `test`, `[[`, and `printf`, and an unquoted
  unknown word in `[`, which can turn into one of these. Bash evaluates what `OPTIND`, `RANDOM`,
  `SECONDS`, and a few more are given in the same way, so those take only a number.
- **A shell reading its script from standard input**, such as `curl ... | bash`. A literal
  here-document or here-string is parsed instead. `/dev/stdin` is that input by every spelling, so
  a script whose path is not fully known counts too.
- **Anything that changes how the rest is read**: an alias definition, `shopt -s extglob` and
  `nullglob`, `set -o posix`, and `bash -i`.
- **A locale with another character set.** In some, the second byte of a letter is that of a backslash
  or a quote, so `bash` ends a string elsewhere. `LC_ALL`, `LC_CTYPE`, and `LANG` take only a known
  value that is empty, `C`, `POSIX`, or one of UTF-8, so `LC_ALL=C sort` is an ordinary command.
  `LOCPATH`, which says where the character sets are, takes none.
- **`$'...'` in text for `sh`**, which is a smaller shell on some systems and ends that string
  elsewhere. The rest of such text is read as both shells would.
- **A Servo command that starts another**, with an unknown word that could move where it begins, such
  as `job start $X -- npm install`.
- **Text for another shell**, such as `zsh -c`, `ksh -c`, or `fish -c`.
- A function that takes the name of a builtin, a Servo command, or a program on `PATH` that the
  line then uses.
- More than eight `case` commands inside one another, which the parser takes exponentially longer
  on.
- **On macOS, a substitution its `bash` 3.2 would read differently** from a current one. The common
  case is an apostrophe in a here-document inside `"$(...)"`. Servo does not look at which `bash` a
  line will meet, so a newer one from Homebrew gets these questions too.

`trap` with literal text is parsed like `eval`. Running a file, as `source venv/bin/activate`
or `bash build.sh` do, is an ordinary command: a rule can name it, and what the file does is
not seen.

A refused command never starts. The model is told what was refused, which rule or answer
did it, and the owner's reason if there is one.

**In `manual`, a file opened with no command is a question of its own**, as writing or reading that
file: `> notes.txt` empties one, and nothing else on the line stands for it. An entry or an answer
about the file settles it.

**Servo commands** take part like any other, by their name and arguments. `job start -- npm
install` is also checked as `npm install`, because a command says where the one it starts begins
(`Command::starts`). The ones that only touch the session are row 5: `context`, `skill`,
`ask-user`, [`view-image`](pictures.md), [`wake`](wakes.md), [`session ls`](session-messages.md), `job` with `list`, `logs`, or `kill`, and `agent` with `list`, `transcript`,
or `stop`. So is an MCP tool tagged read-only and not destructive. The planned
[`canvas`](canvases.md) and [`browser`](browser.md) will be too, and ask about sites by themselves. `job start`,
`agent start`, `agent send`, `session ask`, and every other MCP tool are not. In `manual`, a command
nothing else settled is asked whether these arguments act (`Command::effect`), and one that does not
say is treated as acting. An MCP server is asked for its tags then, and only then, and again each
time, since they can change. It cannot
answer for a file its output goes to, so `context usage > notes.txt` is asked about.

**What a command refuses in a read-only session is not asked about there**, because a yes would do
nothing. The command says so (`CommandEffect::Writes`), runs, and refuses by itself with its own reason. Core takes that
only from a command that honors read-only (`Command::honors_read_only`).
Elsewhere it is asked about like any other. An MCP tool that is not tagged read-only is one.

**An `allow` entry that spells out an MCP server and a tool also opens the tool to read-only agents**,
when the server does not tag it: `"mcp-github search_issues": "allow"`. The first two words of the entry
must be the command and the tool, with no `*`, and the entry must cover the call. `"mcp-github"` and
`"mcp-*"` do not count, because they are written to stop questions about a server, not to say what one of its
tools does. An answer for the session does not count either, and "always" does, since it writes an entry.
[Read-only agents](subagents.md#read-only-agents) says what the tags decide. `deny` and `ask` entries on
the tool still come first, so a tool with an `ask` entry is asked about, and a yes does not open it without the
`allow` entry.

### A session with one command

A plugin can start a session whose model can run one Servo command and nothing else (`NewSession::with_only_command`).
[Reflection](reflection.md#something-wrong-outside-the-project) does it for a change that others see under the owner's name.

- **A line runs only when it is that command, written out**: literal words, plain quotes, and at most one here-document with a quoted
  end after them. Expansions, operators, assignments, and redirections are refused, and so is a line that the reader is not sure of.
- **The owner is asked before each call that does more than touch the session** (`Command::effect`). They read `Command::preview`, else the
  line and its standard input, and answer `No` or `Once`. No mode, `allow` entry, earlier answer, or reviewer settles it. A hook can refuse and
  not allow. `deny` entries hold as everywhere. Where nobody can answer, it does not run.
- **It runs only from the model's own line**, and not from a job or a script.
- **Nothing that plugins add is in it**: no blocks in the prompt, no opening text, no news of changes, and no hooks but the owner's and those of
  the plugin that has the command.
- `session.only_command` records it, so a resume keeps it. A fork does not have it. It is not started on another machine, since a Servo there that does not know of it would leave
  the limit out.

### When a script calls a Servo command

**A Servo command is checked again when it is invoked**, because a script can call one where
no parser sees it. Each `bash` call, job, and `!` command gets its own token in its
environment, and the shim sends it back:

- A token of a running call that already settled this command: it runs.
- A token of a running call that did not: it is decided now. A question pauses the shell's
  timeout, as `ask-user` does.
- A token of a call that has ended: it is decided by the rules and the mode, and
  refused if it would need a question. A loop left in the background cannot use the approval
  of a later call.

A job's token also settles what the line that started the job was allowed. A job the owner refused
once is not asked for again, because a turn can be interrupted and a job would go on asking.

**A command that asks unless an entry allows it** (`F58`). `workflow start` says so by itself, and then the question comes in every
mode, after row 4 of the table and before the rows that let it run. It is asked when the command is invoked and never settled with the line, because the line may
write the workflow first. It does not count as an entry, so in the mode `all` lines are still not read. An `allow` entry or an answer settles it, and a project cannot allow it.
`/permissions` lists it among the entries as built in. The question shows [the workflow](workflows.md#when-the-model-starts-one) in place of the line.

**A command that only the model's own line can use** (`F166`, `F131`, `F164`). `job start`
with `--port` reaches further than the sandbox that a script runs in, so a script must not be able to use it. Such a
command says so (`Command::model_only`), and then:

- A line that names it is parsed in every mode, `all` without rules included.
- When it is invoked, its name and all of its arguments have to be those of a command on the line of the
  running `bash` call. Anything else is refused, and so is every call from a job, a line that
  [became one](agent-loop.md) included, with the hint to run it again on a line of its own.
- What it reads from standard input has to be on the line too, in a here-document with a quoted end such as
  `<<'END'`. Input from a pipe, a file, or a here-document that expands something is refused with that hint.
- **Each place on the line allows one invocation.** A second one with the same arguments is refused, so a loop
  has to be written out.
- An argument that is only known when the line runs, such as `"$URL"` or `$(cat address)`, cannot be
  compared, so the command is refused with a hint to write it out.

**This does not prove who called.** A script on the same line that knows the arguments can make the call before
the model's own command does. It gets that one call, exactly as the model wrote it, and the model's own is then
refused with `This was already used on this line`, so it shows. A process that left the call's shell cannot be
traced back with certainty, so no check could tell the two apart every time.

**A token counts as running only from a process its call started.** It travels in the environment,
which one process can read of another on macOS outside the sandbox
([ADR-0078](../adr/0078-a-command-reads-only-its-own-processes.md)), so a loop an earlier call left behind could pick up
the token of a command the owner typed. Servo follows the parents of whoever connects, and one that
does not lead to the call's own shell is treated as a call that has ended.

**`servo` with its `SERVO_` variables changed** is refused while permissions are in use: a line
that sets, exports, or removes one before running `servo` would hide the session from it.

## Commands Servo always refuses

A short built-in list is refused in every mode, before an answer, an entry, or a review
([ADR-0140](../adr/0140-servo-refuses-a-few-commands-by-itself.md)). It holds what nobody recovers from:

- **Administrator rights**: `sudo`, `doas`, `su`, `pkexec`, and `run0`, whatever they start.
- **A guarded folder, or everything in one**, deleted, moved, or given other rights with all it holds: the root, the owner's home, every folder that it is in,
  and a fixed list of system folders. `rm -r`, `mv`, `chmod -R`, `chown -R`, `chgrp -R`, and `find` that deletes without a test that picks files.
- **A disk** in `/dev` as what is written: `mkfs`, `dd of=`, `tee`, `cp`, a redirection, and similar, and the verbs of `diskutil` that erase.
- **The computer turned off**, every process signalled with `kill -9 -1`, and a function that pipes itself into itself.

The rules it follows:

- **What a command is aimed at decides, never its name alone**, apart from the first and the last group. A false refusal of everyday work is a bug.
  A path known only when the line runs is not refused, since `rm -rf "$DIR"` is everyday.
- **It never makes a line unreadable.** Other parts of such a line are still held against it.
- **The owner takes one back by naming it.** An `allow` or `ask` entry of theirs, or an answer, counts when it matches the command and its own words,
  read as a command, have the same harm: `"sudo"`, or `"rm -rf /usr/local"`. `"rm"` and `"*"` do not. After that the table goes on as for any command.
  `~` in an entry is not read as the home folder, as in every command entry. A pattern such as `/*` matches no entry, and so cannot be taken back.
  For a redirection it takes a file entry that starts with `/dev/`. A function that copies itself cannot be taken back.
- **A project cannot take one back**, and its `ask` does not count as the owner's (`CommandRule::from_project`).
- `PermissionReport::always_refused` lists it for `/permissions`.

It is a guardrail as [every rule here](#security) is. A script does all of this unseen.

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
- **`git` counts only on a line that only reads.** The settings below apply to the whole `bash`
  call, and on `git status && git commit` they would skip the commit's own hooks. So `git` is an
  ordinary command unless every command on the line is on the list or only touches the session.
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
    tool or is not installed, since nothing would run then.
  - A repository with submodules, a partial clone, one that names a hook command, and one whose
    configuration or included files a command can write are asked about. So is a folder inside a
    `.git`, which git takes for a repository of its own.
- **Operands count too.** `uniq in out` writes its second operand, so `uniq` takes one.
- **Any output redirection** other than to `/dev/null` or another descriptor takes a command
  off the list. So does an unknown word where an option could stand. `echo`, `test`, `true`, and
  `false` have no option that matters, so they take any word. `printf` needs a format that is known
  and has no `%n`.
- **Rules come first.** An `ask` or `deny` on a command or a file still applies.

The list: `cd`, `pwd`, `ls`, `cat`, `head`, `tail`, `wc`, `stat`, `file`, `du`, `df`, `echo`,
`printf`, `true`, `false`, `test`, `basename`, `dirname`, `realpath`, `readlink`, `which`,
`type`, `date`, `uname`, `whoami`, `grep`, `rg`, `find`, `sort`, `uniq`, `cut`, `tr`, `diff`,
`cmp`, `comm`, `jq`, and `git` with `status`, `diff`, `log`, `show`, `blame`, `rev-parse`,
and `ls-files`. `sed`, `awk`, `xargs`, and `env` are left out because their arguments are
programs, and `[` because an unquoted word in it can be read as code.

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
- **A search has limits.** More than 20 guarded matches of one glob are one question about their
  folder. A folder with more than 10,000 files is not searched to the end, and is asked about even
  for a `deny`, since nobody knows that it holds a guarded one.
- **A path in a function or a `trap` is read from where it is written**, and not from where the shell
  stands when it runs.
- A path built from a variable is left to the sandbox, so `rm "$f"` does not raise a question
  each time.

**While it runs**, the `macos` sandbox blocks the same paths, whatever program touches them:

- Each `ask` and `deny` becomes a deny rule in the profile, by pattern, so files made later
  are covered. They come last in the profile, after its two allows inside protected places (the
  session's own directory and its scratch), because the later rule wins.
- **Renaming is blocked too.** A rule about a path does nothing once the file has another
  name. Matched files cannot be moved, removed, hard-linked, or swapped with another, and neither
  can a named folder leading to them. Such a folder cannot be cloned either, which would copy what is
  in it in one step, and no symbolic link can be put where a missing one would be. For a glob with a fixed start, such as `db/**/*.sql`, no folder below
  `db` can be moved out.
- **A glob that starts with `**` holds in every place the command can write**, not only the
  project. Otherwise moving `certs` to the temporary directory would free the keys in it. Each gap was
  reproduced and closed, except hard links, which the rules on a file's contents already stop.
- **A `read` rule blocks what a file holds**, its extended attributes included, and not its name, size,
  or dates. Listing a folder looks at every file in it, and `git status` at every file it tracks.
- **A folder made elsewhere and moved into place is not stopped** when the glob does not name the
  folder itself, as with one moved into `db/` under `db/**/*.sql`.
- **A relative glob holds in every checkout in play:** the one the command runs in, the session's, and
  for an agent the one its owner works in. An agent in a worktree of its own can still name your files.
- **A link on the way to a guarded path stays where it is**, as the folders do. One that leads to
  nothing yet is followed too, since what is put there later is what the path names.
- **A file guarded both ways needs both allowed** to be removed or moved, because a `read` rule blocks
  that too.
- **A stopped `ask` path raises a question** that can offer it, whether or not the command
  failed, since `rm x || true` hides the failure. Reading the refusals costs about 10 ms, and a
  command that succeeded is read only when an `ask` file entry exists. It uses the queue and the box in this spec,
  and `--approve` never answers it. In an agent it is a [question from that agent](#questions-from-agents). The whole command runs
  again, so anything it already did happens twice, and the question says so.
- **A `deny` path is never offered.** When a refusal includes one, the sandbox's own question
  does not offer to run without the sandbox either. When every refusal is one, no question is
  raised.
- When the owner approves a path before the run, that run is given the path, so the sandbox
  does not ask again. A job started by the line is given it too. An approved path is left out of
  its own `ask` rule and never added as an allow, so approval cannot widen the sandbox.
- **A job stopped at an `ask` path** sees the error any refused file gives, and what it prints is in
  its log. No question is raised, because a job is not run a second time.
- **A read-only agent** gains nothing from an approved path. Its sandbox keeps the project
  unwritable.

**Without a sandbox** only the first half works. `/permissions` and `servo doctor` say that
file rules are checked in commands only.

File rules add to `sandbox.read_deny` and to the paths Servo always protects. They cannot
remove either.

## Asking the owner

The question takes the prompt field's place, in the box sandbox reruns use. It shows the
whole line with the part that raised it marked and the rule or mode behind it. `No` is selected
first.

| Answer | Effect |
|---|---|
| No | Refuses the line. The owner can type a reason for the model |
| Once | Runs this line |
| This session | Runs it, and remembers a glob for this session |
| Always | Runs it, writes an `allow` entry to the user config, and applies it at once. If the write fails, the line still runs, the answer counts for this session, and the owner is told why |

- **For "session" and "always"** Servo suggests a glob and the owner can edit it before
  accepting. The suggestion is the command and its subcommand, such as `cargo test`, or the
  command alone when it has none. Options before the subcommand are kept, as in `git -C app push`. While it is edited, the box shows whether it still covers
  the command. A file question suggests the path.
- **"Always" is left out** when an `ask` entry raised the question, because that entry would
  still win, and when the question is about a file.
- **A line with several questions** is answered once for all of them. "Session" and "always"
  then ask for one glob per command.
- **A question can wait as long as it needs.** The shell's timeout has not started, or is
  paused for a Servo command that a script called.
- **An answer that the log cannot take is none.** The line does not run, and the model is told that the answer
  could not be saved.
- **Interrupting the turn** answers no, unless the owner has answered already. That answer is recorded, and the line does
  not run either.

## What a session remembers

"This session" means the session itself, not the running process. Its answers and its mode
are written to its log and are in force again whenever it is resumed.

- An answer is recorded as the glob or path and the time. Folding the log gives the current
  set, as it does for the model and the effort level.
- **It covers the session's agents**, at every depth, including ones already running, so it is
  shared by all of them. They keep no answers of their own.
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

- The mode is on neither line by default. A [template](title-and-status-rows.md) with `{permission_mode}`
  shows it, and without one, changing it with the key leaves a note in the transcript.
- The owner can choose a looser mode than a project asks for, in their own session.
  `/permissions` then names the project's mode as well.
- A mode the owner chose is saved with the session. A resume uses it, unless
  `--permissions` says otherwise.
- `Ctrl+P` skips `auto`, with the reason, when its [reviewer](auto-permissions.md#failures) could not
  start.

`/permissions` with no argument opens [a page that can be acted on](plugin-system.md#a-page-that-can-be-acted-on),
in the owner's words rather than the config's: an entry is a rule, `deny` is `Refused`.

| Part | Holds |
|---|---|
| Mode | The three modes, the one in force with where it came from and what the project asks for, and the [reviewer](auto-permissions.md#seeing-what-it-does) |
| Rules | Every entry by what it does, this session's answers, and the read-only list |
| Reviews | The last 20 reviews, newest first |
| Sandbox | What commands can touch, who answers for a refused one, and each rerun the log records as allowed. `/sandbox` opens here |

- **Only the owner's own file is written there.** An entry of a project's file or of `-c` names its source and
  has no actions, since a change to it would have to go somewhere else than it came from.
- **A change is a config write and then [`apply_config`](plugin-system.md#session-api),** so it holds from the next
  command. The page says so when the file was written and the session could not take it.
- **A file entry says something for reading and for writing.** Changing one keeps the other.
- **An answer kept for good is written first and forgotten after,** so that a failed write takes nothing away.
- **A bare name is a file anywhere in the project,** so `.env` is written as `**/.env`.

### Checking a command

`c` on the page says what would become of a command as it is typed, through `SessionDriver::check_permissions(line)`.
Nothing is run and no model is asked.

- The answer is a `PermissionCheck`: the strictest verdict, `reviewed` when the reviewer would decide, why the line is
  `unreadable`, and its parts with the verdict and cause of each.
- It is the check of [`servo permissions check`](surfaces.md#commands), with what this session adds: the mode it is in, its
  answers, the commands it hosts, and the folder it works in. An answer is an entry without a source.
- The folder and the hosted commands are published by the session's loop when it starts and when it reloads, so
  asking does not wait for a turn.

## Headless runs

`servo run` has nobody to ask, so a command that needs an answer is refused.

- The model is told that nobody can approve it, and may find another way.
- At the end, stderr lists each refused command and its rule. In `--json` the list is the
  `permission.requested` and `permission.resolved` events. The exit code stays the turn's.
- **`--on-ask fail`** ends the run at the first one instead, with exit code `5`. It is a stop of the
  new kind `permission`, since `servo run` picks its code by a stop's kind
  ([ADR-0051](../adr/0051-stop-kind-and-plugin-cli-verbs.md)). The default is `--on-ask refuse`.
- `--approve` is unchanged. It answers sandbox reruns and nothing here.

**A nested `servo run` gets no more than its parent.** One started from a `bash` call takes
the calling session's mode, rules, and answers from its dispatcher, as they are when it starts. It adds only what narrows: its
own `ask` and `deny` entries, and a project's or a flag's stricter mode. A looser `--permissions`
is refused, and `servo config` is refused from any `bash` call. It may resume another session,
which then runs under the caller's permissions: the answers in that session's own log are left out,
and of the two modes the stricter holds. A relative file entry of the caller holds in the checkout
the nested run works in and in the caller's own.

`SERVO_PERMISSIONS` in a command's environment says that its session has permissions to hand on. A
nested run that finds it and cannot reach the session refuses to start. A script can still remove
the variable where no parser sees it, which is the limit `SERVO_BASH` has today.

Under the `macos` sandbox a nested run does not start at all, whatever its permissions, because the
sandbox keeps the user config and the Servo home from every command.

## The owner's own commands

A command typed with `!` is never checked. It runs without file rules, in the same sandbox as
today, and its token marks it as the owner's. A job it starts is the owner's too, and is not
checked for as long as it runs. It is not the command itself, so it cannot name a secret, and what
it asks of Servo is marked as the model's.

## Questions from agents

An agent follows the mode, the entries, and the session answers of the session that started it:

- **Live, and at every depth.** A change holds from the agent's next command, in the sandbox too, and
  so it does for one that is continued after a restart. While an entry cannot be kept, the agent's
  commands are refused.
- **Opening its session loosens nothing.** An agent's session that somebody opens directly has
  permissions of its own, held to those above it: the strictest mode chosen in a session above, what
  the project of the top session asks about or refuses, and the relative file entries in each of their
  checkouts. A looser mode is refused there. The answers given above do not go with it.
- **Nothing of its own loosens them**, neither its definition nor the config of the directory it
  works in, which can be a worktree of its own.
- **Where nobody can answer, what would ask is refused**, as in `servo run`, and the agent is told
  so. With `--on-ask fail` the whole run ends there, before any session of it asks a model again.
- **The git commands Servo runs for its worktree are held to the file entries too.** They would
  otherwise put a file the model may not read into a commit, which `git show` prints. The start is
  refused in place of that. One that did not change, by its time and size, is not read and stays as
  git has it. Only the new checkout is written whole, guarded files included.
  When it holds one the agent may not read, the start takes a second longer: git reads a file as new as
  its index again, and would then count it as changed and commit nothing.

An agent never prompts by itself. Its question goes to the surface that has its top session open,
labelled with the agent and the folder the line runs in. The model chose the agent's name and may have
made the folder a link, so the name is cut as in [Servo's own messages](subagents.md#results),
and the folder is the one the link leads to. Question and answer are recorded in the top
session's log. What a hook settles stays in the agent's own log. A child that is not an agent asks
nobody, and what would ask is refused in it.

- **It waits for a good moment.** The [attention line](../DESIGN.md#the-attention-line) says at once how many agents are waiting. The
  box opens when the prompt field is empty and no other box is up. With text in the field,
  `Ctrl+Y` (`prompt.answer_agent`) opens it and keeps the text, and the ones behind it follow. It can
  be rebound.
- **Questions queue**, oldest first, and show their place in the queue. An answer for the
  session or from now on settles any other waiting question it covers, the session's own included,
  and that one is recorded as answered for the session. One that has an answer of its own by then
  keeps it.
- **The agent holds no slot while it waits** ([subagents](subagents.md#limits)), and the
  others keep working.
- **`Ctrl+C` in the box** refuses that question and leaves the owner's own turn running.
- **A command can ask more than permission.** Only one that says so may ask from an agent, as [`search`](web-search.md#agents) does. Its question
  waits in the same queue, and `Ctrl+C` stops the command. The attention line then says that agents need `you`. The next step of a
  command that was just answered opens at once.
- With no surface attached, a session that has a [host](detached-sessions.md#while-nobody-is-attached)
  waits for one, unless `session.on_ask_detached` says otherwise. A question that is refused then is
  recorded as refused by `policy`, because nobody is there to answer. The headless rule applies only to
  `servo run` without `--detach`.
- An agent that is stopped or interrupted takes its question with it. It is recorded as refused by
  `policy`, unless [the owner has answered already](#asking-the-owner), and the command never starts.

## Hooks

The `permission_request` hook runs for a command question as it does for a sandbox rerun,
with a new kind and the parsed commands. It can answer `deny`, `allow` once, or leave it to
the owner. It runs only when the result is `ask`, so it cannot override a `deny`. `allow`
counts only from a handler in the user's config, for a rerun too, because a project may not loosen anything.
From a project's handler it leaves the question to the owner.
A hook that fails leaves the question to the owner.

## Records

| Event | Holds |
|---|---|
| `permission.reviewed` | What a [review](auto-permissions.md#records) in `auto` came to |
| `permission.requested` | The line, each command and file that raised the question with the rule, mode, or reviewer behind it, why a line could not be read, whether it already ran once, the agent that asks, and the [named shell](named-shells.md) it runs in |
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
| `tui` | The box, the notice, the status row | Leaving keeps what is waiting. Ending the session refuses it |
| `commands` | `/permissions` | The mode and the session answers stay as they were, and it says why |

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
| Permission types | Mode, verdict, item, answer, and the reason for a decision |
| `CommandGlob`, `PathGlob` | One matcher for the check, the box, and the sandbox, so they cannot disagree |
| `SessionDriver` | Read the state, set the mode, forget an answer, and answer a question with a scope and its globs. `resolve_permission_always` writes the entries only once the answer counts, for a host that answers for a client |
| `is_hidden` | One rule for the characters a question spells out and a glob cannot hold |
| `Command::starts`, `Command::effect` | The command one starts, and whether these arguments only touch the session |
| `ExecutorContext::file_rules`, `SpawnSpec::files` | File rules, and which of them a run is let past. A grant would end the process group with its shell, so an allowed file would stop every server a command leaves running |
| `BackgroundProcesses::start_for`, `Invocation::call_id` | The call that started a job, so the job is given what the call was |
| `Escalation::guarded` | Whether a refused file is one a `deny` guards, so a surface does not offer to run without the sandbox |
| `ExecChild::process_id` | The process a call started, to tell whether a connection came from it. An executor that cannot say leaves the token as the only proof |
| `Command::model_only`, `Command::has_model_only` | A command only the model's own line may use, and whether a session has one so a line is parsed for it |
| `SessionOps::grant_listen`, `SessionDriver::resolve_grant` | Asking the owner for a local port grant and answering it |
| `BackgroundStart::listen`, `SpawnSpec::listen`, `BackgroundStatus::reason`, `Executor::listening` | A job's ports, the reason Servo ended it, and the monitor that checks its listeners |

Each is additive. The new events are separate from the approval events for that reason.

## Security

- **This is a guardrail in front of the sandbox.** A script the model wrote, `make`, or a
  changed `PATH` runs programs no rule sees, and so does a program that starts another and is not one
  the ADR lists, such as `ssh` or `caffeinate`. File rules still hold for those that run here on macOS.
- **Without a sandbox, a determined model can get around all of it.** It can write a script
  that edits its own session log or the user config. `none` is the default off macOS.
  `/permissions` says which case applies.
- **File rules do not cover programs outside the sandbox**: the owner's MCP servers and hooks, and plugin
  commands. A file that is in git history can also be read from there.
- **A question can mislead.** The box shows the exact line, and never the model's own
  description of it as fact. Characters that cannot be seen, or that turn the direction of the
  text, are spelled out, and no glob the owner gives can hold one.
- **An edited glob can be too wide.** The box shows what it covers, and "always" shows the
  entry before it is written.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Deciding a line of up to 1 KiB with 200 command entries | p99 at most 1 ms | Criterion bench |
| Deciding a 64 KiB line | At most 100 ms, or unreadable | Criterion bench |
| Fifty file rules in the sandbox profile | At most 5 ms added to starting a command | Executor bench |

Measured on 2026-12-23: 0.53 ms for the first and 0.95 ms for it in `manual`, 39 ms for the second.
File entries cost more, because each is a regular expression: 20 of them beside 180 command entries
stay within the first target, and 200 of them take 4.5 ms.

## Testing

End-to-end tests with a scripted model must cover every row. They are the acceptance test
for `F38`.

| Area | Cases |
|---|---|
| Always refused | Each kind in every mode; everyday lines that look alike; an entry that names the harm and one that does not; a project's entry; an answer; a redirection |
| Deciding | Each row of the decision table; the strictest part of a line; nested, quoted, and substituted commands; wrappers; unreadable lines with and without rules |
| Read-only list | Every entry with an accepted option and with a refused one; a redirection; an unknown word; an assignment; a program of the same name in the project; `git` with and without a sandbox, with each kind of helper as a script in the project, with an included configuration file there, and with Git LFS; a rule that overrides it; turned off |
| Files | Reading and writing, before the run and from a script; rename, hard link, symbolic link, and a folder moved out; `dir` and `cd`; `rm x \|\| true`; a file made later; an answer about a command does not settle a file; an approved path is not asked about twice; a `deny` path is never offered; no sandbox |
| Answers | Each answer; an edited glob; "always" writes the config and keeps its comments; "always" left out when it should be |
| Memory | An answer and a mode survive a resume and a crash; a later `deny` wins; a fork has none; `forget`; an answer holds in the session's agents |
| Modes | Config, flag, command, and key; an agent already running; a project's stricter mode |
| Headless | Refused and listed; `--on-ask fail`; a nested run takes the parent's mode and rules; each loosening is refused |
| Agents | Entries, the mode, and answers hold two levels deep, after a restart, and in a worktree with a config of its own; what would ask is refused with nobody there; two waiting questions; typing is not interrupted; one answer settles both; stop while waiting |
| Hooks | Deny, allow, failure, no effect on `deny`, and `allow` from a project handler ignored |
| Model's own line | `browser` and `job start --port` from a script, with other arguments, with the same before and after the model's own, twice on one line, in a loop, from a job, and with an argument from a variable |
| Owner's commands | `!` is not asked about or stopped by a file rule; a background loop cannot use its token |
| Parser | A corpus of real commands; deep nesting, open and hidden, never ends the process |

The parser gets a fuzz target that only looks for a crash, and a test that generates lines from a
grammar of harmless commands and compares what `bash` runs with what the parser found. Arbitrary
input is never given to a real `bash`.

## Decisions

| Decision | Why |
|---|---|
| The strictest rule wins | A mistake in order cannot allow something |
| Answers belong to the session and survive a resume | A resumed session is the same session |
| Answers are kept in the log | One record, and it cannot disagree with the session |
| File rules are checked twice | The parser asks early; the sandbox catches the rest |
| The read-only list names accepted options | An unknown option asks |
| Only an entry that names the tool opens an untagged one to a read-only agent | A broad entry was written to stop questions, and would open every tool the server adds later |
| Questions from agents wait until the field is empty | A key press meant for a prompt cannot approve something |

## Out of scope

- **A verb that explains a decision without running anything.** Revisit if globs prove hard
  to get right.
- **Remembering sandbox reruns.** That widens containment, not permission.
- **Network rules.** `sandbox.network` has them.

The `auto` mode has [its own spec](auto-permissions.md).
