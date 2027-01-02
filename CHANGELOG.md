# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.37.0] - 2027-01-02

### Added

- **Agents in TypeScript.** `npm install servo-agent-sdk` and give an agent instructions and your
  own functions, which it calls in a sandboxed shell. The package brings Servo with it.
- **Agents in Python.** `pip install servo-agent-sdk` does the same for Python 3.10 and later.
- **See what Servo asks a model for itself.** `/inspect` shows what was sent and answered when Servo
  named the session, checked a goal, or answered a `/btw` question. These texts are kept, without
  secrets, in the session's folder.
- **Instructions from MCP servers.** What a server says about its use is shown with its tools, and
  to the model the first time it uses the server.
- **Drag to select and copy.** Drag the mouse over text in the terminal, and it is copied when you
  let go, as it was written: long lines stay whole, and the frames around code are left out.
- **More keys in the prompt.** Move and delete by word, delete to the end of the line with `Ctrl+K`,
  and undo with `Ctrl+/`. Where `Shift+Enter` doesn't work, type `\` and then `Enter` for a new
  line.
- **Back to the shell with `Ctrl+Z`.** `fg` brings Servo back.
- **Keys of a page.** `?` lists the keys of a full page, and `q` leaves it.
- **Help with typing slips.** A mistyped command or option of `servo`, or a mistyped slash command,
  is answered with the nearest one there is.

### Changed

- **Breaking: let old sessions finish first.** This version can't connect to a session that is still
  at work in an older one. Wait until it is done, or stop it with `servo session stop`. For sessions
  over SSH, update Servo on both machines.
- **Git over SSH and signing work in the sandbox.** Commands can use the keys of your SSH agent, but
  never read them. While a command runs, it can use each of them, also for other servers. To close
  an agent, add the path of its socket to `sandbox.read_deny`.
- **`gh` works in the sandbox.** Servo adds your login to what `gh` asks. It can read what you can,
  and change issues and pull requests in the project's own repositories. Merging, releases, and
  other changes still ask you first.
- **Press `Ctrl+C` twice to quit.** On an empty prompt, the first press asks for a second one within
  three seconds.
- **A spinner of three dots.** It takes the place of the turning arc everywhere in the terminal.
- **Pages say their title once.** The path to what is open is now on the edge of its box.
- **Commands and files are easier to find.** After `/`, a command is also found by the middle of its
  name. After `@`, some letters of a file's name are enough, in their order.
- **`/rename` starts with the name there is.** Without a name, it puts the present one in the prompt
  for you to change.

### Fixed

- **MCP lists stay current.** Servo hears when a server on protocol 2026-07-28 changes its tools,
  prompts, or resources, and answers such a server when it asks for the project's folders.
- **More MCP servers connect.** One that speaks only older protocol versions no longer fails for
  knowing the new way to connect, and a login that lacks a permission says which.
- **Here-documents in plan mode on macOS.** Commands that use them no longer fail while the project
  can't be changed.

## [0.36.0] - 2027-01-02

### Added

- **Plugins that change Servo itself.** Write one in TypeScript, Python, or Rust, without compiling
  Servo. It can give the model a command, stop a command before it runs, add a slash command, ask
  you something, or show a status. Start one with `servo --plugin <folder>`.
- **Install and share these plugins.** `servo plugin add` takes a folder or a repository. It shows
  what the plugin can do before any of it runs, and asks again when an update can do more. A plugin
  runs as you, outside the sandbox.
- **Make a plugin with one command.** `servo plugin new <name>` makes the folder, with `--python` or
  `--rust` for those languages. `servo plugin check <folder>` starts a plugin and says what it adds.
- **Your own models through a plugin.** Reach a gateway with a sign-in of its own, or a service
  whose format Servo doesn't know.
- **Commands in a container.** A plugin can give the model's commands another place to run, such as
  Docker. Servo can't check what such a place keeps from a command, so it asks you as it does
  without a sandbox.
- **Extensions for Copilot run in Servo.** Start one with `servo --plugin` and its folder. Its tools
  and slash commands work, and its hooks are not called.
- **Diagrams and lists in questions.** When Servo asks you something, the question and its previews
  can hold Markdown and Mermaid diagrams. A long question scrolls with `PageUp` and `PageDown`
  instead of being cut off.
- **Hooks for rules in your instructions.** With reflection on, Servo also looks for rules in files
  such as `AGENTS.md` that a command can carry out, such as "make sure the code is formatted". It
  suggests a hook that runs the command each time a turn ends.

### Changed

- **Breaking: rebuild plugins compiled into Servo.** Some interfaces of `servo-agent-plugin-sdk`
  have changed, so a plugin written for 0.35 may need changes too. A provider entry that such a
  plugin serves now has to name its key with `api_key_env` or `api_key_secret`.
- **Breaking: let old sessions finish first.** This version can't connect to a session that is still
  at work in an older one. Wait until it is done, or stop it with `servo session stop`. For sessions
  over SSH, update Servo on both machines.
- **Sessions move to a new version by themselves.** From this version on, an update takes each
  session along the next time it has nothing to do. An open terminal shows the same conversation
  again in the new version, and waits while you type.
- **Idle sessions end after 15 minutes.** It was 10 minutes. Work, jobs, agents, and questions that
  wait for you still keep a session running.
- **Files stand out in the tasks of a plan.** Their names have the color of code, and a line about a
  task begins with `Task:`. The row over the prompt says `Planning` while Servo writes the plan.

### Fixed

- **Pull requests opened in other ways are seen.** Servo now knows a pull request that the model
  opened through an MCP server, and offers `/auto-merge` for it.
- **The reviewer knows what you asked for.** In the permission mode `auto`, `/auto-merge` without a
  pull request could have its own commands flagged, because the reviewer didn't know that you had
  started it.
- **Resumed sessions keep your answers.** After a resume, the reviewer of the mode `auto` no longer
  misses your notes on a plan and your answers to questions that waited.

## [0.35.0] - 2027-01-01

### Added

- **Plan before your files change.** `/plan <what>` has Servo look around, ask what is unclear, and
  show you a plan with its tasks. Until you approve it, commands can't change anything that git
  would show. Builds still run in the folders that git ignores. Without a sandbox, Servo is only
  asked to leave your files alone, and says so.
- **Several ways to answer a plan.** Approve it, hand it off to a new session, run it as a goal
  until every task is done, or send it back with the notes you typed while you read. The row over
  the prompt then counts the tasks, and `/plan` lists them.
- **Servo can start a plan by itself.** It does so before work that isn't trivial. `/plan cancel`
  has it go on without one. To be asked first, or to turn this off, set `plan.model_starts` to `ask`
  or `never`.
- **Sessions can message each other.** Tell the model to pass something on to another open session.
  Until you write there, the stricter limits of the two sessions hold in it. After 20 messages
  without a word from you, the next one is refused.
- **Wait for another session.** Ask for something to happen once another session is done. When that
  one has finished, was stopped, or failed, a turn starts here with its last reply.
- **A scratch folder for each session.** The model keeps notes and files there that don't belong in
  your project. They are still there when you resume, and a fork gets a copy.
- **Pull requests from `/reflect`.** Press `p` on an accepted suggestion to push its branch and open
  a pull request.
- **Hooks and helpers for agents in Rust.** With `servo-agent-sdk`, your functions can check or
  change each command and what it printed, and an agent can hand tasks to other agents.

### Changed

- **Breaking: plugins use a crate of their own.** A plugin built against `servo-agent-sdk` now
  depends on `servo-agent-plugin-sdk` 0.35 and has to be rebuilt.
- **Breaking: agents in Rust have a new API.** `servo-agent-sdk` is now only for agents in your own
  programs. An agent has a name, and all its tools go into one list. Programs written for 0.34 need
  changes.
- **Breaking: accepting in `/reflect` makes a branch.** In a git repository, `Enter` commits the
  suggestion to a new branch and leaves your open files as they are. Press `b` first to change your
  open files instead.
- **Breaking: a newer log format.** Older versions of Servo cannot open a session this one wrote.
- **Breaking: stop background sessions first.** This version can't open a session that an older one
  still runs in the background. Stop it with `servo session stop`, then open it again. For sessions
  over SSH, update Servo on both machines.
- **Session messages are ordinary settings.** `session_messages` and `session_message_limit` no
  longer have to be under `experimental` in your config. They still work there.
- **Agents stand under their workflow.** `/agents` groups the agents of a workflow under its name,
  each with its step. `Enter` on the workflow opens it, and `x` stops all of it.
- **Clearer words when Servo goes on by itself.** The line in the conversation now says what
  happened, such as `Servo continued after 2 agents finished`.
- **Undo in `/reflect` covers suggestions.** `u` takes an accepted suggestion back together with its
  commit or its change to your files. A branch with a pull request stays.

### Fixed

- **The model can look up your automations.** When it ran `servo automation ls` or `servo doctor` in
  the sandbox, it was told that the file with their state was broken. It now learns which command to
  use instead.

## [0.34.0] - 2027-01-01

### Added

- **Agents in your own Rust programs.** Build a support chat, a report writer, or a bot with
  `servo-agent-sdk`. You write the instructions, offer your functions as commands, and decide what
  the agent can reach. Servo runs the model in a sandboxed shell, with limits on requests, cost, and
  time.
- **One session can ask another.** Tell the model to ask another of your sessions what it settled
  on, or let it ask when it sees a reason to. A copy of that session answers, so the session itself
  goes on undisturbed. To turn this off, set `session_messages` to `off` under `experimental` in
  your config.
- **Name a session with `&`.** Type `&` in a message to pick one of your other sessions, by its
  title or ID, so that the model knows which one you mean.
- **The model looks at pictures.** It can open image files by itself, such as a chart it made or a
  screenshot from a test, and it sees the pictures that MCP servers return. Your model has to take
  images. Large pictures are scaled down, and data such as where a photo was taken is left out.
- **Several questions at once.** The model can ask up to four questions in one box. Go back and
  forth between them, leave some out, and read your answers before you send them.
- **Questions that don't stop the work.** The model can ask something and go on with what doesn't
  depend on your answer. A line above the prompt says what waits, and `Ctrl+Y` opens it. It still
  waits after you close the session and open it again.
- **Recommended choices and previews.** A question can mark the choice that the model would take,
  and show what each choice leads to, such as code or a layout.
- **Reflect on this session with `/reflect here`.** Servo reads the session you are in at once,
  without waiting for it to rest, and says how many memories and suggestions came of it. This works
  while reflection is off too.

### Changed

- **Breaking: plugins must be rebuilt for 0.34.** Plugins and applications built against
  `servo-agent-sdk` 0.33 need to depend on 0.34 and be rebuilt to work with this release.
- **Breaking: a newer log format.** Older versions of Servo cannot open a session this one wrote.
- **Breaking: stop background sessions first.** This version can't open a session that an older one
  still runs in the background. Stop it with `servo session stop`, then open it again. For sessions
  over SSH, update Servo on both machines.
- **Scripts the reviewer may read.** In `auto`, the permission reviewer gets the text of a script
  only when commands in the session may read that file.
- **Codex says where a command runs.** When `@codex` asks to run a command in another folder than
  its own, the question shows that folder. It also shows the shell, unless that is one of the
  system's.
- **No messages to Claude Code or Codex offline.** A run that must not have the network can't give
  work to one that runs already either. It could not start one before.

### Fixed

- **`servo run` without `ps`.** On Linux, `servo run` ended with an error after its work was done
  when the machine had no `ps`, as in small container images.
- **Suggested rules that apply.** With reflection on, a rule suggested from a line of several
  commands, such as `cd web && npm test`, is now for the one command, so that it takes effect.
- **Fewer needless workflow suggestions.** Reflection no longer suggests a workflow because you sent
  several messages about how one change should look or work.

## [0.33.2] - 2026-12-31

### Changed

- **Programs are found outside the project.** Servo looks for `claude`, `codex`, `copilot`, and
  `bash` only in folders of `PATH` that commands in a session can't write, as it already did for
  `git` and `gh`.
- **Programs in your home folder.** When the project is your home folder itself, Servo no longer
  finds `claude`, `codex`, or `copilot` in `~/.local/bin`. Name the program in
  `agents.programs.<name>.path` or, for Copilot, in `COPILOT_CLI_PATH`.
- **Lines that set a variable.** When a command line sets a variable, `manual` asks about Servo's own
  commands on it, such as `job list`, and `auto` reviews them, as for commands that only read.

## [0.33.1] - 2026-12-31

### Fixed

- **Edited files in worktrees are kept.** Servo no longer cleans up a worktree in which you edited a
  file that `.worktreeinclude` copied there. An edited copy could be lost when Git ignored its whole
  folder. A copied `node_modules` that an install changed keeps its worktree too.
- **Safer records of copied files.** When Servo can't read its list of the files it copied into a
  worktree, the worktree stays. When it can't write that list, it leaves no copies there and a
  warning says why.
- **File names that are not UTF-8.** Servo no longer copies such a file into a new worktree, and a
  warning says so.
- **Reflection sees all repeated work.** It looked only at the first piece of work that a session
  repeated. Now it takes up to five each of workflows, agents, and skills, and still suggests at
  most one of each kind at a time.

## [0.33.0] - 2026-12-31

### Changed

- **Breaking: plugins must be rebuilt for 0.33.** Plugins and applications built against
  `servo-agent-sdk` 0.32 need to depend on 0.33 and be rebuilt to work with this release.
- **Breaking: stop background sessions first.** This version can't open a session that an older one
  still runs in the background. Stop it with `servo session stop`, then open it again.
- **Breaking: `agents.models` is yours alone.** Only your own config can set the full names behind
  the short model names of agents. A project's `.servo.json` that sets them is refused.
- **Breaking: failed commands in workflow scripts.** A command that a `next` script started and that
  exits with an error is now under `failed`. It used to count as finished. A step or condition that
  reads its `passed` keeps the old behavior.
- **Breaking: `sed -i` in workflows on macOS.** `sed -i 's/a/b/' {{file}}` is refused there, because
  `-i` takes the next word as its value.
- **Breaking: project MCP servers ask once more.** A server from `.mcp.json` or `.cursor/mcp.json`
  that has variables needs your approval again. The question and `servo mcp approve` now show every
  field.
- **Breaking: secrets a project can't name.** A project's config can no longer refer to secrets that
  start with `provider/` or `github/`, and `servo mcp add --scope project` takes no `${NAME}`.
- **Breaking: your grants to Agent Plugins win.** An environment variable that you grant to an Agent
  Plugin counts before one of the same name that its MCP server sets.
- **Breaking: untrusted runs of the GitHub Action.** With `allow-untrusted: true`, the action stops
  when the checkout keeps the job's token. Set `persist-credentials: false` on `actions/checkout`.
- **Breaking: no approvals for skills or workflows.** `servo trust` refuses them under `skills` and
  `workflows`, because Servo trusts those by name.
- **Breaking: a size limit for config files.** A config file over 4 MiB is refused, and so is a task
  over 4 MiB that `servo run` reads from standard input.
- **Closing a session that is open elsewhere.** When another terminal shows the same session,
  closing it only stops its turn. It used to end there too.
- **Fewer context files by themselves.** Files in `node_modules`, `site-packages`, and folders that
  Git ignores are no longer attached, unless Git tracks them.
- **Auto-Merge offers a second pull request.** When the model opens another one, `/auto-merge` with
  its number tracks it. Auto-Merge no longer switches to it.
- **A yes to merge covers what you saw.** Auto-Merge asks again when something unusual comes up
  before the merge, or when you change the `merge` setting.
- **`/branch` waits for the whole checkout.** It refuses while another session in the same checkout
  runs a turn.
- **MCP servers keep running.** A change with `/mcp` leaves the servers that it does not touch
  running, and the page starts a server that stopped again, once. `/reload` still restarts all.
- **Skipping a workflow step by hand.** `workflow skip` counts like `or skip`: the step gave no
  result.
- **The first message stays in the context.** The model can summarize the message that opens a
  conversation, but no longer drop it.
- **Narrower permission suggestions.** A suggested rule keeps the options before a subcommand, such
  as `git -C app push`.
- **A better search in the transcript.** The search field has a movable cursor and the usual editing
  keys.
- **Clearer screens.** `/cost` and `/usage` show their keys, `/sessions` says what its actions did
  after you close it, `/jobs` says when it shows only the end of a log, and `/help` lists every
  command in a fixed place.
- **Exit codes for scripts.** `servo run` exits 1 when it can't write its answer.
  `servo session wait` exits 3 when a stop ended an agent whose answer was unread, and 1 when the
  session moved to a worktree, which it names.
- **More options for `servo session resume`.** It takes `--base` and `--on`, like `servo` itself.
- **Sessions over SSH.** An export without a path is saved on the machine that runs the session, and
  the first connection gives up after 3 minutes.
- **Trailing commas in your config.** When your config file uses them, a block that Servo adds has
  them inside too.
- **Forks start plain.** A fork is neither pinned nor archived, whatever the session it came from.
- **Readable provider settings.** Servo hides a value under `extra_body` only when its name or shape
  says that it is a credential.

### Fixed

- **`/sessions` in narrow terminals.** From 1 January 2027, the list could crash Servo in terminals
  64 to 67 columns wide.
- **Sessions that stopped responding.** A session could hang for good when its workflow ended while
  a terminal was connecting to it.
- **Commands after an update.** On Linux, a running session finds its commands again after an update
  replaced Servo.
- **Questions from MCP servers.** A resumed session answers what an MCP server asks, as a new one
  does. A server that turns a request down without saying how to sign in now counts as one that
  needs a login.
- **Files that can't be read are kept.** Servo no longer writes over its automation, memory, and
  reflection files when it can't read them.
- **Automations hold up.** A run that can't be looked at for a moment is not given up, and a time
  that passed while the computer slept is told apart from one that is late.
- **Reflection without memory.** `/reflect` opens when the memory plugin is turned off.
- **Review with `--simple`.** `servo --simple` keeps the permission reviewer in `auto` mode.
- **Large files and nested repositories.** `/undo` leaves repositories inside your project alone,
  and large job logs and workflow files open faster.
- **Clearer provider errors.** An error that a provider sends in place of a reply is shown as it is,
  and the request is not sent again.
- **Text that lines up.** Tabs, wide symbols, and emoji take the width that the terminal draws, also
  in diffs and diagrams.
- **The terminal after `SIGTSTP`.** Servo gives the terminal back when it is stopped, and takes it
  again when it goes on. An editor that Servo opens gets every key.
- **The bell inside screen and Zellij.** Notifications ring it there too, as inside tmux.
- **Comments in `/diff`.** `Alt+C` and `Alt+U` no longer drop the comment you are writing.
- **Voice input that stops.** Servo says when the microphone stopped during a recording, and keeps
  the words it heard.
- **A full uninstall.** `servo uninstall --data` removes everything that Servo wrote.

### Security

- **Allowed hosts stay within your list.** A project's `sandbox.network.allow` counts only within
  your own allowlist, in every mode.
- **No memories in runs that others can start.** An automation that someone else can start, or whose
  text comes from someone else, gets none of your memories.
- **Stricter permission checks.** Servo reads the options of `git`, `find`, and the shell more
  exactly, and asks when a folder is too large to look through.
- **Context files respect your rules.** A file that a `read` rule or the sandbox closes to the model
  is not attached.
- **Programs from trusted folders.** Servo runs its own `git`, `gh`, and `ssh` only from folders
  that commands can't write. The automation service can't be installed with a `servo` from such a
  folder.

## [0.32.0] - 2026-12-31

### Added

- **Skills from reflection.** With reflection on, a job of several steps that the model worked out
  twice becomes a suggestion for a skill, or for a change to one that covers it already.
- **Hooks from reflection.** Type that a command has to run every time, such as a formatter, and
  reflection suggests a hook that runs it at the end of each turn. It takes only a command that
  passed in that session.
- **A question when a line did not help.** You accepted a line for `AGENTS.md`, the model runs a
  command against it all the same, and you have to say it again. Reflection then suggests asking you
  before that command. `/reflect` lists such lines under `Did not help`.
- **Hook commands by name.** The `command` of a hook can be the name of a program on your `PATH`,
  such as `task`. It had to be an absolute path.

### Changed

- **Breaking: plugins must be rebuilt for 0.32.** Plugins and applications built against
  `servo-agent-sdk` 0.31 need to depend on 0.32 and be rebuilt to work with this release.
- **Breaking: `/auto-merge` always asks the model.** Without a pull request, the model gets a turn
  to commit the work and open one, also when the work is in another worktree. Servo used to answer
  that there was nothing to open one with. If that is so, the model now tells you.
- **Auto-Merge finds the model's pull request.** When the model opens one in its own way after
  `/auto-merge`, such as with `gh pr create`, Auto-Merge follows it once the turn ends.
- **More kinds of suggestions by default.** With reflection on, `reflection.changes` now has
  `skills` and `hooks` too. If you set the list yourself, add them to get these suggestions.

### Fixed

- **Commands start when a worktree is unlocked.** On Linux, a command in the sandbox could fail to
  start in the moment that git unlocked a worktree. For two seconds after a worktree inside the
  project is locked, commands can't commit in it.

## [0.31.1] - 2026-12-31

### Changed

- **Agents' worktrees are read-only on Linux.** A session in the main checkout can no longer commit
  in an agent's worktree itself. It sends the agent a message instead.

### Fixed

- **Several agents with worktrees start on Linux.** An agent with a worktree of its own could be
  refused while another worktree was being made or removed.

## [0.31.0] - 2026-12-31

### Added

- **A second opinion with `/critic`.** A read-only agent on another company's model looks for
  problems in the last answer and in the changes of the session. Your session's model checks each
  point and asks you what to fix. The first `/critic` asks which model to use.
- **Hand work over with `/handoff`.** The model writes a message about what is done and what comes
  next, and you edit it before anything gets it. Then a new session, an agent, or a workflow starts
  with that message and nothing else.
- **Claude Code and Codex as agents.** If you have them installed, ask for `@claude-code` or
  `@codex` as for any other agent. The model is told about them only when you name one. Their own
  plan pays for the work, and what they ask permission for comes up in Servo. They work by their own
  settings, outside Servo's permissions and sandbox, so Servo asks before it starts one in a
  project.
- **Widgets in the terminal.** `/widgets new` has Servo write a small program that adds a line, a
  few words, a page, or a slash command, such as what you spent today. You see what it reads and
  reaches before you turn it on, and it runs in the sandbox.
- **Copy your setup with `/import`.** `/import` and `servo import` list the instructions, MCP
  servers, and command rules you have in Claude Code, Codex, Cursor, GitHub Copilot, OpenCode, and
  Pi, and copy what you tick. Keys go to your keychain. The first setup offers it when it finds one
  of these tools.
- **More files from other coding tools.** Servo reads a project's `.claude/CLAUDE.md`,
  `CLAUDE.local.md`, `AGENTS.override.md`, and `.claude/rules`, and the files that `CLAUDE.md` or
  `AGENTS.md` names with `@`. In a project you trust, it also takes agents from `.cursor/agents`,
  MCP servers from `.cursor/mcp.json`, and slash commands from `.claude/commands`.
- **Ignored files in new worktrees.** List files such as `.env` in a `.worktreeinclude`, and Servo
  copies them into each worktree it makes in a project you trust.
- **Workflows and agents from reflection.** With reflection on, steps that you keep directing by
  hand become a suggestion for a workflow, and a helper that you keep describing one for an agent.
- **Correct a ticket from `/reflect`.** With reflection on, Servo suggests an update when you
  corrected a ticket that an MCP server gave it. After you accept, it prepares the change and asks
  you before it sends anything.

### Changed

- **Breaking: plugins must be rebuilt for 0.31.** Plugins and applications built against
  `servo-agent-sdk` 0.30 need to depend on 0.31 and be rebuilt to work with this release.
- **Breaking: a newer log format.** Older versions of Servo cannot open a session this one wrote.
- **Breaking: variables in your MCP servers.** `${NAME}` and `${NAME:-default}` in `mcp.servers` of
  your own config are now filled in from the environment. They were passed on as written. A server
  does not start when a variable has no value and no default.
- **A quieter transcript.** A failed command now folds into the summary row of its turn, and errors
  that only the model can act on are hidden. Open the row to see what went wrong. `/inspect` still
  lists both.
- **`Memory` in `/help`.** `/memory` and `/reflect` have a topic of their own.

### Security

- **Other tools' MCP settings stay closed.** These files can hold keys, so commands in the sandbox
  can't read them by default. They are the user-wide MCP settings of Codex, Cursor, GitHub Copilot,
  OpenCode, and Pi.

## [0.30.0] - 2026-12-31

### Added

- **Sessions on another machine.** `servo --on mini -r` opens the latest session of the computer
  `mini` in your terminal, over SSH, and `--cwd` starts a new one there. Files, commands, and keys
  stay on that machine. Both machines need Servo 0.30, and `ssh mini` has to work already.
- **Connect again by itself.** When the SSH connection drops, the session goes on over there. Servo
  keeps trying, what you typed stays in the prompt, and you then see what the session did meanwhile.
- **The sessions list of another machine.** `servo --on mini` opens the list of
  sessions there, where you can search, preview, rename, archive, and delete them.
  `servo session ls --on mini` prints it.
- **Allowed hosts and ports on Linux.** The Linux sandbox now takes `sandbox.network.mode:
  "allowlist"`, so commands reach only the hosts you list. A job's `--port` and `network.connect`
  work with `off` and `allowlist` too, and the check script of an automation runs in the sandbox
  too.
- **Talk a suggestion over with Servo.** With reflection on, press `r` in `/reflect`, or type
  `/reflect review`. Servo opens a session where the model can reword the suggestion with you. Only
  you accept or decline it.
- **Shorter instructions for your project.** With reflection on, Servo looks over files such as
  `AGENTS.md` at most once a week. It suggests removing entries that name a deleted file, repeat
  another entry, or contradict one.
- **Plugins can show the model a picture.** A plugin's command can return up to four pictures with
  its output, for models that take images.

### Changed

- **Breaking: plugins must be rebuilt for 0.30.** Plugins and applications built against
  `servo-agent-sdk` 0.29 need to depend on 0.30 and be rebuilt to work with this release.
- **Breaking: the sandbox is on by default on Linux.** Where bubblewrap is
  installed, a command can no longer write outside the project, the temporary folder, and the package
  caches. Servo offers to run a refused command again with just the access it needs. Where bubblewrap
  is missing or can't start, Servo runs without a sandbox and says so at each start, and
  `servo doctor` has the fix. Set `sandbox.mode` to `none` to turn the sandbox off.
- **Breaking: a newer log format.** Older versions of Servo cannot open a session this one
  wrote.
- **Servo remembers more of what you say.** The model now saves preferences, decisions, and facts
  you mention in passing, and follows its memories more closely. In a longer session Servo reminds
  it to save, at most twice. Set `memory.remind` to `false` to turn the reminder off.

### Fixed

- **The login box in `/mcp` goes away.** "Waiting for you to log in" stayed open after the login had
  worked, until you pressed `Esc`.
- **Long replies with `--no-stream`.** A reply that took more than two minutes failed. It now has ten
  minutes.
- **Stopped jobs on Linux.** In the sandbox, a job that Servo stopped was reported as
  "exited 143".

## [0.29.0] - 2026-12-30

### Added

- **A sandbox on Linux.** Set `sandbox.mode` to `linux`, and each command runs under bubblewrap: it
  writes only in the project, the session's temporary folder, and the package caches, and your keys
  stay closed to it. It is off by default and needs the package `bubblewrap`. It leaves the network
  open or turns it off, and can't limit it to certain hosts.
- **Plugins made for GitHub Copilot.** `servo plugin add` installs them with their skills, agents,
  commands, hooks, and MCP servers. The list before you install names what Servo can't run. A
  plugin's hook that fails before a command stops that command, as in Copilot.
- **Agents can ask how to search the web.** When an agent's search needs a service, or the free
  trial has ended, Servo asks you once, for the session and all of its agents. Only the agents that
  search wait. Until now, their searches failed.
- **Suggestions for your project.** With reflection on, a lesson that everybody in the project needs
  becomes a suggested line for its instructions, such as `AGENTS.md`. "Never push to main" becomes a
  suggested rule that denies the command. In `/reflect`, you accept, edit, or decline each one.
  Nothing in the project changes before you accept. The setting `reflection.changes` limits what it
  suggests.

### Changed

- **Breaking: plugins must be rebuilt for 0.29.** Plugins and applications built against
  `servo-agent-sdk` 0.28 need to depend on 0.29 and be rebuilt to work with this release. An
  implementation of `MemoryStore` needs the new methods `at_start`, `needed`, and `mark`, and code
  that matches on `PackageDialect` has to handle its two new variants for GitHub Copilot.
- **The memories you need most come first.** With reflection on, a project with more memories than
  fit at the start of a session lists those first that earlier sessions needed. If you type that
  forgetting something was costly, its memory is marked as important. `/memory` shows both.
- **Sessions keep running after you log out of Linux.** Some systems end your programs when you log
  out, and the sessions you left running ended with them. Now they go on, if lingering is on for
  you. `servo doctor` warns you when it is off, and `loginctl enable-linger` turns it on.
- **Reflection saves fewer memories by itself.** What everybody in the project needs now waits for
  you as a suggestion. What is about you alone is still saved at once.
- **Installed plugins with a Copilot manifest.** Servo now goes by that manifest. If it gives an
  installed plugin another name or other parts, the plugin is off, with a warning, until you add it
  again.

### Fixed

- **"Reviewing the command" goes away.** In the mode `auto`, that line stayed over the prompt after
  a command you ran with `!`, which nothing reviews.
- **Plugins in a folder of another repository.** When a marketplace named a `path` beside a
  repository, Servo ignored it and would have installed the top folder.
- **`/voice` follows its plugin.** It leaves an open terminal when you turn the plugin off, and
  comes back when you turn it on.
- **A goal you stop early pauses.** One that you stopped just as its turn began stayed on "Working".
- **Reflection goes on after a quick reopen.** It stopped looking for finished sessions when you
  left a session and opened it again at once.
- **No crash in a very narrow terminal.** Typing in a form there could end Servo.
- **Auto-merge sees every failed check.** When two workflows had a job of the same name, a failure
  of one could go unnoticed.
- **Replies with empty fields are read.** Some servers with the `chat_completions` API send `null`
  for fields such as `tool_calls`, and the whole reply failed.
- **Cron lines with both day fields.** An automation that runs every day because one of the two
  covers all days is described as "Every day".

## [0.28.0] - 2026-12-30

### Added

- **A GitHub Action.** `getservo/servo-action` runs a Servo task in a workflow: on a button, on a
  schedule, or when a member opens an issue. You get the answer, the cost, and the changes back,
  and a second job without a model can post them as a comment or a draft pull request.
- **Learn from finished sessions.** With reflection on, Servo reads a session again once it has
  rested for three hours, and saves corrections, rules, and facts you typed as memories for the
  next one. `/reflect` shows what it learned, and `u` undoes it. Reflection is experimental and
  off by default. Your sessions go to a model, for at most $1 a day unless you change that. Turn
  it on with `/reflect setup`.
- **Approve what reflection learns.** Set `memory.approve` to `reflection` to have each of its
  changes wait for you in `/memory`, or to `both` to hold those of the model as well.
- **Take a provider's key from a file.** `SERVO_API_KEY_FILE` names a file that Servo reads once
  when it starts and then removes. The key stays in its memory, and no command gets it. To use
  it, set `api_key_env` of the provider to `SERVO_API_KEY`.
- **Videos in the docs.** Each of the four Getting Started pages has a short video, with captions.
  `servo docs` links to them.

### Changed

- **Breaking: plugins must be rebuilt for 0.28.** Plugins and applications built against
  `servo-agent-sdk` 0.27 need to depend on 0.28 and be rebuilt to work with this release. Code
  that builds `PermissionAnswer::Deny` also has to set its new field `keyed`.
- **`servo github sign-in` opens the page for you.** GitHub's page opens in your browser, and
  Servo says that it waits and for how long. Over `ssh` or in a script, open it yourself.

### Fixed

- **The GitHub sign-in lasts.** It could stop working after 8 hours, and Servo then said that it
  couldn't reach GitHub. If yours has stopped, sign in once more with `servo github sign-in`.
- **GitHub errors say what went wrong.** The message names the cause, such as a proxy or a
  sign-in that ended. `servo github status` no longer shows an ended sign-in as working.
- **A pull is no longer your change.** In `/diff`, the views of the turn and the session leave
  out what a pull, a merge, a rebase, or a branch switch brought in. `/undo` leaves those files
  as they are and takes back only edits.
- **Workflows appear once in `/help`.** They were listed as two topics.

### Security

- **Servo's memory is closed on Linux.** Other programs of the same user can no longer read the
  memory of a running Servo, where your keys are. Attaching a debugger to it now needs root.

## [0.27.0] - 2026-12-30

### Added

- **Workflows that ask you.** A step with `ask` puts a question to you and waits for as long as
  you need. Steps that don't need the answer go on. Later steps can use your choice and what
  you typed beside it.
- **Resume an interrupted workflow.** When Servo exits or a run reaches one of its limits, the
  finished steps keep their results. `/workflows resume` goes on from there. After a limit,
  have the session raise it first.
- **Change a workflow while it runs.** Tell the session what to change, and it applies that to
  the steps that have not started. `/workflows save` keeps the result for the project, or for
  every project with `--global`.
- **Worktrees for workflow steps.** With `worktree`, a step or a group works on a git branch of
  its own, so that several agents can try the same thing side by side. Servo commits nothing
  for them, and a worktree with uncommitted files stays.
- **Files and images as results.** A step can hand a file or an image to later steps. A model
  that takes images sees the picture.
- **Workflows inside workflows.** A step with `workflow` runs another workflow and uses its
  results.
- **Scripts that decide what comes next.** `next` names a script that starts the steps of a
  group, up to the number in `at most`. A Python helper, `servo_workflow`, comes with Servo.
  For completion in your editor, run `pip install servo-workflow`. `setup` names a command
  that prepares the workflow's folder, and `servo workflow setup` runs it ahead of time.
- **One agent for every round.** With `keep agent`, a step in a loop goes on with the same
  agent, which remembers the rounds before.
- **Run a workflow from a shell.** `servo run --workflow <name> --input <name>=<value>` waits
  for its end, prints the answer, and exits with `0` only when the workflow finished.
- **Automations that start a workflow.** Name it with `workflow` in the automation's file, in
  place of a task. When the workflow changes later, the automation stops until you have
  looked at it again.
- **Delete sessions with `x`.** In the `/sessions` list, press `x` and then `Enter`. The next
  session is then selected, so you can clear out several in a row.
- **More of `servo rpc` for apps.** An app can now list and stop background jobs, save a file,
  switch branches, ask for your trust in a folder, and replace the key of a provider.

### Changed

- **Breaking: a newer log format.** Older versions of Servo can neither open a new session
  nor one that this version has continued. This version still opens older sessions.
- **Breaking: stricter values in workflow commands.** A `run` step can no longer put a value such
  as `{{name}}` into an argument of `make`, `export`, `read`, and other commands that treat an
  argument as more than text, or inside `${ }`. `servo workflow check` names each place. Read
  the value in a script of the workflow instead.
- **Breaking: plugins must be rebuilt for 0.27.** Plugins and applications built against
  `servo-agent-sdk` 0.26 need to depend on 0.27 and be rebuilt to work with this release.
- **A clearer question before a workflow.** When the model wants to start one, you see its
  inputs, a diagram of its steps, and its limits. The answers are `Start`, which is selected,
  `Start, and always allow Servo to run this workflow`, and `Cancel`.
- **Workflows wait at a limit.** A run that reaches one of its `limits` stops its steps and can
  be resumed. Before, it ended as failed.
- **You see who stopped a workflow.** The line at its end says whether you or Servo did.
- **Forks and moves keep the prompt cache.** A session that you fork into a worktree or move to
  another folder no longer pays for the whole conversation again. On OpenCode, a fork also
  uses the cache of the session it came from.
- **Worktrees share more of the cache.** New sessions and agents in different worktrees of a
  project send the same start of the system prompt, so the provider can reuse it.
- **Claude's cache lasts through longer pauses.** At Anthropic itself, a session with at least
  20,000 input tokens asks for a cache of one hour after its first pause of more than five
  minutes. Writing to that cache costs more. To keep five minutes, set `caching.ttl` to `"5m"`.
- **Warnings name why the cache was lost.** The message says what changed, such as a command
  that was turned on.

### Fixed

- **The model finds `fetch` and `search`.** When it calls one of Servo's commands as a tool, it
  now learns how to run it. Before, it took the command for missing and used `curl`.
- **Goals keep their last change.** A goal that changed twice at the same moment could lose one
  change, or warn that it could not be saved.

## [0.26.1] - 2026-12-30

### Fixed

- **Replies no longer light up under the mouse.** Only the row of a thought, and the thought
  when it is open, light up and take a click. Before, the mouse over a reply that had a thought
  lit up all of it.
- **The allowlist covers private IPv6 addresses.** With `sandbox.network.mode` set to
  `allowlist`, a host you allowed that leads to a device on your own network needs a rule with
  its address. That now holds for every private IPv6 address too. The default mode, `open`,
  does not change.

## [0.26.0] - 2026-12-30

### Added

- **Search the web.** The model can look things up while it works. The first search asks
  whether to use Exa's free trial, which needs no account, or a service of your own: Tavily,
  Firecrawl, Exa, or your SearXNG server. Nothing is sent before you choose. The trial allows
  only a few searches, and Exa may train on them. At its limit Servo offers to set up a
  service, then runs the search that was waiting.
- **Read web pages.** Name an address and the model reads the page, without a key. Addresses
  that you typed or that a search found open without a question, and any other goes through
  your permission mode. A page that needs a browser comes through your search service, if you
  have set one up. To turn that off, set `search.page_service` to `false`.

### Changed

- **Breaking: a project's MCP servers are sandboxed.** On macOS, an MCP server that a project
  starts as a program has the limits of the model's commands. To let one out, name it in your
  own config, such as `"mcp": { "outside_sandbox": { "~/work/api": ["db"] } }`. On every
  platform such a server no longer gets the variables of your shell, so name the ones it needs
  in its `env`. Your own servers, and those of Agent Plugins, do not change.
- **Breaking: a project's hooks are sandboxed.** The same holds for the commands of a project's
  hooks. To let one out, name its program in your own config, such as
  `"hooks": { "outside_sandbox": { "~/work/api": ["/usr/local/bin/audit"] } }`.
- **Breaking: secrets in a project's hooks.** An HTTP hook of a project can name only a stored
  secret that starts with `hooks-` or `hooks/`.
- **Breaking: only you set `skills.global_dirs`.** It works in your own config and no longer in
  a project's.
- **Breaking: Servo's own Git commands are stricter.** When Servo creates a worktree or
  switches a branch, Git runs no hooks and updates no submodules. Servo refuses when the
  repository's own Git config sets a filter, other than the usual one of Git LFS. This needs
  Git 2.26.
- **Breaking: limits for runs strangers can start.** An automation's run that somebody
  else had a say in can't call MCP servers, and later runs in the same session have no network
  either. An item of a `git` trigger names commits only by their hashes.
- **Breaking: `@` lists only files and agents.** The resources of MCP servers are for the model,
  which still finds and reads them by itself. `@<server>:<address>` attaches nothing, and `v`
  in `/mcp` shows what a resource holds.
- **Breaking: restart sessions that still run.** This version can't join a session that an older
  one still runs. End it with `servo session stop <id>`, then open it again.
- **Breaking: plugins must be rebuilt for 0.26.** Plugins and applications built against
  `servo-agent-sdk` 0.25 need to depend on 0.26 and be rebuilt to work with this release. A
  command that asks a question now gets every way it can end as an `Asked`.
- **`ask` and `deny` rules cover more spellings.** A rule for `git push` now also applies when
  options come first, as in `git -C api push`.
- **Questions show more.** The command in a permission question spells out characters that
  can't be seen. `/mcp` shows a project's server in full before you approve it, and
  `servo mcp approve` prints what it approved.
- **More files stay closed to commands.** The default `sandbox.read_deny` covers more
  credential files, histories, and browser folders. Your own list still replaces it.
- **GitHub Copilot gets fewer variables.** Its program no longer gets your whole environment,
  only a short list.
- **Local models cost `$0`.** Models of Ollama, LM Studio, and llama.cpp count as free in
  `/cost`, `/usage`, and `servo usage`, and run with a cost limit. A price in your config still
  wins.
- **Sessions open a little faster.** On an M1 Pro, a session in a small repository was ready
  after 53 milliseconds instead of 57, and in a large one after 65 instead of 73.

### Fixed

- **Stopping a session at a goal's limit.** `servo session stop` could fail and say that the
  session's log could not be written.
- **Goals say when they were paused.** The line about a goal that was paused because its session
  closed could come too early or too late.
- **Unknown names with a colon are marked.** A name after an `@` that has a `:` in it now gets
  the red line too when no file has that name.

## [0.25.0] - 2026-12-29

### Added

- **Workflows.** Write a plan as headings in a `WORKFLOW.md`, and start it with `/<name>`.
  Servo runs its agents and commands in order, side by side, for each entry of a list, or
  again until a check passes, and hands results from step to step. `/workflows` shows a run
  live, repairs or stops it, and draws it as a diagram. `servo workflow check` finds
  mistakes before anything runs. You can also ask Servo to write one.
- **Sign in to GitHub without `gh`.** `/github` shows a code to enter on GitHub, and
  `servo github sign-in` does the same in a shell. `/auto-merge` and `#123`, which names an
  issue or a pull request by its number, then work without `gh`. You choose the private
  repositories that Servo may see. Without a sign-in, Servo uses the one of `gh` as before.
- **Automations that react to GitHub.** A run can start when checks fail, your review is
  asked for, something is assigned to you or gets a label, or someone comments. When a fix
  fails too, the same session tries up to two more times. This needs `gh`, signed in.
- **Automations that go on in one session.** With `goes_to: continue` each run adds to the
  same session, and with `goes_to: dispatch` a small model picks the one that fits.
  `permissions: auto` has a model review the commands of a run.
- **Marks under unknown names and typos.** In the prompt, a red line goes under a command or
  a file that Servo can't find, and a gray one under a misspelled English word. `Ctrl+S` or
  a click offers corrections. The check runs on your computer. `tui.spelling` turns off the
  gray lines.
- **The tab shows how a session stands.** It has the session's name and says whether Servo
  works, needs you, or is done. `tui.tab_status` turns that off.
- **A line above what you missed.** `New since 14:02` marks what came while you were in
  another window, in terminals that report which window is in front.
- **Copy code with a click.** Click the language above a block of code to copy the block.
- **More of `servo rpc` for apps.** An app can now sign you in to GitHub, show pull requests,
  run auto-merge, manage Agent Plugins and MCP servers, and show an agent's conversation.

### Changed

- **Breaking: a newer log format.** Older versions of Servo can neither open a new session
  nor one that this version has continued.
- **Breaking: agents commit their own work.** Servo no longer commits what an agent leaves
  behind in its own worktree. The agent is told once before it ends, and commits or discards
  it. What an agent that was stopped or cut off had not committed stays in its worktree, and
  your session is told where it is.
- **Breaking: the sandbox opens the network.** Commands on macOS can now reach any address and
  listen on a port without a question, and tools such as `gh` and `curl` can check
  certificates. To keep the network closed, set `sandbox.network.mode` to `off` in
  `~/.servo/config.json`. A list of hosts in `network.allow` or `network.deny` without a mode
  now holds, and allows only the hosts you name.
- **Breaking: `/auto-merge` answers comments.** The model now replies to review comments
  under your name unless you turn that off with `auto_merge.reply`. A config that already
  turns it off keeps it off.
- **Breaking: the model pushes for `/auto-merge`.** It pushes, resolves comments, updates an
  outdated branch, and runs a failed check again by itself. Commits from your own turns are
  pushed only when you ask for it. A change in `.github/` no longer asks before the push,
  and the question to merge names it.
- **Breaking: plugins must be rebuilt for 0.25.** Plugins and applications built against
  `servo-agent-sdk` 0.24 need to depend on 0.25 and be rebuilt to work with this release. A
  slash command of a plugin now has to say what it does, with `SlashCommand::activity`.
- **Fewer questions from the sandbox.** Commands on macOS can read Servo's own config,
  sessions, and memory, and `~/.ssh/config`, but change none of them. Downloads by npm, pip,
  uv, Go, Bun, and Deno work without a question. `~/.cargo` stays closed for writing, so a
  build that needs new crates asks once.
- **Breaking: more files stay closed to commands.** The default `sandbox.read_deny` now covers
  more credential files, prompt histories, and browser folders. A command that needs one asks.
  Commands can send what they can read, so add the folders that matter to you. Your own list
  replaces the default one.
- **No network for runs that strangers can start.** On macOS an automation's run has none,
  whatever your config says, when somebody who can't write to the repository had a say in it,
  or when its script reads from the web. Such a run can't push.
- **The theme follows your terminal.** The new default `auto` is dark or light, whichever
  your terminal is, and changes with it. Set `theme` to `dark` for the look of before, or
  name a theme for each of the two.
- **Easier to read while Servo works.** Replies fade in evenly, and quick commands stay long
  enough to be read. The line above the prompt says what happens in words, such as
  `Opening Session Inspector`, and hints are short sentences that name their command.
  `tui.motion` turns the fading off.
- **Lights around the prompt.** Two of them go around its border. Set `tui.prompt_lights` to
  `rainbow` for more colors or `none` for a plain border.
- **Easier to see what takes a click.** It lights up under the mouse, and the status line
  says what a click does. Questions and lists now all look and work the same.
- **Changed words stand out in diffs.** When a line replaces another, the words that differ
  have a stronger background.
- **Sessions open faster.** On an M1 Pro, a session in a small repository was ready after 61
  milliseconds instead of 151. In a large one whose config sets `project_dirs`, it took 73
  milliseconds instead of 4 seconds.
- **Faster steps, long replies, and lists of sessions.** On Linux, a step in a Git checkout of
  20,000 files spends 50 milliseconds outside the model instead of 159, and `servo session ls`
  with 1,500 sessions takes 56 instead of 134. Long lists and tables are drawn faster too.
- **Clearer reasons for a refused command.** When Servo can't check a command, the reason
  names the part at fault, such as a variable that is only known when the command runs.
- **One new prompt after the upgrade.** Some of Servo's texts for the model changed, so a
  session from before pays for its whole conversation once more.

### Fixed

- **Diagrams with long labels.** One with a text that did not fit showed its source. Such a
  text now has a number on its line and is listed under the diagram.
- **Diagrams with names such as `Opt` or `End`.** Sequence diagrams with such names, or with
  `#` or `;` in a message, are drawn too.
- **The conversation stays where you scrolled.** Writing or sending a message no longer moves
  it.
- **Quitting right after `/fork`.** The new session's process could stay for up to 10 minutes.
- **Agent Plugins with SSH settings in Git.** Adding or updating one failed when your Git
  settings turn `https` addresses into `ssh` ones.

## [0.24.1] - 2026-12-29

### Fixed

- **Your home folder is protected.** Servo now refuses commands that delete or move it,
  such as `rm -rf ~`. The notes of 0.24.0 promised that, but it did not work.
- **File rules that start with `~/` work.** Entries of `permissions.files` such as
  `~/notes/**` were ignored when Servo checked a command before running it.
- **Reading in your home folder needs no review.** Commands that only read and name `~` or
  `$HOME`, such as `find ~/code -name notes.md`, run like those with the whole path. In
  `auto` they could be refused.
- **`dir: "~"` works.** The model can start a command in your home folder this way.

## [0.24.0] - 2026-12-29

### Added

- **A model checks commands from the start.** The first setup asks who checks the
  commands that could change something: a small, cheap model of the same provider
  (recommended), another model, you, or nobody. Each choice shows an estimated cost and
  who receives the commands. Without a choice, the small model does it, such as Claude
  Haiku beside Claude Opus.
- **Servo in your editor.** `servo acp` runs Servo in the agent panel of Zed, the
  JetBrains IDEs, and other editors that speak the Agent Client Protocol. Questions and
  changes show up there, and you can open the same session in a terminal. Commands in
  the sandbox can no longer write `.zed/settings.json`.
- **Automations that notice something new.** Besides set times, a run can start when a
  branch has new commits, files change, one of your sessions ends, or a script finds
  something. On a Mac you can ask the model for the script. You see all of it before it
  runs, and a sandbox holds it to the hosts, files, and secrets it asked for.
  `servo automation test` shows what a check finds and starts nothing.
- **Twelve more kinds of Mermaid diagrams.** The terminal draws pie, quadrant, Sankey,
  XY, and radar charts, mindmaps, user journeys, requirement and C4 diagrams, kanban
  boards, packets, and treemaps.
- **Notifications from automations.** A run can show you one with `notify`, for example
  when it found something. `tui.notifications.detached` set to `off` turns them off.
- **Say how the model should write.** `session.output_instructions` in your config
  replaces the last line of the system prompt. That line now asks for plain language,
  with diagrams where they help. An empty text removes it.
- **The Servo mark behind an empty conversation.** It is faint, turns slowly, and goes
  away with your first message. `tui.logo` in your config takes `moving`, `still`, or
  `off`.
- **More of `servo rpc` for apps.** An app can now hold chats outside a project, limit
  what one session spends, and send lines of a file with a message. `servo --help` no
  longer lists the command, which still runs.

### Changed

- **Breaking: `auto` is the default mode.** A model now reviews commands that no rule
  decides and that do more than read, which costs tokens and some time. To run
  everything without a review as before, set `"permissions": { "mode": "all" }` in
  `~/.servo/config.json`. If no model can review, a session starts in `manual` and says
  why, and `servo run` stops before it sends anything, so name a mode with
  `--permissions` in scripts.
- **Breaking: automations ask before commands.** One without `permissions` in its file
  now runs in `manual`, unless your config sets the mode `all`. It waits for your answer
  to each command that no rule allows. Allow the commands it needs, or write
  `permissions: all` in its file.
- **Breaking: a project can't choose `all`.** `permissions.mode` set to `all` in a
  project's `.servo.json` is an error unless your own config says `all` too.
- **Breaking: plugins must be rebuilt for 0.24.** Plugins and applications built
  against `servo-agent-sdk` 0.23 need to depend on 0.24 and be rebuilt to work with
  this release.
- **`servo run` looks like the conversation.** In a terminal it lists every command with
  its result and time, shows the last lines of a failed one, formats the answer as it
  arrives, and ends with the time and cost. Output to a file or another program stays
  plain, and `--json` is the same as before.
- **Diagrams with colors and closed edges.** Each kind of node has its color, and
  decisions have round corners that meet their sides.
- **Much faster with large sessions.** On Linux, opening a session of 3,000 turns went
  from 1.8 to 1.1 seconds, `servo usage` over 1 GB of sessions from 10.9 to 1.9 seconds,
  and a command that prints 100 MB from 5.8 to 2.4 seconds.
- **Faster menus that show their progress.** Turning off a plugin or choosing a theme no
  longer searches a large project again and again. What takes longer than a moment shows
  that it is at work.
- **Changed skills keep the prompt cache.** When a skill, an agent, a command, or an
  `AGENTS.md` changes, a reloaded or resumed session keeps its system prompt and tells
  the model what changed. It no longer pays for the whole conversation again, and Claude
  keeps its earlier thinking. A session from before this release gets a new prompt once.
- **`servo usage` reads less.** A session that closes keeps its totals beside its log, so
  a report no longer reads the whole conversation. Sessions closed by older versions are
  still read in full.
- **`/auto-merge` starts fixing earlier.** The model starts at the first failed check or
  review comment and pushes its fixes together once the running checks are done. The
  line under the prompt counts them, such as `✕2 ◜ 18/21`.
- **Decision models only review commands.** A model that its provider marks as one, such
  as Jev, can't be chosen for a conversation. `/permissions` lists it as a reviewer.

### Removed

- **No note about the previous session.** After `/new`, `/clear`, or a switch, the next
  session no longer starts with a line that names the one before. `/sessions` lists it.

### Fixed

- **Shift in words on a Mac.** Some fonts draw `⇧` as a thin outline, so keys held with
  Shift now show as `Shift+Enter`. The other keys keep their symbols.
- **`/auto-merge` in SHA-256 repositories.** It could not open or push a pull request
  in a Git repository that uses SHA-256. If opening one fails, Servo can now try again
  after your next message.

### Security

- **Breaking: `sudo` is refused.** So are a few commands that can destroy a system: deleting
  `/`, your home folder, or a system folder, erasing a disk, and shutting down. This
  holds in every mode. A rule in your own config that spells one out, such as
  `"sudo": "ask"`, takes it back. Everyday commands such as `rm -rf build` run as before.

## [0.23.0] - 2026-12-28

### Added

- **Keep going until a goal is met.** `/goal all tests pass` has Servo start turn
  after turn until that is true. The model has to show evidence, a second look
  compares it with what ran and changed, and you can add a check of your own, such
  as `cargo test`. At $5 or 50 turns Servo asks whether to go on. `goals.limits` in
  your config changes both.
- **Memory between sessions.** The model keeps short notes about you and your
  project, such as a port or a decision, and later sessions start with them. Each
  one shows in the conversation when it is saved. Look through, edit, or remove them
  with `/memory` or `servo memory`. They stay in your home folder. With
  `memory.approve` set to `model`, each waits for your yes, and
  `servo plugin disable memory` turns all of it off.
- **Automations.** Ask for a task at set times, such as every weekday at 9, and
  Servo starts it by itself, with every window closed. You see the whole automation
  before you turn it on, and `/automation` or `servo automation` shows its runs. A
  run that has a question waits for you. A run may cost $2, one automation $10 a
  day, and all of them together $25 a day unless you change that.
- **Take a pull request to its merge.** `/auto-merge` watches the pull requests of
  your session on GitHub, has the model fix failed checks, conflicts, and review
  comments, and pushes the fixes. You choose whether it never merges, asks first, or
  merges by itself. It needs `gh`, signed in. The pull requests of a session also
  stand under the prompt, with a mark for their state.
- **Hooks of Agent Plugins run.** They can stop a command, give the model text, or
  keep it working, and can never approve a command. Servo shows the exact command of
  each hook before you install the plugin.
- **Update your Agent Plugins.** `servo plugin update` shows what differs, with what
  runs outside the sandbox first, and asks. A new version has to be known for 7 days
  before Servo takes it, and `--latest` takes it now. With `packages.auto_update`
  Servo looks once a day by itself. It is off by default.
- **Agent Plugins on the `/plugin` page.** Add one with `a`, update it with `u`,
  remove it with `x`, and change its settings with `s`, without leaving the session.
- **Move through the conversation.** `Ctrl+O` puts a cursor in it. The arrow keys go
  from item to item, `Enter` opens and closes one, `c` copies it, and `Esc` goes back
  to your draft. `/` searches the whole session.
- **Click in the terminal.** A click opens an item in the conversation, places the
  cursor in the prompt, and selects a row of a list. On a question about permission
  or trust a click only marks the answer, and `Enter` chooses it.
- **Your own context files.** `~/.servo/AGENTS.md` and `~/.servo/CONTEXT.md` apply to
  every project. The project's own files win where they differ.
- **MCP servers from `.mcp.json`.** Servo reads the file that Claude Code uses in a
  project. Its servers load once you trust the project and approve each one.
- **A config that other tools can share.** `~/.agents/servo.json` takes the same
  settings as `~/.servo/config.json`, which wins over it.
- **Markdown in the prompt field.** What you type has the colors of a reply, and code
  in a fence is highlighted. The model gets your text exactly as you typed it.
- **Wait for a time.** The model can use `wake --in 10m` to look again later at
  something outside your computer, such as a review. `/jobs` lists it.
- **More of `servo rpc` for apps.** An app can now search, rename, keep, pin, archive,
  delete, export, and fork sessions, read their records, record speech, and retry a
  turn that failed.

### Changed

- **Breaking: `Ctrl+O` browses.** It used to open the newest output. In
  `keybinds.json` the action `transcript.toggle_output` is now `transcript.browse`,
  and the keys of the cursor are in the new context `browse`.
- **Breaking: shorter paths in output.** Commands print paths in your home folder with
  `~`. Scripts should use `--json`, which still has whole paths.
- **Breaking: plugins must be rebuilt for 0.23.** Plugins and applications built
  against `servo-agent-sdk` 0.22 need to depend on 0.23 and be rebuilt to work with
  this release.
- **Mac keys as symbols.** On a Mac the terminal shows `⌃O` instead of `Ctrl+O`. Set
  `tui.key_names` to `words` to have the words back.
- **Faster starts in large projects.** Servo checks the files it already knows first
  and looks through the rest of a trusted project once the session is ready. A new
  skill, agent, or `.servo.json` elsewhere in the project is asked about at the next
  start.
- **The model knows how to start agents.** The first message that names an agent with
  `@` also brings the help of `agent start`.

### Removed

- **Breaking: `agent run` is gone.** `agent start` is the one way for the model to
  start an agent, and the answer comes to the session as a message. Change skills and
  instructions that name `agent run`.

### Fixed

- **The branch in the title row stays current.** It follows a checkout made outside
  Servo.
- **Questions after a turn stay on screen.** One that came right when a turn ended
  could vanish.
- **Long output is complete on a busy machine.** The end of what a command printed
  could be missing.
- **`/reload` before the first message.** It now applies changed `tui` settings.

### Security

- **Breaking: a project's hook can't allow reruns.** When the sandbox refuses a
  command, only a `permission_request` hook in your own config can allow it to run
  again with more access. A project's hook can still refuse, and otherwise you are
  asked. Move such a hook from `.servo.json` to your config.

## [0.22.0] - 2026-12-28

### Added

- **Install Agent Plugins.** `servo plugin add owner/repository` installs a plugin
  made for Claude Code or for the Agent Plugins specification, with its skills,
  commands, agents, MCP servers, and the programs in its `bin/` folder. Servo
  first shows what is in it and what it runs outside the sandbox, then asks. Any
  variable of your environment that it wants, and any npm package it needs, is a
  question of its own. `servo plugin rm` removes it. The hooks of Agent Plugins do
  not run in this version.
- **Update from the terminal with `/update`.** It installs the newest release, and
  the next start of `servo` uses it. A `servo` from Cargo is not replaced, and the
  command to run instead is printed.
- **Let Servo update itself.** `/update auto on` installs a new release when a
  terminal starts, at most once a day, and says so in one line. It is off by
  default. `update.auto` in your config is the same setting.
- **Run a dev server in the sandbox.** On macOS the model can now start a server
  as a job that names its port, such as `job start --port 5173 -- npm run dev`.
  Servo asks you the first time: once, for this session, or always in this
  project. A job whose server other computers could reach is ended.
  `sandbox.network.listen` in your config allows ports without a question, and
  `sandbox.network.connect` names the local ports that commands may connect to.
- **Short forms of most flags.** `-e` is `--effort`, `-w` is `--worktree`, `-j` is
  `--json`, and `-y` is `--yes`, with the same meaning in every command except
  `servo mcp`, whose letters follow `claude mcp add`. Flags that loosen what a run
  may do have no short form.
- **Open an agent that is still running.** `servo session resume` with an agent's
  ID opens the session it runs in, with the agent in front. It used to refuse.
  `servo session ls` marks agents with `(agent)`.
- **More of `servo rpc` for apps.** An app can now draw a conversation, set up
  providers and models, change settings and agents, and list projects and their
  files.

### Changed

- **Breaking: skills are trusted by name.** Once you trust a project, a change to
  one of its skills does not ask again, also when you pull it. A skill with a new
  name, `.servo.json`, and agent definitions still ask. Review changes to skills
  as you review code. A project you trusted before this release may ask one last
  time.
- **Breaking: sessions of the whole repository.** `servo session ls` lists the
  sessions of every worktree, with a `DIR` column that says where each one works.
  `servo -r` without an ID can open one from another worktree when your checkout
  has none that fits. `servo run -r` keeps to your checkout.
- **Breaking: a newer log format.** Older versions of Servo can neither open a new
  session of this one nor join one that is running.
- **Breaking: plugins must be rebuilt for 0.22.** Plugins and applications built
  against `servo-agent-sdk` 0.21 need to depend on 0.22 and be rebuilt to work
  with this release.
- **Help in color.** `--help` has bold headings and cyan commands and flags in a
  terminal. It stays plain when it is piped or `NO_COLOR` is set.
- **Tables that fit your terminal.** Lists such as `servo session ls` shorten long
  text and leave out columns that do not fit, and name those below the table.
  Session IDs show their first 12 characters, which every command accepts. Piped
  output is never cut.
- **A smoother spinner in kitty and Ghostty.** It is a turning arc there. Other
  terminals show the one they had.
- **Faster starts.** Servo looks through a large project once when it starts
  instead of three times, and the first message of a session goes out sooner.

### Fixed

- **`/diff` shows agents that end quickly.** The changes of an agent that had
  only just started and ended could be missing until you pressed `Ctrl+R`.

## [0.21.0] - 2026-12-28

### Added

- **Name an issue or pull request with `#123`.** Type `#` in the prompt to pick
  one of the project's GitHub repository, and its title and text go to the model
  with your message. Servo reads them through `gh`, the GitHub CLI, with your
  login, in projects you trust. Each number has the color it has on GitHub. When
  one cannot be read, the message goes out as typed and Servo says why.
  `github.repo` in a project's `.servo.json` names another repository, and
  `github.include_body: false` in your config sends titles only.
- **Hooks can tell the model something.** A `session_start`, `user_message`, or
  `tool_after` hook that returns `{"context": "..."}` adds that text to the
  conversation. A dim line shows what each one said, and `/inspect` has all of it.
  `tool_after` hooks now also get the call as it ran, in `tool_input`.
- **Hooks can keep a turn going.** The new event `pre_turn_end` fires when the
  model has given its answer. A hook that blocks it, such as one that finds the
  tests have not run, sends its reason to the model and the turn goes on, up to
  five times.
- **Usage counts deleted sessions.** `/usage` and `servo usage` go on counting
  what a deleted session or a `--no-session` run used. Token counts, folder, days,
  and models stay in `~/.servo/usage/kept.jsonl`, with nothing that was said.
  Delete that file to forget them. Sessions deleted before 0.21.0 stay uncounted.
- **More figures in `servo usage --json`.** `estimated_requests` and
  `estimated_cost_usd` say how much is an estimate, and `scope.deleted_sessions`
  how many deleted sessions are counted.
- **`servo rpc` for Servo's own apps.** An app can start it to list, open, drive,
  and stop sessions. Its messages can change with any version, so use `servo run`
  and `servo session send` in scripts.

### Changed

- **Breaking: a long command becomes a job.** A command of the model that reaches
  `bash.default_timeout_s`, two minutes unless you set it, goes on as a background
  job instead of being killed, and the model hears when it ends. One for which the
  model set a time limit is still killed at that limit. `servo run` waits for
  such a job unless you set `--max-time`.
- **Breaking: `nohup` and a leftover `&` are refused.** When the model leaves a
  process behind that way, nothing runs and it is told to use `job start`, so you
  see the process in `/jobs` and can stop it. A `&` that the same command later
  waits for or stops still works.
- **Breaking: usage counts more of what you pay for.** `/usage`, `/cost`,
  `servo usage`, and token and cost limits now include `/btw` questions, session
  titles, and requests that were cut off, whose part is an estimate. You can reach
  a limit a little sooner. `servo provider test --probe` is counted in
  `servo usage` too.
- **Breaking: one-hour cache writes cost more.** They count at twice the input
  rate, as Anthropic charges, unless you set `caching.write_per_mtok`. This applies
  to the figures of past sessions too.
- **Breaking: a newer log format.** Older versions of Servo cannot open a session
  this one wrote.
- **Breaking: plugins must be rebuilt for 0.21.** Plugins and applications built
  against `servo-agent-sdk` 0.20 need to depend on 0.21 and be rebuilt to work
  with this release. Those that work out prices or read usage reports need a
  change first.
- **See sooner what a command is for.** The description of a command shows while
  the model is still writing it. A session begun before the upgrade misses the
  provider's prompt cache once, so its next request can cost more.
- **New marks in multiple-choice questions.** A question that takes several
  answers marks a checked choice with `✓` and an unchecked one with `○`, in place
  of `[x]` and `[ ]`.
- **A redesigned docs site.** [getservo.dev](https://getservo.dev) has a new layout
  and home page. The configuration reference is split into shorter pages, and every
  Servo event has a section of its own.

### Fixed

- **The title line keeps context and cost.** It shortens a long folder and branch
  before it leaves out the context percentage or the cost, so both still show in
  worktrees with long names.

### Security

- **Quoted text cannot pose as another block.** Servo puts tags around the files,
  skills, and shell output in a message. Text in one of them can no longer begin or
  end a block of another kind, such as a file that contains a skill's tag.

## [0.20.0] - 2026-12-27

### Added

- **Install Servo without Rust.** A script downloads the release for your system,
  checks it against the release's checksum, and puts `servo` in `~/.local/bin`.
  There are files for macOS and Linux, on arm64 and x86_64. `cargo install`
  still works.
- **Update with `servo update`.** It installs the newest release in place of the
  one you run, or the one you name with `--version`. `--check` only says whether
  there is a newer one. A `servo` from Cargo is not replaced, and the command to
  run instead is printed.
- **Hear about new versions.** The terminal interface looks for a newer release
  at most once a day and says so in one line. The request to GitHub sends nothing
  about you or your version. Set `update.check` to `false` in your config to turn
  it off.
- **Remove Servo with `servo uninstall`.** It lists what goes and what stays, and
  asks first. Your config, sessions, and secrets stay unless you add `--data`.
  Even then, worktrees with uncommitted or unmerged work, exported sessions, and
  files that Servo did not make are left. `--dry-run` only prints the list.
- **Name your agents with `@name`.** Type `@` in the prompt and pick one of your
  agents, as in `fix the parser, then have @reviewer check it`. Your session
  writes the agent's task and starts it when its part is due, or messages one that
  is already running. `@reviewer` alone is enough when the conversation says what
  to do, and naming it twice asks for two. Agents stand above the files in the
  list. When a file has the same name, `@./reviewer` is the file.
- **One config for several versions of Servo.** `experimental` in your user config
  takes the same settings as the root of the file. A version that does not know a
  setting there ignores it, where at the root it would refuse to start. The root
  wins when both have a setting, and `servo doctor` lists what was ignored.
- **List the sessions Servo cannot read.** `servo session ls --unreadable` prints
  the ID of each one, from every directory, with the reason.
- **Help for every subcommand.** `--help` and `-h` right after a subcommand of
  `agent`, `job`, `context`, or `wake`, such as `agent start --help`, print the
  usage and options of that subcommand. The model no longer gets an error when it
  asks that way.

### Changed

- **Breaking: new keys in the completion list.** `Tab` and `Shift+Tab` move
  through the list, as `Down` and `Up` do, and `Tab` takes a row only when it is
  the only one. `Enter` puts an agent, a file, or a skill in the line with a space
  after it, and the next `Enter` sends. The defaults of `completion.previous`,
  `completion.next`, and `completion.complete` changed to match.
- **`Enter` runs the command you pick.** On a slash command in the list, or on an
  argument you moved to, one `Enter` runs it. `/rename` is put in the line
  instead, because it needs a name.
- **The list stays open for longer names.** With `@echo` typed in full, `@echo2`
  is still offered below it. When no longer name is left, the list closes.
- **Breaking: `paste` no longer colors agents.** A theme of yours that sets
  `paste` now colors only pasted text. Agents have a key of their own, `agent`.
  In the default colors, pasted text is a paler purple.
- **Breaking: `experimental` settings now apply.** Servo read nothing in
  `experimental` before. If your user config has settings there, they now take
  effect.
- **Breaking: a newer log format.** Older versions of Servo cannot open a session
  this one wrote.
- **Breaking: plugins must be rebuilt for 0.20.** Plugins and applications built
  against `servo-agent-sdk` 0.19 need to depend on 0.20 and be rebuilt to work
  with this release. Those that provide configured hooks, or add names to the list
  after `@`, need a change first.
- **One warning for the same problem.** When several sessions, agent files, or key
  bindings have the same problem, one warning names or counts them. Going back to
  an older Servo no longer prints a line for every newer session.
- **What you tell an agent stays your words.** The model of your session now reads
  what you told an agent with `/agents` as a message from you, not from Servo.
- **`worktree_remove` hooks run outside a session.** `servo worktree rm` now asks
  them instead of refusing, and so does deleting a session whose worktree would
  go with it. A hook that blocks keeps the worktree, and Servo shows its reason.
  The hook gets no `session_id` there.

### Fixed

- **The title line shows how full the context is.** A figure such as
  `24% context` was missing from every terminal session. Programs that you run in
  the title or status line now get the context figures too.

### Security

- **Breaking: trust covers every file of a skill.** Changing a script, a
  reference, or any other file of a project's skill ends the project's trust, as
  a change to `SKILL.md` already did. A trusted project whose skills hold more
  than a `SKILL.md` is asked about once more after the update.

## [0.20.0-rc.2] - 2026-12-27

### Added

- **Name your agents with `@name`.** Type `@` in the prompt and pick one of your
  agents, as in `fix the parser, then have @reviewer check it`. Your session
  writes the agent's task and starts it when its part is due, or messages one that
  is already running. `@reviewer` alone is enough when the conversation says what
  to do, and naming it twice asks for two. Agents stand above the files in the
  list. When a file has the same name, `@./reviewer` is the file.

### Changed

- **Breaking: new keys in the completion list.** `Tab` and `Shift+Tab` move
  through the list, as `Down` and `Up` do, and `Tab` takes a row only when it is
  the only one. `Enter` puts an agent, a file, or a skill in the line with a space
  after it, and the next `Enter` sends. The defaults of `completion.previous`,
  `completion.next`, and `completion.complete` changed to match.
- **`Enter` runs the command you pick.** On a slash command in the list, or on an
  argument you moved to, one `Enter` runs it. `/rename` is put in the line
  instead, because it needs a name.
- **The list stays open for longer names.** With `@echo` typed in full, `@echo2`
  is still offered below it. When no longer name is left, the list closes.
- **Breaking: `paste` no longer colors agents.** A theme of yours that sets
  `paste` now colors only pasted text. Agents have a key of their own, `agent`.
  In the default colors, pasted text is a paler purple.
- **What you tell an agent stays your words.** The model of your session now reads
  what you told an agent with `/agents` as a message from you, not from Servo.
- **Breaking: a newer log format.** Older versions of Servo, 0.20.0-rc.1
  included, cannot open a session this one wrote.
- **Breaking: plugins that offer `@` names need a change.** Plugins built against
  `servo-agent-sdk` 0.20.0-rc.1 or older that add names to the list after `@` have
  to move to the new interface and be rebuilt.

## [0.20.0-rc.1] - 2026-12-27

### Added

- **Install Servo without Rust.** A script downloads the release for your system,
  checks it against the release's checksum, and puts `servo` in `~/.local/bin`.
  There are files for macOS and Linux, on arm64 and x86_64. `cargo install`
  still works.
- **Update with `servo update`.** It installs the newest release in place of the
  one you run, or the one you name with `--version`. `--check` only says whether
  there is a newer one. A `servo` from Cargo is not replaced, and the command to
  run instead is printed.
- **Hear about new versions.** The terminal interface looks for a newer release
  at most once a day and says so in one line. The request to GitHub sends nothing
  about you or your version. Set `update.check` to `false` in your config to turn
  it off.
- **Remove Servo with `servo uninstall`.** It lists what goes and what stays, and
  asks first. Your config, sessions, and secrets stay unless you add `--data`.
  Even then, worktrees with uncommitted or unmerged work, exported sessions, and
  files that Servo did not make are left. `--dry-run` only prints the list.
- **Help for every subcommand.** `--help` and `-h` right after a subcommand of
  `agent`, `job`, `context`, or `wake`, such as `agent start --help`, print the
  usage and options of that subcommand. The model no longer gets an error when it
  asks that way.

### Changed

- **Breaking: plugins must be rebuilt for 0.20.** Plugins and applications built
  against `servo-agent-sdk` 0.19 need to depend on 0.20 and be rebuilt to work
  with this release. Those that provide configured hooks need a change first.
- **`worktree_remove` hooks run outside a session.** `servo worktree rm` now asks
  them instead of refusing, and so does deleting a session whose worktree would
  go with it. A hook that blocks keeps the worktree, and Servo shows its reason.
  The hook gets no `session_id` there.

### Security

- **Breaking: trust covers every file of a skill.** Changing a script, a
  reference, or any other file of a project's skill ends the project's trust, as
  a change to `SKILL.md` already did. A trusted project whose skills hold more
  than a `SKILL.md` is asked about once more after the update.

## [0.19.0] - 2026-12-27

### Added

- **See what your models cost with /usage.** `/usage` opens a screen with the
  requests, tokens, share from cache, and cost of each model. `Tab` moves
  between this session with its agents, this project, and all your sessions.
  The last two also list each day, `Enter` shows the days of a model or the
  models of a day, and `Left` and `Right` choose 7 days, 30 days, or all time.
  `/usage --since 2026-12-01` opens on all sessions from that day on.
- **Wait for output or for a time.** The model can go on as soon as a
  background job prints a given text, such as a server that says it is ready,
  and can ask to be woken after a set time to report on what still runs. A job
  such as a development server can be left out of a wait for all jobs.
- **Let Servo delete the oldest sessions.** Set `session.storage.over_limit` to
  `"delete"` and Servo deletes whole sessions, the least recently used first,
  when removing other files does not bring storage under its limit. Sessions
  that you keep, that are open, or that hold uncommitted or unmerged work stay,
  and Servo names what it deleted. The default still never deletes a session.
- **See which models Copilot Fusion used.** As a turn starts, two lines say how
  Fusion goes about your request and which models it picked, and the row that
  closes the turn names the ones it used, such as
  `Fusion used Opus 5.6 and GPT-5.5`. On `copilot/auto` the row says
  `Auto used` and the model.
- **See how much memory sessions use.** `/storage` and `servo doctor` show the
  memory that running sessions take.

### Changed

- **Breaking: one `wake` waits for jobs and agents.** `wake` replaces `job wake`
  and `agent wake`, which are now refused with the line to run instead. Change
  any instructions, skills, or agent definitions of yours that name them.
- **Breaking: plugins must be rebuilt for 0.19.** Plugins and applications
  built against `servo-agent-sdk` 0.18 need to depend on 0.19 and be rebuilt to
  work with this release. Those that read the transcript or provide the session
  library may need a change first.
- **Long sessions take much less memory.** A session keeps the newest part of
  its log in memory and reads older parts from the disk when you scroll to
  them.
- **Forks and takes are faster on macOS.** In a large repository, forking a
  session into its own worktree and taking its changes back need about half the
  time they did.
- **Copilot goes by its names.** The provider is shown as `Copilot`, its
  `fusion` and `auto` models as `Fusion` and `Auto`, and its other models by
  their names instead of their IDs. A `display_name` in your config still wins.

### Fixed

- **A finished job starts one turn, not several.** The end of a background job
  is told once however many waits cover it, and a job that the model stops
  itself no longer wakes it.
- **Web addresses in replies are clickable.** An `http` or `https` address
  written out in a reply is a link, as a Markdown link already was, in
  terminals that support links.
- **A stopped command stops what it started.** When a command times out or is
  interrupted, the programs it had put in the background end with it instead
  of running on.
- **A dropped connection is retried.** A connection to the provider that breaks
  before the reply begins is retried and can move on to a backup model, instead
  of ending the turn.
- **Sessions with very large logs open.** A session whose log is over 256 MiB
  can be opened again.

### Security

- **An opened agent session keeps its limits.** An agent's session that you open
  yourself, such as with `servo session resume`, keeps the strictest permission
  mode chosen in a session above it, that project's rules, and your file
  entries for its checkout, and refuses a looser mode.
- **Changed file rules reach running agents.** A change to `permissions.files`
  applies to the sandbox of a running agent from its next command.
- **The Linux keychain connection is harder to cut.** The library that Servo uses
  to reach the keychain on Linux is updated, so another program can no longer
  cut Servo off from it with a malformed message (RUSTSEC-2026-0724).
- **A job started with `!` can't name a secret.** Only the `!` line itself can.
  What a job it starts asks of Servo counts as asked by the model.

## [0.18.1] - 2026-12-27

### Changed

- **Breaking: edits steering later runs are reviewed.** In `auto` mode, edits
  to CI workflows, skills, and agent definitions — the `workflows` and `actions`
  folders of `.github`, the `skills` and `agents` folders of `.claude`,
  `.servo`, `.agents`, `.pi`, `.codex`, `.gemini`, `.copilot`, `.cursor`,
  `.circleci`, `.buildkite`, and files such as `.gitlab-ci.yml` or
  `.travis.yml` — are reviewed like any other edit, and so is moving, copying
  over, or removing a folder that holds them.
- **A hidden secret wider than a word asks you.** When hiding a secret would
  take out more than one word of a command or script, such as a block over
  several lines, the reviewer is not shown it and Servo asks you instead.
- **Breaking: an agent works where you do.** An agent in a worktree starts in
  the folder of that worktree that matches the folder you work in, and the
  sandbox lets it write that folder and no more of the worktree than your
  sandbox allows of the checkout. It runs the hooks of the session that
  started it; handlers that only the folder it works in names do not run for
  it.
- **Breaking: no worktree through a link.** A worktree below `worktree.root`
  or inside the checkout whose path goes through a symbolic link is refused,
  naming the link and stopping. `worktree.root` is a personal setting now, so
  a project's `.servo.json` can no longer set it.
- **A finished command's token stops working.** The token of a call, job, or
  `!` command that has ended is refused by `session.rename` and
  `permissions.inherit`.
- **`--help` goes through the permission check.** An agent's `--help` or `-h`
  invocation is checked like any other, instead of skipping the check.
- **A read-only command's options must come first.** `uniq` with an option
  after the file it reads, as in `uniq a -c`, is no longer treated as
  read-only on its own and is reviewed.
- **Endpoint variables stay on your provider.** `SERVO_BASE_URL` and
  `SERVO_API_KEY_ENV` apply to the provider of your own default model — the one
  `SERVO_MODEL`, `-m`, `-c model.default`, or your user config names — and a
  project's choice of model no longer moves them. `servo provider show` prints
  the address or key source the variable sets and names the variable.
- **A provider on your machine is reached directly.** Requests to `localhost`
  and loopback addresses skip the proxy variables.
- **`servo run` refuses `SERVO_MODELS_DEV_URL` too.** A run started by the
  agent's bash tool refuses that variable along with the others that would
  redirect it.
- **A full connection list lets a silent one go.** With 64 connections open, a
  new one takes the place of the connection that has gone longest without
  sending its request line, and is closed without a frame only when all 64
  have sent theirs.

### Fixed

- **A runaway provider reply is cut off.** Servo refuses a reply holding more
  than 16 MiB of text, thinking, tool calls, and their data, more than 256
  tool calls, a streamed reply that has sent more than 256 MiB, and a whole
  reply longer than 16 MiB, and reads at most 1 MiB of an error body. Each
  error says what was too much.
- **A generated title is redacted.** The title from the summarizer is redacted
  as a whole before it is cut to length, so a secret spanning the cut no longer
  shows in part.
- **An agent's nested edits are reviewed.** An agent that works in the checkout
  rather than a worktree of its own no longer skips the review when the
  repository is nested inside yours.
- **Committing an agent's work has a time limit.** Each git command that
  commits what an agent left uncommitted gets 120 seconds, so a stuck git no
  longer holds up the agent's end, `agent stop`, or quit.
- **Provider errors drop control characters.** A message from a provider is
  cleared of control and bidirectional characters before its secrets are hidden
  and before it is shown.
- **Agent transcripts fence continuation lines.** Every line of an entry after
  its first is indented, so text in an entry cannot read as another entry.
- **A catalog provider on a loopback address is local.** `/provider add` treats
  any `localhost` name or loopback address as a local provider, as it did
  `localhost`, `127.0.0.1`, and `[::1]`.

### Security

- **Command names fold case as the file system does.** On macOS and Windows,
  command names are compared in the full case fold the file system uses, so a
  name holding a character such as `ß` or `ſ` matches the rule written for the
  name it runs as.
- **A question can't hide text.** A question, its title, and its choices that
  hold control or invisible characters are refused, so what you read is all
  there is to answer.
- **Servo reads git's files without following links.** Git's own files in a
  worktree are read only when they are plain files, and the sandbox no longer
  lets a command write the lock file of a linked worktree.

## [0.18.0] - 2026-12-27

### Added

- **Find a session by what was said in it.** `servo session search <text>` looks
  through the titles, messages, replies, and commands of every project. In
  `/sessions`, `/` searches titles and conversation, and `Enter` opens the
  session at the match. Secrets Servo knows are removed. See [how to
  search](https://getservo.dev/docs/use/sessions/#search-your-sessions).
- **Recall a prompt from any session with Ctrl+R.** `Ctrl+R` lists what you sent
  before in any session, newest first. Type to narrow the list, and press
  `Enter` to put a prompt in the field without sending it. In vim editing, it
  stays redo in NORMAL.
- **Export a session to read or share.** `servo session export <id>` writes the
  conversation as Markdown, or its events with `--json`, and `/sessions export`
  writes the one you are in. Secrets Servo knows are removed, but read an export
  before you share it. See [exporting](https://getservo.dev/docs/use/sessions/#export-a-session).
- **Archive sessions you are done with.** `servo session archive <id>` hides a
  session and its agents from the lists without deleting anything. Going on in
  it or `servo session unarchive` brings it back, and a search still finds it.
  See [archiving](https://getservo.dev/docs/use/sessions/#archive-a-session).
- **Delete a session for good.** `servo session rm <id>` or `/sessions rm` says
  what goes and what stays, then deletes the session with its agents, prompts,
  and cost. Worktrees with uncommitted, unmerged, or ignored files stay. Servo
  refuses a session that is running, that you keep, or that could hold the only
  copy of uncommitted changes.
- **Use GitHub Copilot as a provider.** Servo reaches Copilot through the
  installed Copilot CLI, signed in once with `copilot login`, so no key is
  needed. Pick **GitHub Copilot** in `/provider add`. Every command runs under
  your permission mode and sandbox. See the [copilot
  plugin](https://getservo.dev/reference/built-in-plugins/copilot/).
- **Use several models in one turn with Fusion.** `copilot/fusion` shows each
  step and its model as thinking, and takes `standard`, `high`, or `max` as its
  effort level. Servo counts what Copilot charged, at one US cent per AI credit.
  A cost limit on Fusion needs a `pricing` entry, which can be zero.
- **Arrange the title line and the status line.** `tui.components.titleline` and
  `tui.components.statusline` take templates such as `{model}`, `{cost}`, and
  `{branch:green}`, or a program whose first line Servo shows. A project can
  arrange templates but never name a program. See [how to write
  one](https://getservo.dev/docs/customize/tui/#write-a-template).

### Changed

- **Breaking: plugins must be rebuilt for 0.18.** Plugins and applications built
  against `servo-agent-sdk` 0.17 need to depend on 0.18 and be rebuilt to work
  with this release.
- **Models are known by their display names.** Servo shows a short name such as
  `Opus 5.6` or `GPT-5.2` wherever you read a model or provider. Set
  `display_name` to choose your own. Commands, flags, and config keep using the
  ID.
- **A calmer main view.** The conversation stands in a column of at most 120
  columns, which `tui.max_width` changes. Boxes that ask something no longer
  cover the transcript, and what needs you shows on a line of its own above the
  status line. An empty conversation shows a tip unless `tui.tips` is false.
- **Each turn closes with a summary.** A row says how the turn ended, how long
  it took, what it cost, and the lines it changed. The cost keeps up while its
  agents work.
- **Thinking and completions take less room.** A thought being written takes one
  row unless `tui.thinking_verbosity` is `"block"`. The completion list shows
  `tui.max_completions` rows, 8 by default, and 0 turns it off.
- **Your question stays in view.** While you read a longer answer, your question
  stays on the first row. On terminals of 130 columns or more, the `/btw`
  sidebar stands beside the conversation instead of over it.
- **Replies may use Markdown and mermaid.** The system prompt now tells the
  model it may reply in GFM Markdown with mermaid, in place of asking for an
  overview summary.

### Removed

- **Breaking: /system-prompt is gone.** Open the System prompt step in
  [`/inspect`](https://getservo.dev/reference/slash-commands/inspect/) instead, or run
  `servo session inspect --system-prompt` to print the prompt and the size of
  its parts.

### Fixed

- **Opening /agents stays on the newest agent.** The screen could open on an
  older agent when the newest was not in the list yet. It now waits for the
  newest.

## [0.17.0] - 2026-12-27

### Added

- **See what a session and its agents spent.** `/cost` shows the total and how
  much of each cost limit is used, split by agent, by message, or by model.
  `Enter` opens an agent or message in `/inspect` with the cost of each step.
  See [`/cost`](https://getservo.dev/reference/slash-commands/cost/).
- **Look through every release.** `/changelog` opens the release notes of the
  version you are running and every earlier one, and works offline. `/` searches
  the text of every release. See
  [`/changelog`](https://getservo.dev/reference/slash-commands/changelog/).
- **Keep working when a provider is down.** Set `model.backup` to a list of
  models, and a turn goes on with the next one when a provider is rate-limited,
  overloaded, unreachable, or still failing after retries. Servo says which
  model is answering. Set `model.backup_switch` to `"ask"` to be asked first.
- **Comment on changed lines in /diff.** Press `c` on a line to write a comment,
  and `s` to put your comments in the prompt with the lines they quote. `e`
  opens the file in your editor, and `i` shows the command that last changed it.
  See [comments](https://getservo.dev/reference/slash-commands/diff/#comments).
- **Bring a fork's changes back.** `/fork take` shows what a copy changed and
  copies it into the original's checkout, uncommitted. `--undo` puts back what
  was taken, and `servo session take <id>` does the same for a closed fork. See
  [how to take changes](https://getservo.dev/reference/slash-commands/fork/#bring-the-changes-back).
- **Start a fork from an earlier turn's files.** When you fork at an earlier
  turn and files have changed since, `/fork` asks whether the copy starts with
  the files of that turn or of now. `--files turn` or `--files now` answers it.
  The latest 100 turns are recorded, which `worktree.snapshots` changes.
- **Use an MCP server's prompts and resources.** A server's prompts are slash
  commands named `/<server>:<prompt>`, and `@<server>:<address>` adds a resource
  to your message. The model can list and read resources too. See [prompts and
  resources](https://getservo.dev/reference/built-in-plugins/mcp/#prompts-and-resources).
- **Choose the model that reviews commands.** In `/permissions`, press `r` on
  `Auto` to pick the reviewer. The list shows what each model costs and which
  companies receive your commands, and Servo asks before a company sees them for
  the first time. See [how to change
  it](https://getservo.dev/reference/slash-commands/permissions/#change-the-reviewer).
- **TypeSafe's Jev is a built-in provider.** The `typesafe` preset serves Jev as
  a decision model that can review commands, at $0.042 per million input tokens.
  `servo provider add typesafe --reviewer` sets it up with `TYPESAFE_API_KEY`.
  The `openrouter`, `opencode`, and `opencode-go` presets serve it too.
- **Start a background session from the list.** In `/sessions`, `Ctrl+N` takes a
  task and starts it in the background, in this project or a folder you choose.
  `Ctrl+Enter` also goes to it. Set `tui.start` to `"sessions"` to make plain
  `servo` open the list.

### Changed

- **Breaking: plugins must be rebuilt for 0.17.** Plugins and applications built
  against `servo-agent-sdk` 0.16 need to depend on 0.17 and be rebuilt to work
  with this release.
- **Breaking: a fork works in its own worktree.** `/fork`, `servo session fork`,
  and `--fork` put the copy in a git worktree on its own branch, with your
  uncommitted changes as one commit. Files git ignores are not copied. Pass
  `--here` to stay in the source's folder. See [where a fork
  works](https://getservo.dev/reference/commands/session/#where-a-fork-works).
- **Breaking: /plugin and /config open pages.** `/plugin` shows what each plugin
  gives you and applies a change without `/reload`, and `/config` shows every
  setting with its value, default, and choices. For the answer in the
  transcript, type a form such as `/plugin ls`, `/plugin enable`, `/config get`,
  or `/config set`.
- **Breaking: /undo shows changes before restoring.** `/undo` opens a page that
  lists the files each change would change back, re-create, or remove. Press
  `Enter` to see the lines and `r` to restore after a question. See
  [`/undo`](https://getservo.dev/reference/slash-commands/undo/).
- **Breaking: /worktree opens a page of worktrees.** It shows each worktree's
  branch, sessions, and uncommitted files, and lets you go to one, create one,
  or remove a free one. Type `/worktree ls` for the printed table. See
  [`/worktree`](https://getservo.dev/reference/slash-commands/worktree/).
- **See and change permissions from one page.** `/permissions` opens a page with
  the mode, your rules, the last 20 reviews, and the sandbox. Change a mode or
  rule there, or press `c` to check what would happen to a command without
  running it. See [`/permissions`](https://getservo.dev/reference/slash-commands/permissions/).
- **MCP servers are managed from a /mcp page.** `/mcp` lists your servers, those
  that need you first. Approve, log in, restart, add, or remove one there,
  without `/reload`. The key of a server you add is kept in the keychain. See
  [`/mcp`](https://getservo.dev/reference/slash-commands/mcp/).
- **See jobs and agents on their own screens.** `/jobs` shows the session's
  background jobs with their logs, and `x` stops one. `/agents` lists working
  agents, ended ones with their answers, and the definitions to start one from.
  `/jobs list` prints a table.
- **Side questions answer in a sidebar.** `/btw` shows its answer over the right
  of the transcript, where `c` copies it and `p` puts it in your prompt. Bare
  `/btw` opens the last question again. See
  [`/btw`](https://getservo.dev/reference/slash-commands/btw/).
- **Stored sessions take less space.** Servo stores only what changed between
  requests and packs a session's restore points when it ends. `storage.trim` now
  also covers `snapshots`, the recorded files of each turn, and those go first
  when a session is over its limit.

### Removed

- **/jobs no longer lists agents.** Use `/agents` for them. `/jobs list --only`
  is gone.

## [0.16.0] - 2026-12-26

### Added

- **Switch between sessions in one list.** `/sessions`, `Ctrl+G`, or `servo -s`
  lists the running sessions of every project, those that need you first, and
  this project's saved ones. `Enter` opens one while the session you leave keeps
  running, and `/` finds one by title or folder. See
  [`/sessions`](https://getservo.dev/reference/slash-commands/sessions/).
- **Answer a session without opening it.** Press `→` in the list to preview a
  conversation. You can send it a message, or answer its question or permission
  request, while you stay in your own session. A command too long to show in
  full can only be approved in the session itself.
- **Look through everything a session did.** `/inspect` lists every step in
  order, with views for commands, problems, permissions, and cost and time. A
  step shows its output, what let it run or why it was refused, and its time and
  cost. `/` searches it all. See
  [`/inspect`](https://getservo.dev/reference/slash-commands/inspect/).
- **See what the model was sent.** In `/inspect`, `m` on a step shows the system
  prompt, tools, and messages of its request, with what is new marked. `r` shows
  the exact body or the log records. On a reviewed command you also see what the
  reviewer was sent, what it decided, and why.
- **See which files changed and how.** `/diff` shows what the last turn did, or
  what changed since the last commit, in the session, or on the branch, and
  names the command that last changed each file. It changes no file, runs
  nothing the repository configures, and sends nothing to the model. See
  [`/diff`](https://getservo.dev/reference/slash-commands/diff/).
- **Browse every command in /help.** `/help` with no argument opens a screen of
  commands by topic, with your agents and skills after them. `/` searches it,
  and `Enter` writes the selected one in the prompt, ready to send.
- **Search keybinds and complete arguments.** `/keybinds` groups the bindings by
  where they work and searches them with `/`. The completion list now offers
  arguments for `/effort`, `/branch`, `/fork`, `/sessions`, `/diff`, and
  `/help`.
- **Attach images, PDFs, and recordings.** Press `Ctrl+V` for an image on the
  clipboard, paste or drag file paths, or name a file with `@path`, outside the
  project too. Servo never attaches a protected file, such as one in `~/.ssh` or
  in `sandbox.read_deny`. See [how to attach
  files](https://getservo.dev/docs/use/prompting-and-context/#attach-an-image-a-pdf-or-a-recording).
- **See sent images in the conversation.** Ghostty and kitty draw an image you
  sent under its file name, in resumed sessions too. Other terminals show the
  file name alone.

### Changed

- **Breaking: plugins must be rebuilt for 0.16.** Plugins and applications built
  against `servo-agent-sdk` 0.15 need to depend on 0.16 and be rebuilt to work
  with this release.
- **Familiar commands open screens.** `/sessions` now lists and switches
  sessions, with `/resume` as an alias, and `servo session` alone opens the list
  in a terminal. `/help`, `/inspect`, and `/keybinds` open their screens instead
  of printing a list or table.
- **Open sessions have a size limit.** A session and its agents stay under
  `session.storage.session_limit`, 1 GiB by default. Over it, the oldest restore
  points go first, then saved output and job logs of ended agents. A kept
  session drops nothing and stops at its limit.
- **Low disk space pauses some saving.** While the disk has under 1 GiB free,
  Servo warns and stops making new restore points and saving full command
  output. Job logs continue.
- **Temporary folders are emptied.** The folder that a session's commands use as
  `TMPDIR` is emptied when the session ends, or by the daily cleanup after a
  crash.
- **Restore points leave out large files.** A file over
  `checkpoints.max_file_size`, 50 MiB by default, is left out with a warning,
  and `/undo` leaves it as it is. This key and `checkpoints.max_history` are
  refused in a project's `.servo.json`. See [large
  files](https://getservo.dev/reference/built-in-plugins/checkpoints/#large-files).
- **Logs stay small.** The diagnostic log begins a new file each day and at 25
  MiB, keeps up to six earlier days, and holds at most 50 MiB in all. The
  sandbox's log of refused connections keeps at most 10 MiB.
- **Lost thinking is named once per switch.** Switching to a model that cannot
  read earlier thinking says so once, naming the model. The thinking stays in
  the conversation and is sent again if you switch back.
- **Edited messages keep their files.** A file attached to a message you edit or
  recall returns as a placeholder, and deleting that sends the message without
  the file. In a line from the input history or edited with `Ctrl+E`, `@`
  attaches only files inside the project folder.

## [0.15.0] - 2026-12-26

### Added

- **Let a model review commands.** In the new `auto` permission mode, a second
  model reviews commands that no rule decides. Harmless ones run, and risky ones
  are refused with the reason. You are asked when refusals add up or a review
  fails. Choose it with `/permissions auto` or `Ctrl+P`.
- **Your rules still come before the reviewer.** In `auto` mode, your `ask` and
  `deny` entries apply first and commands that only read run at once. Plain
  project edits skip the review when the sandbox and a restore point confirm
  they can be undone. MCP calls that `manual` would ask about are reviewed too.
- **Choose the reviewer and its policy.** Set `model.permissions` to an ordinary
  model or a decision model such as TypeSafe's Jev, and describe your policy in
  plain words with `permissions.auto.allow` and `auto.flag`. A project can add
  `auto.flag` entries but cannot choose `auto` or its reviewer. See the
  [reviewer plugin](https://getservo.dev/reference/built-in-plugins/reviewer/).
- **See what was reviewed.** `/permissions` lists the last 20 reviews with their
  answers, `servo permissions check` reports `review`, and `servo doctor` names
  the reviewer. Reviews count toward token and cost limits. `reviewer.disabled`
  turns the plugin off and leaves `auto` unavailable.
- **Set up a provider without editing JSON.** With no model configured, `servo`
  opens a [guided setup](https://getservo.dev/docs/setup-provider/): pick a provider, give its key,
  wait for a free check, and choose a model. `/provider add` opens the same
  setup, and `/provider` lists, removes, and tests providers.
- **Manage providers from scripts.** `servo provider add|ls|show|rm|test` works
  without asking anything. `ls` and `show` never print a key, and they are the
  only two that the model's `bash` tool can use. See the [command
  reference](https://getservo.dev/reference/commands/provider/).
- **Start from a provider preset.** A preset fills in the address, API, and
  prompt caching, so an entry needs only its key. Sixteen hosted and three local
  presets ship. Setup finds Ollama, LM Studio, and llama.cpp on your machine,
  and can search the other providers of the models.dev catalog.
- **Choose from every provider's models.** `/model` lists the models of all your
  providers with their context window, price, effort levels, and what switching
  costs. `Enter` uses one for this session, and `Ctrl+S` also starts new
  sessions on it. See [`/model`](https://getservo.dev/reference/slash-commands/model/).
- **Native Anthropic, OpenAI, and Google APIs.** Servo speaks Messages,
  Responses, Generate Content, Interactions, and the `systemone` decisions API,
  and uses each provider's own prompt caching. A gateway can choose an API by
  model with `api_by_model`. Settings an API does not take are refused with an
  error naming them.
- **See what Servo knows about your models.** `servo provider test <name>`
  prints each model's context window, effort levels, input kinds, and structured
  output, with the source of each fact. `--probe` also sends a few short billed
  requests to find settings the model rejects. See [its
  reference](https://getservo.dev/reference/commands/provider/#test).
- **Keep stored sessions under a disk limit.** At most once a day, Servo removes
  restore points, saved output, and job logs unused for 30 days, then more from
  the least recently used sessions above 16 GiB. Conversations are always kept.
  Change this with the `session.storage` keys.
- **See and trim what sessions store.** `servo storage` and `/storage` show
  usage and what goes next, and `servo storage trim` or `/storage trim` removes
  files now. Protect a session with `servo session keep <id>` or
  `/sessions keep`.
- **Get told when a session needs you.** When the terminal is not in front,
  Servo shows a notification in Ghostty, kitty, WezTerm, or iTerm2, and rings
  the bell in others. Set `tui.notifications.on` to choose between `needs_you`,
  `error`, and `finished`. See the [settings](https://getservo.dev/reference/built-in-plugins/tui/).
- **Hear from sessions no terminal shows.** With `tui.notifications.detached`
  set to `"system"`, such a session sends a system notification on macOS or
  Linux. Other open Servo terminals show a line about it too.

### Changed

- **Breaking: a newer session log format.** Older versions of Servo cannot open
  a session this release wrote, though this release still opens older sessions.
  Logs and `servo run --json` streams carry schema version 9.
- **Breaking: plugins must be rebuilt for 0.15.** Plugins and applications built
  against `servo-agent-sdk` 0.14 need to depend on 0.15 and be rebuilt to work
  with this release.
- **Breaking: projects can't set max_history.** `checkpoints.max_history` in a
  project's `.servo.json` is now a configuration error, so remove it there. The
  first restore point after your latest message is always kept beyond the cap.
- **Known addresses get their provider's defaults.** A provider entry with no
  `preset` and no `api` whose `base_url` is exactly a built-in provider's now
  gets that provider's API and caching. Set `api` to keep another, such as
  `chat_completions`.
- **Model limits are checked before sending.** What a model supports now also
  comes from the provider's saved model list and the models.dev catalog. Request
  options and attachments it is known not to support are refused, naming the
  source. `/effort` names where its levels come from. Your config still wins.

### Fixed

- **Harmless headers no longer hide folder names.** A configured header that
  never carries a credential, such as `anthropic-beta` or `user-agent`, is not
  treated as a secret, so its value no longer hides a folder of the same name.
  Other header values are still redacted.
- **Servo opens in very large projects.** Starting in a folder such as your home
  directory no longer repeats a failed trust check that could run into its time
  limit. `Ctrl+C` now always leaves while Servo waits to open.
- **Spent quota is not retried.** A provider reply of `402` reporting
  `insufficient_quota` is treated like spent credit.

## [0.14.0] - 2026-12-25

### Added

- **Sessions run on without their terminal.** Closing the terminal, losing the
  connection, or typing `/detach` leaves the turn, its agents, and background
  jobs running. Come back with `servo -r`. A session left with nothing to do
  ends after 10 minutes and is saved. See [Leaving a session
  running](https://getservo.dev/docs/use/detach/).
- **Choose what quitting does to running work.** `/quit`, and `Ctrl+C` on an
  empty prompt, offers `Detach` or `Stop` when a turn, an agent, or a job is
  still running. While another terminal shows the session, `/quit` closes only
  yours.
- **Decide what happens while you are away.** `session.on_disconnect` sets what
  a lost terminal does to the session, and `session.on_ask_detached` how long a
  question waits when no terminal shows it. By default it waits without a limit.
  See [What goes on while you are
  away](https://getservo.dev/docs/use/detach/#what-goes-on-while-you-are-away).
- **Get notified about detached sessions.** Servo sends a system notification
  when one needs you, stops with an error, or finishes work that took at least
  30 seconds or used an agent, and shows a line in other open terminals. Set
  `tui.notifications.detached` to `"off"` to turn the system notifications off.
- **Use one session in several terminals.** All show the same conversation and
  waiting messages, any can type, and the first answer to a question counts.
  Each keeps its own draft, scroll position, and theme.
- **Switch sessions without stopping work.** `/new`, `/resume`, `/fork`, and
  `/worktree new` leave the session you were in running and say what is still
  going in it. `/fork` now works during a turn.
- **List and stop running sessions.** `servo session ls` shows whether a running
  session is `working`, `needs you`, or `idle`, and `--running` lists only
  those, from every folder. `servo session stop <id>` or `--all` ends the work
  and saves the session.
- **Start a run and leave it.** `servo run --detach` (`-d`) prints the session's
  ID and exits while the run goes on with its limits and permissions. `--name`
  names it, and `--on-ask wait` keeps a question for you. See [Start a run and
  leave it](https://getservo.dev/docs/use/scripting/#start-a-run-and-leave-it).
- **Wait for a session's answer.** `servo session wait <id>` prints the last
  answer and exits as `servo run` would have, also after the session has ended.
  `--timeout <seconds>` gives up with exit code `124`. See [Wait for the
  answer](https://getservo.dev/docs/use/scripting/#wait-for-the-answer).
- **Send a message to a session.** `servo session send <id> <message>` reaches a
  running or saved session. `--steer` delivers it to the running turn,
  `--attach` adds a file, and `--wait` waits for the answer. See [Send a message
  to a session](https://getservo.dev/docs/use/scripting/#send-a-message-to-a-session).
- **Mark text that somebody else wrote.** With `--from <name>` on `servo run` or
  `servo session send`, the model is told where text such as an issue or an
  email came from and that it does not speak for you. The transcript shows it
  under that name.
- **Edit messages that wait.** `Alt+Up` and `Alt+Down` (`Option` on macOS) open
  a waiting message to change or drop, and `Ctrl+X` drops them all. Messages
  left when a session ended are listed as `Not sent` and never sent by
  themselves. See [Change a
  message](https://getservo.dev/docs/use/steering-and-questions/#change-a-message-before-the-model-reads-it).
- **Speak your prompt.** Press `Ctrl+T` or type `/voice`, and your words appear
  at the cursor to edit before you send them. Speech is recognized on your
  machine, and audio stays in memory. The first use offers to download the
  speech model, about 710 MB. See [Voice input](https://getservo.dev/docs/use/voice/).
- **Set up voice input your way.** `voice.language` picks the language,
  `voice.record` set to `"hold"` records only while you hold the key, and
  `voice.max_recording_s` caps one recording. `servo voice rm` deletes the
  downloaded models and program.
- **Long sessions open at the newest messages.** Older ones load as you scroll
  up, and `Ctrl+Home` shows the first message.
- **Learn if logging out ends sessions.** `servo doctor` warns on Linux when
  logging out would end the sessions you left running, because
  `KillUserProcesses` is on for you.
- **Fork a session in the middle of a turn.** `servo session fork` can read a
  session while its turn runs.

### Changed

- **Breaking: a newer session log format.** This release still opens older
  sessions, but older versions of Servo cannot open a session it wrote.
  `servo run --json` streams carry schema version 7.
- **Breaking: plugins must be rebuilt for 0.14.** Plugins and applications built
  against `servo-agent-sdk` 0.13 need to depend on 0.14 and be rebuilt to work
  with this release.
- **The dark theme is darker.** The default `dark` theme has a darker page,
  band, and selection, and so does the documentation.
- **Joining a running session limits options.** `servo -r` applies the
  permission mode at once, and the model and effort when the current turn ends.
  It warns that `-c` changes nothing there, and refuses `--read-only`,
  `--agent`, and `--simple`.
- **Some commands refuse a running session.** They are `servo run -r`,
  `servo session move`, and `servo session rename`. Rename it with `/rename`, or
  end it with `servo session stop` first.
- **`@file` mentions are read later.** A file is read when the turn for its
  message starts, so a message that waited sends the file as it is then.
- **Detached commands use your last terminal.** Variables such as
  `SSH_AUTH_SOCK` and `DISPLAY` come from the terminal attached last, when
  `sandbox.env_allow` passes them. One that terminal lacks is unset.
- **Session slash commands are a plugin.** Commands such as `/model`, `/config`,
  `/fork`, and `/reload` are now in the built-in `commands` plugin. Setting
  `commands.disabled` to `true` turns them off, including `/plugin`. See
  [Commands plugin](https://getservo.dev/reference/built-in-plugins/commands/).
- **Servo says when it waits for the keychain.** `servo run`, `servo secret`,
  and `servo mcp` say so on stderr, also with `--quiet`. A second signal during
  that wait ends `servo run`.
- **Agent questions are easier to place.** A question from an agent shows its
  name, cut to 40 characters, and the folder the command runs in.
- **The model favors `agent start`.** It now uses `agent start` over `agent run`
  for most uses, and keeps `agent run` for piping the answer into another
  command.

### Fixed

- **An unsent message comes back.** A message whose turn is stopped while it
  waits for the provider's key, or that a hook refuses, returns to the prompt
  with its files and the messages behind it. A line still on its way to the
  prompt when the terminal quits goes to the input history.
- **Lines behind a slash command go out.** A line typed behind a command such as
  `/branch`, `/worktree rm`, `/jobs kill`, `/mcp add`, or `/undo` is now sent
  when the command has done its work instead of waiting.
- **Hook and plugin messages are redacted.** This covers the reason a hook gives
  for stopping a turn, its hint, errors, and what a plugin reports, before they
  are shown or logged.
- **Commands can't touch Servo's lock files.** A command can no longer hold one
  to block a later start, and every wait for a lock has a limit.
- **A hung session no longer blocks the list.** Listing sessions reads only the
  files on disk.

## [0.13.0] - 2026-12-25

### Added

- **Commands can share a shell.** Commands that name the same shell share a
  folder and exported variables, so the model can activate a virtual environment
  once and run tests in the next command. Values stay in memory. Once a shell's
  variables change, commands there that would run without asking ask first.
- **Try permission rules before using them.**
  `servo permissions check "<command>"` runs nothing and prints the verdict,
  with the entry, mode, or reason that decided each command or file. `--mode`
  tests another mode. See
  [`servo permissions`](https://getservo.dev/reference/commands/permissions/).
- **Agents ask you for permission.** Their commands are no longer just refused:
  the question opens in your session while the other agents go on. Press
  `Ctrl+Y` to answer sooner. A `This session` or `Always` answer also settles
  the other waiting questions it covers.
- **Let read-only agents use an MCP tool.** Allow a tool that its server did not
  tag as read-only by name, such as `"mcp-github search_issues": "allow"`, or
  answer `Always` when asked. A tool the server marks destructive stays refused.
- **Start the terminal with options.** `servo` takes options that `servo run`
  has, such as `-r`, `-m`, `--effort`, `--worktree`, `--fork`, `--agent`, and
  `--name`. `servo -p "fix the failing test"` opens with a line already sent,
  and `--attach shot.png` with files in the prompt.
- **Resume by words from a title.** `servo -r "login test"` opens the matching
  session, and words that match several list them and exit `2`. Every command
  that takes a session ID accepts the start of one.
- **Run in another folder with `--cwd`.** It works for any command, as in
  `servo --cwd ../api -r`. A session whose folder no longer exists names the
  path and hints how to move it.
- **Start without your setup.** `--simple` turns off skills, hooks, MCP servers,
  instruction files, agents, and every other plugin Servo can do without.
  Nothing is saved, so the next start is back to normal.
- **Open a read-only session or run.** `--read-only` keeps it from writing to
  the project, also after a resume and in agents and nested runs it starts.
  Where the sandbox cannot enforce that, Servo warns.
- **Choose where a new worktree starts.** `--base <ref>` branches it from
  another commit, and `--no-worktree` works in this directory despite
  `worktree.auto`.
- **Complete commands in your shell.** `servo completions zsh|bash|fish` prints
  a script that completes commands, flags, and names such as your sessions,
  models, and agents. It never uses the network, opens the keychain, or prints a
  secret. See [`servo completions`](https://getservo.dev/reference/commands/completions/).
- **See what set each setting.** `servo config ls --resolved` lists every
  setting in force with its source, and `servo config get --resolved <key>`
  shows one. A value an untrusted project sets is listed as waiting for trust.
  See [`servo config`](https://getservo.dev/reference/commands/config/).
- **List a whole checkout's sessions.** `servo session ls` and resuming without
  an ID now cover the repository root and every folder below it, with each
  worktree as a checkout of its own. `--limit N` lists only the newest.
- **Give a session another folder.** After you move or rename a project,
  `servo session move <id> <dir>` makes the next resume run there. Nothing is
  moved on disk, and what you allowed for the session and its restore points do
  not carry over. See [Move a session](https://getservo.dev/docs/use/sessions/#move-a-session).
- **List the projects you trust.** `servo trust ls` shows each one and whether
  its files have changed since, and `servo trust revoke <path>` revokes another
  project. See [`servo trust`](https://getservo.dev/reference/commands/trust/).
- **Manage worktrees without a session.** `servo worktree ls` lists them, and
  `servo worktree rm <name|path>` shows what would be lost and asks first. It
  deletes the branch only when Git has merged it. See
  [`servo worktree`](https://getservo.dev/reference/commands/worktree/).
- **Report usage for the whole project.** `servo usage --here` includes its
  worktrees and agents.
- **Add MCP servers from their JSON.** `servo mcp add-json` takes the JSON that
  a server's documentation gives. `servo mcp disable <name>` and `enable` switch
  a server off and on without deleting it, and `servo mcp logout <name>` deletes
  its stored OAuth login. See [`servo mcp`](https://getservo.dev/reference/commands/mcp/).
- **MCP tools can ask you for input.** A tool call that asks through elicitation
  prompts you, sends your answers, and continues, for up to 10 rounds. A call
  that asks for sampling or roots fails and names what it asked for.
- **Pipe material into a run.** Add up to 1 MiB beside the task, as in
  `git diff | servo run "review this"`. See [Pipe material
  in](https://getservo.dev/docs/use/scripting/#pipe-material-in).
- **Control a single run more closely.** `--max-time 30m` stops a `servo run`
  that takes too long (exit code `4`), and `--fork` works on a copy of a resumed
  session. `--allow` and `--deny` add a permission entry for the run, and
  `--trust` trusts the project for it and saves nothing.
- **Edit the prompt with vim keys.** Set `tui.editing_mode` to `"vim"` for
  INSERT and NORMAL modes in the prompt, one-line answers, and an agent's
  message field. The status row shows which mode is active.
- **Scroll every screen with the same keys.** They work in pickers, pages,
  answer boxes, and the transcript behind a question. Pages gain
  `Shift+Up`/`Ctrl+U` and `Shift+Down`/`Ctrl+D` to move half a page, and a
  running turn goes on behind them.
- **Type before the session is ready.** The interface draws at once, and a line
  you send early or while a slash command runs waits under `Queued Messages` and
  goes out in order. If the work ahead fails, held lines come back instead of
  being sent.
- **Stray keys can't answer a question.** A picker or question ignores `Enter`
  for its first half second, and the trust question ignores `Up` and `Down` too,
  so a key meant for the prompt cannot answer something you have not seen.

### Changed

- **Breaking: the trust question marks nothing.** Press `Up` or `Down` to mark
  `Trust` or `Decline`, then `Enter`. `Esc` or `Ctrl+C` declines at once.
  Letters and `Space` are text now, so a sentence cannot trust a project.
- **Breaking: plugins must be rebuilt for 0.13.** Plugins and applications built
  against `servo-agent-sdk` 0.12 need to depend on 0.13 and be rebuilt to work
  with this release.
- **Unapproved MCP servers add no command.** A project server you have not
  approved no longer registers `mcp-<name>`. `servo mcp login` and
  `servo mcp tools` on it name `servo mcp approve <name>`.
- **MCP server text is escaped.** Control and bidirectional formatting
  characters in names, descriptions, results, and errors show as `\u{...}`.
  Newlines and tabs stay as they are.
- **`servo run -r` takes an ID after a space.** A single word that looks like an
  ID exits `2` instead of being sent to the latest session as a task. Pipe such
  a task in or write it in full.
- **`-c` is refused where it has no effect.** `servo mcp add`, `add-json`, `rm`,
  `enable`, and `disable` read and write only the file, so they refuse it. It
  works with `servo config --resolved`.
- **Agent worktrees with unsaved work stay.** Servo keeps an agent's worktree,
  and the answer says why, when its changes cannot be committed or it cannot be
  removed safely, such as in the middle of a merge. Starting a worktree agent is
  refused when the `worktree` plugin is disabled.

### Fixed

- **Long waits fail at once.** When an endpoint asks for a longer wait than the
  remaining attempts can cover, as with a used-up monthly allowance, the request
  fails and names the wait instead of retrying.
- **See when a request will be retried.** The line above the prompt counts down
  to the next attempt and gives the endpoint's reason.
- **Provider errors hide account details.** A link in a provider's error message
  is shortened to the site, since the rest can name your account, and configured
  secrets are removed.
- **Errors and hints are clearer.** They no longer cite internal spec references
  or mention planned work.

## [0.12.0] - 2026-12-24

### Added

- **Hand work to agents.** Each has one task and a conversation of its own, and
  its answer comes back to your session. Ask for them in your prompt, or use
  `/agents start <task>`. Up to eight work at once, and agents can start their
  own. See [Agents](https://getservo.dev/docs/use/agents/).
- **Watch agents with /agents.** See each one's state and cost, open its
  conversation, send it a message, or stop it. A count above the prompt shows
  how many agents and background jobs are at work.
- **Give an agent its own worktree.** With `--worktree` it starts from what you
  have now, uncommitted files included. Its answer names the branch and the
  command that applies its changes.
- **Start an agent that can't write.** `--read-only` takes away write access to
  the project. Only the macOS sandbox can enforce that, so elsewhere a read-only
  agent is refused unless you set `agents.allow_unenforced_read_only`.
- **Save an agent as a file.** A Markdown file in `~/.servo/agents/` or a
  project's `.servo/agents/` holds its instructions, model, skills, commands,
  and limits. Servo also finds agents written for Claude Code, Gemini, OpenCode,
  and Copilot, and `servo run --agent <name>` runs one. See [Custom
  agents](https://getservo.dev/docs/customize/agents/).
- **Choose which commands run, ask, or are refused.** Set
  `permissions.commands`, such as `"git push": "ask"`, which also matches inside
  a longer line. You can answer no, once, for this session, or always. With no
  entries set, every command runs as before.
- **Protect files with `permissions.files`.** Servo checks the paths written in
  a command before it runs, and the macOS sandbox blocks the same files while it
  runs, so a script is stopped too.
- **Approve commands in `manual` mode.** This permission mode asks about every
  command that does more than read. Set it with `permissions.mode`,
  `--permissions manual`, `/permissions manual`, or `Ctrl+P`. `/permissions`
  lists the mode, entries, and answers, and `/permissions forget` takes an
  answer back.
- **Projects can tighten permissions.** A project's `.servo.json` can add `ask`
  and `deny` entries and choose `manual`, but it cannot loosen your permissions.
- **Permissions apply in `servo run`.** A command that needs permission is
  refused and listed at the end. `--on-ask fail` ends the run at the first one
  with exit code `5`, and a `permission_request` hook in your user config can
  answer instead.
- **Cap what a run spends.** `--max-requests`, `--max-tokens`, and `--max-cost`
  limit one `servo run` and its agents. A run that reaches a limit exits `4`.
  See [Cap what a run spends](https://getservo.dev/docs/use/scripting/#cap-what-a-run-spends).
- **Get a run's answer as JSON.** `servo run --output-schema <file>` returns an
  answer that fits your JSON Schema, or exits `6`. The model must be known to
  support structured output. See [Get JSON your script can
  read](https://getservo.dev/docs/use/scripting/#get-json-your-script-can-read).
- **Run without keeping the session.** Use `servo run --no-session`.
- **Check permissions with `servo doctor`.** It shows your permission mode and
  entries.

### Changed

- **Breaking: a new session log format.** This release still opens older
  sessions, but 0.11.3 and earlier cannot read sessions it writes.
- **Breaking: trust covers agent files.** A project that has agent definition
  files, such as in `.claude/agents/`, must be trusted again.
- **Breaking: the model runs `skill <name>`.** It replaces `skill load <name>`,
  and the model's `skill ls` is gone. Update instructions that name the old
  commands. `servo skill ls` and `servo skill load <name>` still work.
- **Breaking: plugins must be rebuilt for 0.12.** Plugins and applications built against
  `servo-agent-sdk` 0.11 need to depend on 0.12 and be rebuilt to work with this
  release.
- **Budgets cover child sessions.** Request, token, and cost budgets include the
  sessions a session starts, and compaction requests count toward a running
  session's budget at once.
- **More of each context file is shown.** Files such as `AGENTS.md` are shown up
  to 3500 tokens or 200 lines by default (was 1500 tokens or 300 lines). A
  longer file is cut after a whole line, with a note of how many were shown.
- **The prompt size warning comes later.** The system prompt size warning starts
  at 10,000 tokens by default (was 4,000).
- **Quitting asks while work is running.** That covers a turn, a command, an
  agent, or a background job.
- **`/jobs` lists agents too.** A new Kind column tells them apart, and
  `--only agents` or `--only commands` shows one kind.
- **Scroll a long command before you approve.** `PageUp` and `PageDown` scroll
  the command in an approval question when it does not fit the box.

### Fixed

- **Summaries include how commands ended.** Compaction no longer misses the end
  of long output, such as a failed test run. The summarizer now sees its start
  and end, and the reply that ended the work.
- **Context sizes count reasoning.** `context`, `/inspect`, and the size
  reported after a compaction include the reasoning sent back to the model, so
  sizes are larger for models that use it.
- **`servo secret set` can't replace MCP logins.** It refuses names under
  `mcp/`, which are reserved for them.

## [0.11.3] - 2026-12-24

### Added

- **Choose what /compact summarizes.** `/compact messages` summarizes only the
  work between your messages, and `/compact full` folds everything before the
  last turn into one summary. `compaction.strategy` picks what a plain
  [`/compact`](https://getservo.dev/reference/slash-commands/compact/) does.
- **Turn automatic compaction on or off.** Use `/compact auto [on|off]` for the
  project or, with `-g`, for all your projects.
- **Read the manual with `servo docs`.** Read or search it offline, for the
  version you run. The agent can read it too. See
  [`servo docs`](https://getservo.dev/reference/commands/docs/).
- **Check your config in your editor.** A JSON Schema for `config.json` and
  `.servo.json` is at `https://getservo.dev/config.json`. Servo adds `$schema`
  to config files it creates.
- **Run your own `servo` commands with `!`.** A line you type with `!` is no
  longer refused the commands reserved for you. `!servo secret get` pipes a
  secret into another program while your screen, the model, and the log see
  `[redacted]`. On macOS, Servo first asks to run that line without the sandbox.
- **Name the current session.** `servo session rename --current` works from a
  `!` command or a command the model runs.
- **Control worktrees from a session.** `/worktree auto [on|off]` turns
  automatic worktrees on or off, and `/worktree rm` removes the worktree you are
  in.
- **Complete slash command arguments.** Commands such as `/resume` and `/help`
  complete what follows them, and `/resume` opens a session by words from its
  title.
- **See diagrams, diffs, and footnotes.** The transcript draws `mermaid`
  diagrams, colors `diff` blocks, renders footnotes, and makes links clickable.
  The mouse wheel now scrolls boxes and pages.
- **Get help for a slash command.** Put `--help` or `-h` right after its name to
  see its help without running it.
- **List every tool of an MCP server.** Use `mcp-<server> --all`. A `--grep`
  that matches nothing now suggests close names.

### Changed

- **Breaking: worktree branches have new names.** New branches are named
  `<prefix>/<name>`, such as `agents/fix-login`, instead of `servo/<name>`, and
  `worktree.default_prefix` now applies to names you choose too. Update anything
  that matches `servo/*`.
- **Breaking: plugins need updates for 0.11.3.** Plugins and applications built
  against `servo-agent-sdk` 0.11.2 need source updates.
- **Breaking: older installs need `--locked`.** Installing 0.11.0, 0.11.1, or
  0.11.2 with `cargo install` now needs `--locked`. Without it, the build fails
  against the 0.11.3 libraries.
- **Compaction keeps your messages.** It keeps the model's answers too and
  summarizes the work between them, folding in older messages only when that
  would not free enough. It shows a progress line and the context size before
  and after.
- **Compaction asks the summarizer directly.** It no longer starts a child
  session. `servo usage` counts those requests at once, but a running session's
  budget counts them only after a resume or `/reload`.
- **Automatic compaction starts later.** It starts at 90% of the context window
  by default (was 80%), and the model is warned from 85% (was 90%).
- **Worktrees share their project's trust.** A linked worktree of a trusted
  project is trusted, with its MCP server approvals, while its `.servo.json` and
  `SKILL.md` files match the main checkout's. An approved server that runs a
  script from the repository runs the worktree branch's copy.
- **`/worktree rm` and `/undo` ask first.** The question starts on **Keep**.
  After you confirm, `/worktree rm` can remove a worktree with uncommitted
  changes, which deletes them.
- **`/resume` covers the whole repository.** It lists sessions from every
  worktree, and `/new` starts in the directory your session works in.
- **The transcript is easier to read.** It shows `!` lines as your own turns,
  colors command names, counts MCP calls in the condensed view, and mutes short
  command answers.
- **`/reload` answers with one line.** It warns only when commands are confined
  differently, a setting is ignored, or your reasoning effort was cleared.
- **Resuming later keeps the prompt cache.** The system prompt no longer states
  the date or the shell, so a session resumed on another day still uses the
  provider's cache.
- **The system prompt view names its sources.** `/system-prompt` and
  `servo session inspect --system-prompt` mark where the prompt starts and ends
  and what each block comes from. The `--json` report gains `sections`.

### Fixed

- **Worktree sessions on macOS can write again.** The sandbox had denied every
  write to a worktree at the default `worktree.root` since 0.11.0.
- **Fewer requests to leave the sandbox.** On macOS, a failed command no longer
  asks for it only because the shell was refused `/dev/tty`.
- **A refused file no longer loses a message.** The files attached to a message
  sent while a turn runs are checked when you send it.

### Security

- **Commands can't inspect other processes.** On macOS, a sandboxed command can
  no longer read the arguments or environment of processes it did not start,
  including Servo's provider keys. `lsof` lists only the command's own
  processes, and `launchctl print` is refused.
- **Protected files can't be moved to be read.** On macOS, a command can no
  longer move or clone a protected or `read_deny` path to a place where it can
  be read.
- **Swapped session folders are refused.** With the macOS sandbox, Servo refuses
  to resume or reload a session whose directory, or a folder above it, was
  replaced by a symbolic link.

## [0.11.2] - 2026-12-23

### Fixed

- **Config edits can't break the file.** `servo config set`,
  `servo config unset`, `/config set`, and `/config unset` refuse an edit that
  Servo could not read back, such as the out-of-range number `1e999`, and leave
  the file as it was.
- **A waiting turn no longer freezes Servo.** While a sent turn waits to start,
  for example for a locked OS keychain, the terminal keeps answering keys, shows
  the wait, and lets `Ctrl+C` stop the turn. A turn that cannot start is
  reported above the prompt.

## [0.11.1] - 2026-12-23

### Fixed

- **Worktrees inside a project keep its trust.** Registered worktrees under a
  `worktrees` or `.worktrees` directory, such as `.claude/worktrees/`, no longer
  slow or stop startup, and changes in them no longer end the project's trust. A
  project that had `.servo.json` or `SKILL.md` files in them asks for trust once
  more.

### Security

- **Trust ignores letter case where files do.** On filesystems that ignore case,
  trust now covers `.servo.json` and `SKILL.md` files spelled differently, such
  as `skill.md`. Servo loaded these files although the grant did not cover their
  contents. A project that has one asks for trust again.

## [0.11.0] - 2026-12-23

### Added

- **Run hooks at session events.** Servo can call your own program or HTTP
  endpoint when something happens in a session, such as a tool call or the end
  of a turn. List handlers under `hooks.handlers` in your user config or a
  trusted project's `.servo.json`. They run with your rights, outside the
  sandbox. See [Hooks](https://getservo.dev/docs/customize/hooks/).
- **Block actions from a hook.** A hook can block prompts, tool calls,
  compaction, worktree creation and removal, and model switches, answer a
  request to rerun a sandbox-refused command, and deny an MCP server's question.
  It cannot rewrite prompts or tool calls. `servo plugin disable hooks` turns
  all hooks off.
- **Answer questions from MCP servers.** A server can ask you to fill in a form
  or to accept a URL, which Servo shows without opening a browser. Servo never
  accepts on its own, and declines where nobody can answer, such as in
  `servo run`. See [Answering a server
  question](https://getservo.dev/docs/customize/mcp/#answering-a-server-question).
- **Attach audio to a run.** `servo run --attach` takes WAV and MP3 files;
  declare `audio` in `capabilities.parts`. Audio is refused before the run
  starts when your declared parts leave it out or the model catalog lists no
  audio input. Secrets spoken in a recording are not redacted.
- **Describe how your endpoint differs.** For a Chat Completions endpoint, set
  `capabilities.system_role` (`system` or `developer`) and
  `capabilities.reasoning.echo` (`reasoning_content`, `reasoning`,
  `reasoning_details`, or `none`) in your user config.
- **Set request options for each model.** `models.<id>.request` takes
  `tool_choice`, `parallel_tool_calls`, `response_format`, `strict_tools`,
  `max_completion_tokens`, and `seed`, in your user config only. An option the
  model is known not to support fails at startup and names the key.
- **See how many tokens went to thinking.** When the endpoint reports it, the
  count is on the thought line, in the title row, and in
  `servo session inspect response`.
- **Get warned about unexpected replies.** Servo warns when a reply ends in a
  content filter or an unknown reason, when the endpoint serves another model
  than you asked for, or when its backend changes while prompt caching is on.
  `context usage` and the meter line now report a request that was too long.
- **Read the system prompt with /system-prompt.** A full-screen page shows the
  prompt as the model reads it, with the estimated tokens of each contribution
  and tool definition. It works while a turn runs.
- **Look through messages with /inspect.** See each message of the session with
  its role, estimated tokens, and commands run, and press `Enter` for its log
  records. The page is read-only and works while a turn runs.
- **Name skills in the middle of a prompt.** `/` at the start of a later word
  completes skill names. Sending the line loads every skill it names, with the
  whole line as their arguments.
- **Get more from /help.** It has a new Shortcuts section, help for a single
  subcommand such as `/help jobs list`, and `/help <skill>` for a skill's path,
  scope, and files.
- **Tune each MCP server.** Set `start: "eager"` to connect when the session
  begins, `timeout_s` for how long a tool call may run, and `cwd` for a stdio
  server's directory. `mcp-<server> --grep <pattern>` filters a server's tools.
- **Cap saved command output.** `bash.max_output_bytes` limits what is saved of
  one command's output, 64 MiB by default. A command that goes past it keeps
  running, but the rest is not saved.

### Changed

- **Breaking: a new session log format.** This release still opens older
  sessions, but 0.10.0 and earlier cannot read sessions it writes.
- **Breaking: `--json` output has a new shape.** Update what reads it: `warning`
  is now `session.warning`, `model.response` carries ordered `blocks` instead of
  `text` and `tool_calls`, and `model.request` has a count and hash instead of
  `message_ids`. A successful automatic compaction is a `session.notice` event
  instead of a warning.
- **Breaking: MCP config is stricter.** A plain `http://` URL needs
  `"insecure": true`, and a tool call over 120 seconds fails unless you raise
  `timeout_s`. User-config stdio servers start in the Servo home instead of your
  project, and relative paths resolve from the config file that names them.
- **Breaking: cost limits need a known price.** With `budgeting.limits.cost`
  set, a model with no known price now stops the turn instead of running
  uncounted. Set the model's `pricing` (`0` is allowed) or remove the limit.
- **Breaking: some `extra_body` keys now fail.** `n` above 1, `logprobs`,
  `top_logprobs`, `modalities`, `audio`, and `web_search_options` in a
  provider's `extra_body` stop Servo at startup. Remove these keys.
- **Breaking: plugins need updates for 0.11.** Plugins and applications built
  against `servo-agent-sdk` 0.10 need source updates.
- **Warnings and errors say what to do.** In the terminal they are marked
  `▲ Warning:` or `▲ Error:` and written as plain text, each with a `✦ Hint:`
  line on how to resolve it.
- **The prompt is colored by what you type.** Slash commands and skills, `@`
  mentions, pasted text, and `!` shell lines each stand out. Themes can set the
  new `key`, `paste`, and `shell` colors.
- **The model catalog loads in the background.** Servo fetches it at most once a
  day, and not at all when your config declares everything it would supply. Set
  `SERVO_MODELS_DEV_URL` to an empty string to turn it off.
- **Long and idle sessions are lighter.** They use less CPU while idle, draw the
  transcript faster, and grow much less on disk after compaction or context
  edits.

### Removed

- **`headless` is gone from the plugin list.** The plugin is required, so
  `servo plugin ls` no longer shows it. `servo run` works as before.

### Fixed

- **Termination signals close Servo cleanly.** `SIGTERM`, `SIGHUP`, and
  `SIGQUIT`, as sent by `timeout`, CI cancellation, or `docker stop`, now stop
  the turn and its command, close the session, and restore the terminal.
- **A silent endpoint no longer hangs a turn.** A long reply that keeps
  streaming is also no longer cut off at 10 minutes.
- **Broken replies are handled.** In-stream errors are retried, and a stream
  that ends early is reported as broken. Parallel tool calls are no longer
  merged on endpoints that number them poorly, and commands in a reply stopped
  by a content filter or unknown reason are not run.
- **Refusals and reasoning are shown.** A refusal shows the model's text instead
  of reading as an empty reply, and reasoning sent in the `reasoning` field is
  shown.
- **Retries follow the endpoint.** They honor `retry-after-ms` and a dated
  `Retry-After`, and an exhausted quota is no longer retried.
- **Compaction handles bad summaries.** It no longer replaces your history with
  a summary the content filter cut off, backs off after a failed summary, and
  limits what it sends to the summarizer. Summary and title requests no longer
  send a `response_format` from `extra_body`.
- **Context is right after a resume.** Resumed sessions show context usage right
  away. Context files are no longer reattached because of other output, or
  missed around comments and `cd`.
- **Huge command output is safe.** It no longer exhausts memory.
- **A failing subagent cleans up.** It no longer leaves its turn and processes
  behind.
- **MCP connections recover better.** Stalled calls time out, an old failure no
  longer drops a new connection, and parallel sessions no longer race to refresh
  one OAuth login.
- **Smaller command fixes.** `/worktree rm` accepts a worktree that only holds
  ignored files, `servo config set session.auto_title` is accepted, piping
  output to `head` no longer panics, and a renamed or symlinked `servo` binary
  runs normally.

### Security

- **Breaking: trust covers file contents.** Trust every project again after
  upgrading. A change to a project's `.servo.json` or `SKILL.md` files now asks
  again, a project's `extra_body` needs trust, and a project can only lower
  `bash` limits.
- **Breaking: project MCP servers need approval.** Run
  `servo mcp approve <name>` for each project server; it approves that exact
  definition. Server config can no longer reference secrets under `mcp/`.
- **Breaking: commands get fewer variables.** Commands inherit only the
  environment variables in `sandbox.env_allow`, on every platform and in every
  sandbox mode. Add any others your tools need, such as `GITHUB_TOKEN` or
  `AWS_PROFILE`.
- **Breaking: the macOS sandbox is tighter.** Commands cannot write shared
  temporary space such as `/tmp` (use `$TMPDIR`) or `/dev/tty`, or read common
  credential and shell history files (`sandbox.read_deny`). They reach only a
  few system services, and folders you grant keep Git metadata and `.servo.json`
  protected.
- **Breaking: `always` approves only what you list.** `--approve always` and
  `permissions.approval.headless: "always"` cover only writes inside
  `permissions.approval.roots` and hosts in `permissions.approval.hosts`. Both
  start empty, so set them for automated runs that rely on reruns.
- **Breaking: stricter `allowlist` network rules.** HTTPS tunnels need a rule
  with a port, such as `github.com:443`, and local and private addresses need a
  rule naming them. Tunnels close after 30 minutes.
- **Secrets are redacted in more places.** Live output, saved output files, job
  logs, and provider errors are covered. A failed redaction or budget check now
  blocks the result or stops the turn.
- **Approvals show the whole command.** An unsandboxed run is offered only after
  you scroll to the end. Hidden text-direction characters and MCP server text
  are neutralized.
- **The model can't get around refused commands.** Commands it runs can no
  longer reach refused `servo` commands another way, or redirect a nested
  `servo run` with `SERVO_*` variables.

## [0.10.0] - 2026-12-21

### Added

- Answer questions from the model with `ask-user`. The model runs
  `ask-user [-t <title>] [-c <choice>]... [-m] [--] <question>...`, and a
  question box replaces the prompt. A free-form question takes a multiline
  answer (`Enter` submits, `Shift+Enter` inserts a newline); a choice question
  offers one-line single-select or `-m` multi-select options plus an optional
  context field that `Tab` focuses (`Space` toggles multi-select options). `Esc`
  declines, and `Ctrl+C` interrupts the turn. An approval or startup question
  takes precedence and hides the box without discarding your draft, choices, or
  context. The answer returns to the model as ordinary command output and is
  never permission; question events omit the answer and context. Headless and
  child sessions have no owner, so `ask-user` is absent there and never waits for
  an answer; a question pending at resume is cancelled and the model is told no
  answer was given.
- Run long commands as session-owned background jobs. The model starts, lists,
  reads, wakes on, and stops jobs with `job start [--name NAME] -- <command...>`,
  `job list`, `job logs <id> [--tail LINES | --from BYTE]`,
  `job wake [all | any | <job-id>]`, and `job kill <id>`; you use
  `/jobs [list | logs <id> [--tail N | --from BYTE] | kill <id>]`. Jobs execute
  the exact argv under the session's executor and sandbox, outlive the command
  that started them, and are stopped when the session ends. A fork does not
  inherit them, and resume stops a process group it can confirm and reports the
  rest as unverified rather than guessing. `job wake` arms a non-blocking watch
  and wakes the session with the jobs' final statuses; the terminal shows
  `Background Job(s): N` above the prompt while jobs run, and pressing `Esc` on
  an idle session with running jobs asks `Stop background jobs?` before
  force-stopping them. Each log keeps up to `jobs.max_log_bytes` (default
  52428800; output past the cap is discarded and the job marked `truncated`),
  and displayed logs strip control sequences and redact secrets.
  `jobs.disabled: true` removes the command, `/jobs`, and the plugin's hooks and
  metadata while the host still supervises jobs.
- Diagnose your installation with `servo doctor [--json | -d | --diagnostic]`.
  It checks the executable, config layers, plugins, credential sources, project
  trust, terminal capability, Git, and the diagnostic log in a fixed order,
  reporting `pass`, `warn`, `fail`, or `skip` and exiting `1` when any check
  fails. `--json` prints one object with `schema_version` `1`, and `-d` or
  `--diagnostic` prints a plain-text bundle capped at 32 KiB for bug reports,
  with home paths normalized. It is read-only: it changes no files, starts no
  session or executor, makes no network request, and never reads keychain
  entries or secret values; a keychain-backed credential is reported as
  unverified rather than checked.
- Show the release notes for the running build with `/changelog`. The notes are
  embedded at build time, so it works offline without reading the repository or
  docs site, takes no arguments, prints nothing to the model, and leaves the
  transcript unchanged. A build without an embedded snapshot prints a warning
  naming the running version.
- See what a plugin is waiting on with live statuses. The activity line above
  the prompt shows the first non-empty plugin status, such as
  `Waiting for OS Keychain...` while an unlock prompt blocks a request, ahead of
  `Waiting for user input...` and the turn's own activity; the timers hide while
  it is shown, and its spinner keeps turning while idle. `servo plugin ls` lists
  statuses as `id@priority` in its `STATUSES` column and prompt adornments as
  `id@slot:order` in its `ADORNMENTS` column, and `--json` adds `statuses` and
  `prompt_adornments`.

### Changed

- MCP servers connect on first use instead of at session start. The first
  `mcp-<server>` command starts its server in the background and waits for the
  connection; a server whose credentials are missing fails when needed.
- The terminal interface adds `question` and `force_stop` contexts to
  `/keybinds`, and pasting is dropped while the force-stop question is up.
- In a condensed transcript, questions asked through `ask-user` and successful
  `job start` calls fold into the summary row instead of adding to the command
  count.
- Credential redaction follows reloads and child sessions: a secret resolved or
  withheld after a reload or in a child session is still scrubbed from logs,
  telemetry, and command output.

### Fixed

- Starting a session no longer reads or unlocks the OS keychain, or requires
  provider credentials to be present. A provider's key is resolved the first
  time it is used, and a missing environment variable, missing keychain entry,
  or disabled `secrets` plugin fails that request and names what is missing.
  Startup validates credential sources without reading their values, and a
  configured environment variable that happens to be set only seeds redaction.
  If the keychain asks you to unlock it, `Waiting for OS Keychain...` appears
  above the prompt until it responds.
- The keychain wait indicator now reflects the store handling the operation after
  `/reload` or a session switch instead of reading a stale counter.

## [0.9.0] - 2026-12-20

### Added

- Ask a side question with `/btw <question>`. The model answers from the
  conversation so far in a box over the terminal, without anything reaching the
  transcript, the session log, or the store, and the line you typed is not echoed.
  It works while a turn is running, and closing the box before the answer lands
  cancels the question. The box scrolls with the arrow keys, `j`/`k`, `PageUp`,
  and `PageDown`, and its keys can be moved in `keybinds.json`; `Esc` and `Ctrl+C`
  always close it. A side question runs no tools and is not counted against a
  session budget.
- Take back what a session changed with `/undo`. After each tool call, and before
  a turn's first one, Servo snapshots the session's git checkout into a repository
  the session owns, so edits you made yourself and `!` commands are captured too.
  `/undo` lists the restore points newest first, restores the one you pick, and
  prints what was changed back, re-created, and removed. An undo is itself a
  restore point, and the next message you send tells the model which files moved.
  Your own git history, index, refs, and config are never written, and ignored
  files are neither captured nor restored. It works only inside a git checkout and
  is on by default. `checkpoints.max_history` (default 50, 1 to 1000) sets how many
  restore points are kept, `checkpoints.exclude` lists extra gitignore-style
  patterns to skip, and `checkpoints.disabled: true` removes the plugin.
- Choose a theme. Five ship: `dark` (the default), `light`, `dark-high-contrast`,
  `light-high-contrast`, and `ansi`, which uses only the terminal's own 16 colors
  and never paints a background. Set one with the `theme` config key, the
  `SERVO_THEME` environment variable, or `-c theme=<name>`; `/theme <name>`
  switches live and saves the key, and `/theme` alone opens a picker that previews
  each theme and restores the original on `Esc`.
- Write your own theme. `~/.servo/themes/<name>.json` (`$SERVO_HOME/themes/<name>.json`)
  extends a built-in and overrides the page color, the role colors, or the code
  colors it names.

### Changed

- On a 24-bit color terminal the default `dark` theme now paints the whole screen
  `#201d26` instead of showing the terminal's own background. Use the `ansi`
  theme to keep the terminal's background. With 16 colors or `NO_COLOR` nothing is
  painted.
- `SERVO_THEME` is case-sensitive, and an unknown value is now a configuration
  error (exit `2`) instead of being ignored. `SERVO_THEME=light` still selects the
  `light` theme.
- Colors in fenced code blocks come from the active theme and fall back to the
  terminal's 16 colors when it cannot show 24-bit color, where they used to send
  24-bit colors regardless.
- A theme set with `servo config set theme` applies at the next start; use `/theme`
  to switch the running session.

## [0.8.0] - 2026-12-19

### Added

- Give every session its own git worktree. `servo run --worktree[=<name>]` runs
  a task in a new worktree on a new `servo/<name>` branch, and `/worktree` and
  `/branch` report, create, list, remove, and switch checkouts from the terminal.
  Set `worktree.auto: true` to give each new top-level session a worktree when its
  first prompt is sent, and `servo run --no-worktree` opts a run out. A worktree
  takes the trust decision of the checkout it came from, and resuming a session
  reopens it in its worktree. `servo session ls` has a `BRANCH` column. Worktrees
  go under `worktree.root` (default `~/.servo/worktrees`); `worktree.default_prefix`
  sets the path segment a drawn name gets.
- Cap what a session may use. Under `budgeting.limits`, set any of `turns`,
  `requests`, `tokens`, or `cost` (US dollars), and a session stops at whichever
  it reaches first. The count covers the whole session, so resuming never resets
  it. A stopped `servo run` exits `4` and says which limit was reached. Nothing is
  capped until you set a limit; set `budgeting.disabled: true` to remove the plugin.
- Report what sessions used. `servo usage` adds up turns, requests, tokens, cache
  reads and writes, cache hit rate, and cost by UTC day and model, for every
  stored session, one session (`--session`), or since a date (`--since`), as a
  table or `--json`.
- Price models automatically. A model with no `pricing` in your config is priced
  from the [models.dev](https://models.dev) catalog, including its cache rates and
  the higher rates some models charge for long requests, so a `cost` limit binds
  without you stating a price. `pricing` (`input_per_mtok`, `output_per_mtok`) can
  be set on a provider or a model and replaces the catalog's price entirely, and
  `caching.read_per_mtok` and `caching.write_per_mtok` set the cache rates.
  `SERVO_MODELS_DEV_URL` now also governs the price fetch.
- Mention files with `@`. Typing `@` opens a list of the project's files, and each
  file you name is read when you send the line and goes to the model with your
  words. A path with spaces is written `@"my notes.txt"`.
- Run a shell command yourself. A line that starts with `!` runs through the
  session's executor, under the same sandbox, without a model turn, and the model
  reads the command and its output with your next message.
- Write a prompt in your editor with `Ctrl+E` (`$VISUAL`, else `$EDITOR`).
- Large pastes show as one `[Pasted N lines]` placeholder and are sent whole.
  Pasted text is never a command, a shell line, or a mention.
- Copy a reply with `/copy` (`/copy 2` for the one before). It copies the Markdown
  the model wrote, through `pbcopy`, `wl-copy`, `xclip`, or an OSC 52 escape over
  `ssh`.
- `/clear` is an alias of `/new`. The transcript of the new session names the one
  you left and how to resume it.
- Change the terminal's keys. `~/.servo/keybinds.json` (`$SERVO_HOME/keybinds.json`)
  moves any action that is not fixed, and `/keybinds [filter]` opens a screen that
  lists every key, searches them, rebinds one, and writes the file for you with no
  restart.

### Changed

- While an approval question is up, every transcript scroll key scrolls the
  transcript, not only `PageUp`, `PageDown`, `Home`, and `End`.
- A modified `Enter` that nothing is bound to, such as `Ctrl+Shift+Enter`, does
  nothing instead of sending the line or inserting a newline.
- `End` moves to the end of the line in the prompt, and `Ctrl+E` now opens your
  editor instead.
- The completion list serves commands, skills, and files, with its sources named on
  its top edge.
- The sandbox lets commands read the Servo home's `cache` but not write it.

## [0.7.0] - 2026-12-18

### Added

- Connect MCP servers. Each server under `mcp.servers` in your config becomes
  one `mcp-<server>` command, with the server's tools as subcommands, over stdio,
  Streamable HTTP, or legacy SSE. Remote servers can log in with OAuth. Manage
  them with `servo mcp ls|tools|add|rm|login` or `/mcp`. Secrets stay out of the
  config: a value in `env`, `headers`, or `oauth.client_secret` can be a
  `{ "secret": "<name>" }` reference, and an OAuth login is kept in the secret
  store as `mcp/<server>`. Servers run on your machine outside the sandbox, so
  `sandbox.network` does not govern them, and one runs only if it is in your user
  config or in a project you trusted.
- Use agent skills. Servo finds `SKILL.md` directories in configurable global
  and project directories (project ones only for a trusted project) and lists
  them in the prompt. The model loads one with `skill load <name>`, and you can
  list or print them with `servo skill ls|load`. Each skill is also a `/<name>
  [args]` slash command that sends its instructions as your next turn. The
  `argument-hint`, `disable-model-invocation`, and `user-invocable` frontmatter
  fields control how a skill is shown and who may load it. The terminal draws a
  loaded skill as one `Loaded 1 skill: <name>` row.
- Send images and PDFs with a task. `servo run --attach <path>` attaches a PNG,
  JPEG, GIF, WebP, or PDF (repeat the flag for more), up to 32 MiB each. Servo
  identifies a file by its first bytes, checks it before the run starts, keeps a
  copy in the session so resume and fork send it again, and shows one dim row per
  file in the terminal. Set `providers.<name>.capabilities.parts` (on a provider
  or one model) to declare which of `text`, `image`, and `pdf` a model takes, so
  Servo refuses a file it cannot read instead of sending it. Secrets are removed
  from message text, not from inside a file.
- Prompt caching. `providers.<name>.caching.mode` (on a provider or one model)
  is `prefix` (the default, for endpoints that cache a shared prefix on their
  own), `markers` (for endpoints that cache only where told, such as Claude
  behind a gateway), or `none`. Anything that rewrites the cached prefix, such as
  a context `drop` or `summarize`, a changed system prompt, or turning markers on
  or off, now says so, unless the mode is `none`. `servo session inspect
  response` shows the tokens the provider read from and wrote to its cache.

### Changed

- `list` works anywhere `ls` does: `servo session|skill|plugin|secret|mcp|config`
  and the `/plugin`, `/config`, and `/permissions` slash commands. `servo secret`
  and `servo mcp` also take `remove` and `delete` for `rm`, and `servo help <command>
  <alias>` opens the page of the spelling it stands for.
- Resuming without an id (`servo run -r`, `servo session resume`, and the
  terminal) now picks the latest session you started, never a child session a
  plugin spawned. Children stay in `servo session ls` and resume by id.
- Warnings from plugins, config, and the prompt budget stay on screen in the
  terminal until you send your first line, and `/new` and `/resume` no longer
  repeat them. A warning from either command is drawn as a warning note.
- `/help` shows each command on one line, cutting a long description with `…`,
  and lists skills in a table of their own.
- A sandboxed command can no longer write a `.servo.json` between the project
  root and the working directory, or anywhere under the working directory, so it
  cannot add project configuration that Servo would later act on outside the
  sandbox.

### Fixed

- Interrupting a turn now interrupts the child session it is waiting on. A command
  is stopped when its turn is cancelled, so one that ignores `SIGINT` or was put
  in the background no longer keeps the child running, and an abandoned `ask`
  stops the turn it started.
- Resuming a session settles everything below it. Servo stops the commands every
  descendant left running, closes each turn a crash left open so a child no
  longer lists as `active`, and tells the model whether the child's work was
  stopped, could not be confirmed stopped, or only had its turn closed. `servo
  run` prints a `warning:` line naming the session, and a child shows as
  `interrupted` in `servo session ls`.

## [0.6.0] - 2026-12-18

### Added

- Steer a message into a turn that is already running. A line typed over a
  running turn now waits under `Steering Messages` and the model reads it at the
  turn's next step, after the command or reply in progress. `Ctrl+Enter` (or
  `Alt+Enter`, `Option+Enter` on macOS, in a terminal that cannot send
  `Ctrl+Enter`) queues it for the next turn instead. On terminals that report
  held modifier keys the send arrow reads `Steer` or `Queue`, and turns to
  `Queue` while you hold `Ctrl` or `Option`. Compaction keeps a steered message
  with the turn it joined.
- Fork a session at a finished turn to try another direction without losing the
  original. `/fork [turn]` copies the session up to that turn and switches to the
  copy, and `servo session fork <id> [--at <turn>]` does the same from a shell. A
  fork keeps the earlier conversation, model, effort, and context edits, carries
  its own copy of the files its log cites, and shows `(forked)` after its title in
  `servo session ls` and the `/resume` picker. The session you fork is not
  changed and may keep running.
- Name a session. `/rename <name>` (also while a turn runs) and
  `servo session rename <id> <name>` give a session a name that replaces the first
  line of its first message in listings. A name is kept across resumes and forks,
  and renaming does not change which session a bare resume opens.
- New sessions are titled from their first message: it is sent once to the
  `summarizer` model (the default model when unset) for a few words, without
  delaying the first turn, and a name you give is never replaced. Set
  `session.auto_title` to `false` to turn it off.
- `servo config list|get|set|unset|edit` and `/config` read and write your user
  config file key by key. A write keeps your comments, key order, and file mode,
  refuses a value the next start would reject (writing nothing), and says when
  the change applies: after `/reload`, next session, or on restart. `edit` opens
  the whole file in `$VISUAL` or `$EDITOR` with the same checks. They never touch
  a project `.servo.json`, and a command the model runs through `bash` cannot use
  them.
- `-c <key>=<value>` before any command overrides a config key for that run only,
  including user-only keys. It is repeatable, never written to a file, still
  applies after `/reload`, and sits above the environment and below dedicated
  flags such as `-m`. It is refused for commands the model runs through `bash`.

### Changed

- `Enter` pressed while a turn runs now steers the line into that turn instead of
  queueing it for the next one. Set `tui.submit_while_running` (user-only) to
  `"queue"` to keep the old behavior and swap the two keys.
- `servo sandbox status` names where a config error came from: the file, an
  environment variable, or `-c`.

### Fixed

- The error for a provider configured with `"api": "messages"` now points at the
  roadmap item that will deliver the Anthropic Messages provider (F9), not at
  unrelated ones.

## [0.5.0] - 2026-12-18

### Added

- The model can manage its own context window with a new `context` command it
  runs through `bash`: `context usage` reports the tokens used against the
  model's window and lists every message, and `context drop`, `summarize`,
  `pin`, and `unpin` leave messages out of what the model is sent, replace them
  with a summary, or protect them. Nothing is deleted: the session log keeps
  every message, and a resumed session shows the model the same view.
- Tool results carry a `[context <percent>%]` meter once the window is half full
  and at each further 10%, as a warning from 90%.
- `providers.<name>.models.<id>.context_window` states a model's context
  window in tokens (user-only). When it is unset, Servo uses the window from a
  cached [models.dev](https://models.dev) catalog, refreshed in the background
  at most once a day without delaying a turn. `SERVO_MODELS_DEV_URL` points the
  fetch at another catalog, or turns it off when empty.
- `/compact` summarizes the older conversation to free the context window. The
  last turn and pinned messages stay as they were, a failed summary changes
  nothing, and `Esc` or `Ctrl+C` cancels it while it runs. The summary is written
  by `model.summarizer`, or the default model when that is unset.
- Optional automatic compaction: set `compaction.auto` to `true` to compact
  before a turn when the last reply came within `compaction.auto_threshold_percent`
  (default 80) of the model's window.
- Repository instructions reach the model. The new `context_files` plugin puts
  `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `CONTEXT.md`, and
  `.github/copilot-instructions.md` from the workspace root in the system prompt,
  and attaches a subdirectory's context file to the output of the first command
  that touches it. Cursor `*.mdc` rule files (always, by glob, described, or
  manual) and Copilot `*.instructions.md` files are read too. Configure it under
  `context_files`: `files`, `read_nested`, `max_context_read_tokens`,
  `max_context_read_lines`, `rule_files`, and `instruction_files`. Context files
  load even when the project is not trusted, and a project `.servo.json` can set
  the `context_files` block only once the project is trusted.
- `context`, `compaction`, and `context_files` can each be turned off with
  `servo plugin disable` or `<name>.disabled: true` in user config.

### Changed

- Disabling the plugin that supplies the context policy in use is no longer
  refused: the session falls back to the next available policy.

## [0.4.1] - 2026-12-18

### Added

- Approve a rerun of a command the sandbox refused. When a command fails
  because the sandbox refused something, the terminal interface asks what to do
  and lists what was refused: `Deny` (selected first), `Allow once` with only the
  named access added, or `Run once without the sandbox`. The whole command runs
  again at most once, and an approval never carries over to a later command. The
  narrow choice is not offered for protected paths, Git directories, file reads,
  or deny rules. Detection reads macOS sandbox refusals from the system log; when
  that is unavailable, Servo warns with code `sandbox.audit` and offers no
  rerun.
- Choose how runs with nobody to ask answer that question with
  `permissions.approval.headless` (`never` by default, or `always`) or
  `servo run --approve never|always`. `always` reruns once with the narrow grant
  and never unsandboxed. The setting is user-only, and `--approve always` is
  refused from a `bash` tool call.
- `/permissions` shows who is asked, the headless policy, and every rerun the
  session was allowed.
- A sandboxed command in a linked Git worktree can commit: Servo allows writes
  to the worktree's own Git directory and the repository's `objects`, `refs`,
  `logs`, and `packed-refs`. Other worktrees' configuration and pointers stay
  protected, so `git worktree add`, `git worktree remove`, and `git gc` in a
  linked worktree are refused and need an unsandboxed rerun.

### Changed

- **Breaking: a newer session log format.** Session event logs that record
  approvals cannot be opened by earlier versions.
- `sandbox.network.mode = "open"` now allows host name lookups.
- `servo run` shows `warning: sandbox denied: …` when a command fails on a
  refusal, and then whether it is rerun.

### Fixed

- `/help` no longer splits a command's usage across table columns when it
  contains a `|`, as `/plugin` does.

## [0.4.0] - 2026-12-18

### Added

- Reasoning effort control: declare the levels a model accepts under
  `providers.<name>.capabilities.reasoning.efforts` or
  `providers.<name>.models.<id>.capabilities.reasoning.efforts`, and set a
  default with `providers.<name>.models.<id>.default_reasoning_effort`. These
  keys are user-only.
- Choose a level with `servo run --effort LEVEL` (alias `--thinking`) or the
  `/effort [level]` slash command (alias `/thinking`). An undeclared level is
  refused with the supported ones named. Explicit choices are remembered per
  provider and model across `/model` switches and resumes, and the TUI status
  row shows the level in force.
- `/reload` rebuilds the running session from the current config between turns:
  plugins, system prompt, hooks, commands, provider, executor, and slash
  commands. The transcript and session ID are kept, a failed reload leaves the
  previous setup in place, and a change to sandbox confinement is reported.
  Logging and telemetry changes still wait for the next session.
- `servo plugin enable|disable <name>` and `/plugin [ls|enable|disable]` turn
  optional plugins on or off in your user config, preserving comments and
  formatting. A change applies after `/reload` or in the next session. Required
  plugins and plugins the session depends on are refused, and model-started
  commands cannot enable or disable plugins.
- Plugins can supply model providers (`providers.<name>.api`), command
  executors (`sandbox.mode`), context policies, and external executable
  commands.

### Changed

- **Breaking: extra_body effort is no longer sent.** `reasoning_effort` set in a
  provider's `extra_body` is no longer sent, and Servo warns about it at
  startup. Declare `capabilities.reasoning.efforts` and
  `default_reasoning_effort` instead.
- **Breaking: older requests can't be verified.**
  `servo session inspect request` can no longer verify requests recorded by
  earlier versions.
- **Breaking: plugins need updates for 0.4.** Plugins and applications built
  against `servo-agent-sdk` 0.3 need source updates for 0.4.
- `servo plugin ls` shows each plugin's state and every kind of contribution,
  and `--json` includes the matching new fields.
- An unknown `providers.<name>.api` or `sandbox.mode` value is reported after
  plugins load, naming the key and the registered ids.
- Session event logs can now contain `session.reloaded` and `reasoning.changed`
  events and `reasoning_effort` fields.

## [0.3.0] - 2026-12-17

### Added

- macOS command containment: `sandbox.mode` can run model-started commands
  under Seatbelt, permitting reads except under protected paths, limiting
  writes to the workspace, the command's session directory, and temporary
  paths, and denying protected paths, session host-owned state, and Git
  metadata.
- A built-in `sandbox` plugin, enabled by default, providing the `macos`
  executor, plus the published `servo-agent-plugin-sandbox` crate.
- Network policy under `sandbox.network`: `off` (default; alias `deny`),
  `allowlist`, and user-only `open` modes, with allow and deny rules for hosts
  and ports (`host`, `host:port`, `[ipv6]:port`; a leading `*.` matches strict
  subdomains; deny wins; port `0` is rejected). In `allowlist` mode, commands
  reach allowed destinations through a per-session local proxy exposed with the
  standard proxy environment variables, and unauthenticated proxy requests are
  refused.
- Network-denial records: blocked connection attempts are written as
  metadata-only `network.denied` events in the session event log and to
  `<servo_home>/logs/network-denials.jsonl`, with the redacted host, reason, and
  command id. A failure to write the log emits a session warning.
- `servo sandbox [status] [--json]` reports the resolved executor, availability,
  confinement, writable and protected paths, network policy, egress broker,
  hosted-boundary caveat, and available executors. The `/sandbox` slash command
  reports the running session's actual posture.
- Project trust store at `$SERVO_HOME/trust.json`, keyed by the canonical local
  project root (symlinks resolved; nearest ancestor with `.git`, or the working
  directory outside a repository) and written with owner-only permissions.
  Manage it with `servo trust [status [--json] | grant | revoke]`; `servo trust`
  is hidden from agent help and refused under `SERVO_BASH`.
- In-TUI startup trust prompt for untrusted project workspaces, with `Trust` and
  `Decline` choices, and user-only `trust.deny_behavior` (`quit` default exits;
  `no_config` starts with every layer of the untrusted project's config skipped
  and a visible notice). Headless `servo run` never prompts: an untrusted
  project with gated config keys exits 2 naming the project root and keys with
  a hint to run `servo trust grant`.
- `tui.transcript_verbosity` (`full` | `condensed`, default `condensed`).
  Condensed folds contiguous pure thoughts and working or succeeded commands
  into one summary row, keeping the current action visible until the next
  arrives; prose, notes, slash output, failures, and user turns stay visible.
  `Ctrl+O` expands one group and `Esc` closes it.

### Changed

- **Breaking: macOS commands are sandboxed by default.** On macOS,
  `sandbox.mode` now defaults to `macos`, so model-started commands run under
  Seatbelt instead of unconfined. Set `"sandbox": { "mode": "none" }` in user
  config to opt out.
- Project `.servo.json` files can no longer widen the sandbox: a project may
  narrow the user's policy (confine `none`, lower the network mode, restrict
  allowlist destinations, append deny rules) but cannot weaken or swap the
  executor, raise the network mode, allow destinations outside the user
  allowlist, or remove deny rules. Project plugin and built-in settings blocks
  now require trusting the project; security-owned keys remain user-only even
  when trusted.
- TUI transcripts default to `condensed`; set
  `tui.transcript_verbosity: "full"` for the previous per-block layout.
- With redaction active, streamed reply text and reasoning now appear
  incrementally as safe redacted prefixes while a tail that may still complete
  a secret is held back; tool-call names stream as they arrive and arguments
  appear redacted after the call attempt.
- When `HOME` is unset or empty, Servo falls back to the account's home
  directory.

### Fixed

- TUI scroll following stays anchored when a streaming block grows taller and
  then folds, so rows above it no longer move; `Ctrl+End` or returning to the
  bottom resumes following.
- Tool-call-only model responses no longer create an empty reply, and model
  errors close the composing state cleanly.

## [0.2.1] - 2026-12-17

### Fixed

- Keychain secrets are loaded lazily on demand instead of all at startup and at
  host redaction boundaries. Only the selected provider's key source is
  resolved at startup; other stored secrets are read only when an operation
  needs them, such as `servo secret get`, a write or removal, or resolving a
  provider that uses the key.

### Changed

- `servo secret ls` reads only the local names index and no longer contacts the
  keychain. An entry deleted outside Servo stays listed until a `get` confirms
  it is absent and prunes it, or `rm` removes it.
- Exact-match redaction uses configured credentials and secrets the current
  process has already resolved; unused indexed secrets are never fetched for
  redaction. Child sessions inherit the values their parent has already
  resolved, so a child's stored prompt is scrubbed without another keychain
  read.
- Plugin SDK: `SecretStore::list` returns index entries without keychain reads,
  `known_values` returns only values already resolved in the process and never
  reads the backend, `refresh_known_values` and `RedactionBoundary::refresh` are
  compatibility no-ops, and `RedactionBoundary::add_known_values_from` inherits
  values another boundary has resolved.

## [0.2.0] - 2026-12-17

### Added

- Keychain-backed built-in `secrets` plugin storing named values, including
  provider API keys, in the OS keychain. Values never enter config, session logs,
  or diagnostics; only a names-and-timestamps index is kept at
  `~/.servo/secrets-index.json`.
- `servo secret ls|set|get|rm` command for managing stored entries. Values are
  read from stdin and only `get` prints them; `ls` shows names and last-updated
  times, and `--json` emits one object per line. Under `SERVO_BASH=1` the command
  is hidden from help and refused.
- Model-boundary redaction for common credential formats and stored values of at
  least eight characters. The `secrets` plugin contributes a redactor and
  redaction hooks, and the host also enforces redaction on bash output, user
  messages, model requests, streamed replies, prompts, tool metadata and errors,
  and child spawn specs. Matches are replaced with `[redacted]` with a
  `[redacted N secret(s)]` notice on affected text.
- Provider key source `api_key_secret` for a logical keychain secret, plus the
  default keychain secret `provider/<name>` when neither key source is set.
- `secrets.disabled: true` user config to remove keychain storage and lookup,
  `servo secret`, and redaction together.
- Published `servo-agent-plugin-secrets` crate.
- Plugin SDK additions: `SecretStore` and `Redactor` contributions, a shared
  `SecretValue`, and a secret-specific error variant.
- Secrets documentation: a concept page, secrets plugin reference, and
  `servo secret` command reference. README adds install instructions, first-time
  config setup, and design philosophy.

### Changed

- Providers name one key source. Setting both `api_key_env` and `api_key_secret`
  is an error, and no config key accepts a raw credential.
- `SERVO_API_KEY_ENV` overrides either key source for a run and still names an
  environment variable.
- Key sources resolve at startup: a missing variable or secret, or a disabled
  `secrets` plugin, fails before the first request.

### Fixed

- Docs site page transitions no longer flash white; navigation preserves theme
  and search and respects reduced motion.

## [0.1.0] - 2026-12-15

### Added

- One model-facing `bash` tool. Commands are discovered through a generated
  command index and invoked as files on the session's `PATH`.
- Canonical Servo-owned transcript, encoded deterministically by providers for
  an OpenAI-compatible Chat Completions endpoint.
- Fixed agent loop with streamed replies, tool calls, cancellation, and
  per-session budgets for system-prompt size.
- Structured event log: committed events are appended to `events.jsonl`, one
  record at a time, and folded into a session snapshot.
- Interactive terminal interface with a transcript, streaming replies, tool
  output, input history, completion, and `/new`, `/resume`, `/model`, `/help`,
  and `/quit` slash commands.
- `servo run` for headless use: task from arguments or stdin, final answer on
  stdout, progress on stderr, `--json` event stream, `--bash-verbosity`
  verbosity, and stable exit codes.
- `servo session` for listing, resuming, and inspecting sessions, including
  system prompt inspection and stored request/response verification.
- Strict JSONC configuration with user, project, environment, and CLI layers;
  provider definitions with `base_url`, `api_key_env`, extra headers, and extra
  request body merged into every call; and explicit user-only keys rejected in
  project configuration with a hint naming the file to change.
- Opt-in OpenTelemetry export, local rotating logs, and `SERVO_THEME` light
  palette support.
- Built-in `core`, `headless`, and `tui` plugins.
- Plugin API with commands, hooks, prompt contributions, frontends, and slash
  commands. Providers and executors are compiled-in seams, not registry
  contributions.
- `servo plugin ls` listing linked plugins in load order with their
  contributions.
- `servo-agent-sdk` (MIT) for embedding the loop and building plugins.

[Unreleased]: https://github.com/brandonburrus/servo/compare/v0.37.0...HEAD
[0.37.0]: https://github.com/brandonburrus/servo/compare/v0.36.0...v0.37.0
[0.36.0]: https://github.com/brandonburrus/servo/compare/v0.35.0...v0.36.0
[0.35.0]: https://github.com/brandonburrus/servo/compare/v0.34.0...v0.35.0
[0.34.0]: https://github.com/brandonburrus/servo/compare/v0.33.2...v0.34.0
[0.33.2]: https://github.com/brandonburrus/servo/compare/v0.33.1...v0.33.2
[0.33.1]: https://github.com/brandonburrus/servo/compare/v0.33.0...v0.33.1
[0.33.0]: https://github.com/brandonburrus/servo/compare/v0.32.0...v0.33.0
[0.32.0]: https://github.com/brandonburrus/servo/compare/v0.31.1...v0.32.0
[0.31.1]: https://github.com/brandonburrus/servo/compare/v0.31.0...v0.31.1
[0.31.0]: https://github.com/brandonburrus/servo/compare/v0.30.0...v0.31.0
[0.30.0]: https://github.com/brandonburrus/servo/compare/v0.29.0...v0.30.0
[0.29.0]: https://github.com/brandonburrus/servo/compare/v0.28.0...v0.29.0
[0.28.0]: https://github.com/brandonburrus/servo/compare/v0.27.0...v0.28.0
[0.27.0]: https://github.com/brandonburrus/servo/compare/v0.26.1...v0.27.0
[0.26.1]: https://github.com/brandonburrus/servo/compare/v0.26.0...v0.26.1
[0.26.0]: https://github.com/brandonburrus/servo/compare/v0.25.0...v0.26.0
[0.25.0]: https://github.com/brandonburrus/servo/compare/v0.24.1...v0.25.0
[0.24.1]: https://github.com/brandonburrus/servo/compare/v0.24.0...v0.24.1
[0.24.0]: https://github.com/brandonburrus/servo/compare/v0.23.0...v0.24.0
[0.23.0]: https://github.com/brandonburrus/servo/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/brandonburrus/servo/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/brandonburrus/servo/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/brandonburrus/servo/compare/v0.19.0...v0.20.0
[0.20.0-rc.2]: https://github.com/brandonburrus/servo/compare/v0.20.0-rc.1...v0.20.0-rc.2
[0.20.0-rc.1]: https://github.com/brandonburrus/servo/compare/v0.19.0...v0.20.0-rc.1
[0.19.0]: https://github.com/brandonburrus/servo/compare/v0.18.1...v0.19.0
[0.18.1]: https://github.com/brandonburrus/servo/compare/v0.18.0...v0.18.1
[0.18.0]: https://github.com/brandonburrus/servo/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/brandonburrus/servo/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/brandonburrus/servo/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/brandonburrus/servo/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/brandonburrus/servo/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/brandonburrus/servo/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/brandonburrus/servo/compare/v0.11.3...v0.12.0
[0.11.3]: https://github.com/brandonburrus/servo/compare/v0.11.2...v0.11.3
[0.11.2]: https://github.com/brandonburrus/servo/compare/v0.11.1...v0.11.2
[0.11.1]: https://github.com/brandonburrus/servo/compare/v0.11.0...v0.11.1
[0.11.0]: https://github.com/brandonburrus/servo/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/brandonburrus/servo/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/brandonburrus/servo/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/brandonburrus/servo/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/brandonburrus/servo/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/brandonburrus/servo/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/brandonburrus/servo/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/brandonburrus/servo/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/brandonburrus/servo/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/brandonburrus/servo/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/brandonburrus/servo/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/brandonburrus/servo/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/brandonburrus/servo/releases/tag/v0.1.0
