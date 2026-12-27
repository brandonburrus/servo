# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

- **Find a session by what was said in it.** `servo session search <text>`
  looks through the titles, what you typed, the replies, and the commands of
  every project, and finds messages that hold every word, in any order and in
  any case; quotes keep words together. Each session shows its newest three
  matching lines, and `--here`, `--since YYYY-MM-DD`, `--limit N`, and `--json`
  narrow or reshape what is listed. In `/sessions`, `/` searches the same
  titles and conversation, and `Enter` opens the session at the match, or its
  agent's page when an agent said it; `Tab` limits the search to this project
  and `Right` shows what is around the match first. Archived sessions are found
  too, a fork does not repeat the messages it copied, and the secrets Servo
  knows are removed.
- **Recall a prompt from any session with Ctrl+R.** `Ctrl+R` in the prompt
  lists what you sent before, in any session, newest first. Type to narrow the
  list, move with `Up` and `Down`, `PgUp` and `PgDn`, or `Ctrl+R`, and press
  `Enter` or `Tab` to put the prompt in the field without sending it; `Esc`
  closes the list with your draft as it was. In vim editing, `Ctrl+R` searches
  in INSERT and stays redo in NORMAL.
- **Export a session to read or share.** `servo session export <id>` writes the
  conversation as Markdown: your messages, the replies, each command with its
  output, what agents answered, and notes where a command was refused, a reply
  interrupted, or the conversation compacted or forked. `--out <file>` writes a
  new file only you can read instead of standard output and never overwrites
  one, and `--thinking` includes what the model thought; `--json` writes the
  session's events instead. `/sessions export` writes the session you are in to
  `~/.servo/exports/`, or to the name or path you give, and `Ctrl+K` has
  `Export as Markdown` for another session. Secrets Servo knows are removed,
  including those learned after the session ran; read an export before you
  share it.
- **Archive sessions you are done with.** `servo session archive <id>...` hides
  sessions, each with its agents, from `servo session ls` and `/sessions`
  without deleting anything. Going on in one brings it back, as do
  `servo session unarchive`, `/sessions unarchive`, and `Unarchive` in the
  list's `Ctrl+K` menu. `servo session ls --archived` lists them, a search still
  finds them and says they are archived, and a resume with no id passes over
  them. A running session cannot be archived.
- **Delete a session for good.** `servo session rm <id>...` (also `remove` and
  `delete`) says what goes and what stays, then deletes the sessions with their
  agents, prompts, and cost in `servo usage`; `--yes` skips the question. A
  worktree with uncommitted, unmerged, or ignored files, one another session
  works in, and an unmerged branch stay, and the question names them. Servo
  refuses a session you keep, one whose deletion could lose the only copy of
  changes you never committed, and a running one, naming the process to stop
  first, and deletes nothing. `/sessions rm` and `Delete` in the list's `Ctrl+K`
  menu do the same from the terminal. An interrupted deletion still leaves the
  session in no list, and the next start of Servo finishes it.
- **Use GitHub Copilot and Copilot Fusion.** The new `copilot` plugin makes
  GitHub Copilot a provider through the installed Copilot CLI, signed in once
  with `copilot login`; no key is needed, `COPILOT_CLI_PATH` names a program off
  your `PATH`, and `copilot.disabled: true` turns the plugin off.
  `/provider add` offers **GitHub Copilot** as `Uses its own sign-in`, and the
  `copilot` preset sets it up. Servo's system prompt and `bash` tool take the place of
  the CLI's own tools, instructions, skills, MCP servers, memory, and
  compaction, and every command runs under your permission mode and sandbox.
  Copilot Fusion (`copilot/fusion`) uses several models for one turn, with its
  tier as the effort level: `standard`, `high`, or `max`. Each step and the
  model that took it shows as thinking, the reply is what Fusion settled on,
  and a command any step asks for runs under your permissions. Copilot states
  what each reply charged in AI credits, and Servo counts one US cent per
  credit, every step included; `/cost` shows it as **As billed**, and a cost
  limit on Fusion needs a `pricing` entry, which can be zero.
- **Arrange the title line and the status line.** `tui.components.titleline`
  and `tui.components.statusline` each take `left`, `center`, and `right` lists
  of templates such as `{model}`, `{effort}`, `{context.percent}`, `{cost}`,
  `{diff.added}` and `{diff.removed}`, `{permission_mode}`, `{sandbox}`,
  `{jobs}`, `{agents}`, `{branch}`, `{cwd}`, `{title}`, `{vim}`, or `{hints}`,
  and a color after a colon as in `{branch:green}`. A template whose values are
  all empty is left out with its words. An entry can be a program instead:
  Servo shows the first line it prints, gives it the values as `SERVO_LINE_*`
  environment variables and none of Servo's other settings, runs it again when
  they change or every `every_s` seconds, and turns one that fails three times
  off until `/reload`. `command` hands a whole line to one program. A project
  can arrange templates and never name a program, a list holds at most 8
  entries, and the two lines run at most 4 programs. Changes apply on
  `/reload`. The defaults show the folder, branch, context, and cost on the
  title line, and the vim mode, model, effort, and keys on the status line.

### Changed

- **Breaking: plugins must be rebuilt for 0.18.** Plugins and applications
  built against `servo-agent-sdk` 0.17 need to depend on 0.18 and be rebuilt to
  work with this release.
- **Models are known by their display names.** Wherever a person reads a model
  or a provider, Servo now calls it by a short name such as `Opus 5.6` or
  `GPT-5.2`, from your config, the catalog, or its ID, and puts the provider's
  name before it only when two usable models read the same. Set `display_name`
  on a provider or a model to choose your own; commands, flags, and config keep
  using the ID.
- **A calmer main view.** The conversation stands in a column at most
  `tui.max_width` columns wide (120 by default, 60 or more, or `"full"`), with a
  clear cell at both edges, and screens a command opens use the whole width.
  Boxes that ask something take the prompt field's place, or stand above it
  when you type to filter, instead of covering the transcript. What needs you
  now shows on a line of its own above the status line, and `● Recording` sits
  at the end of the prompt's top edge. Each turn closes with how it ended and
  how long it took, what it cost, and the lines it changed, and the cost keeps
  up while its agents work. A thought being written takes one row unless
  `tui.thinking_verbosity` is `"block"`, and `Ctrl+P` says the new permission
  mode in the conversation unless one of the lines shows `{permission_mode}`.
  The completion list shows `tui.max_completions` rows (8 by default, 0 turns
  it off), scrolling down goes past the end until one row is left with
  `Ctrl+End` to return, and your question stays on the first row with how many
  rows up it is while you read a longer answer. An empty conversation shows a
  tip, each once, unless `tui.tips` is false, and its opening question changes
  with the time of day. On terminals of 130 columns or more, the `/btw` sidebar
  stands beside the conversation, which moves over and wraps again.
- **Replies may use Markdown and mermaid.** The system prompt now tells the
  model it may reply in GFM Markdown with mermaid, in place of asking for an
  overview summary.

### Removed

- **Breaking: /system-prompt is gone.** The prompt is the System prompt step in
  `/inspect`, with each contribution under its name; `servo session inspect
  --system-prompt` still prints the prompt and the size of its parts.

### Fixed

- **Opening /agents stays on the newest agent.** A session in a process of its
  own could answer before its newest agent was in the list, so the screen
  opened on an older one; it now waits for the newest.

## [0.17.0] - 2026-12-27

### Added

- **See what a session and its agents spent.** `/cost` opens a screen with the
  total and how much of each cost limit is used. `Tab` and `Shift+Tab` split it
  by agent, by message, or by model, it keeps up while the session works,
  `Enter` opens the agent or message in `/inspect` with each step's cost, and
  `/inspect cost [id]` opens on its Cost & time view. A model with no known
  price makes the total `Unknown`. The budgeting plugin supplies the figures.
- **Look through every release.** `/changelog` opens a page with the release
  notes of the version you are running and every earlier one, built into the
  binary so it works offline. `Enter` goes into a release, `/` searches the text
  of every release, `g` jumps to a change in its release, and `Left`/`Right`
  fold a kind of change or step between changes. A host that ships no changelog
  says so, naming its version.
- **Keep working when a provider is down.** Set `model.backup` to a list of
  models, or `backup` on one model, and when a provider is rate-limited,
  overloaded, unreachable, or still failing after its retries, the turn goes on
  with the next one, saying which model is answering; `/inspect` shows what was
  wrong with the one before. A backup whose key is missing, whose context window
  is too small, whose price a cost limit does not know, or that a
  `pre_model_switch` hook refuses is skipped and named. A rejected key, spent
  credit, an invalid request, a conversation that is too long, and a reply that
  already started do not switch. With `model.backup_switch` set to `"ask"`,
  Servo asks before switching and does not switch when nobody can answer, as in
  `servo run`. A resumed session starts on the main model again.
- **Comment on changed lines in /diff.** In `/diff`, press `c` on a line, or
  `Space` to select lines first, to write a comment; `e` opens the file in
  `$VISUAL` or `$EDITOR` at that line, and `i` shows in `/inspect` the command
  that last changed it. `s` puts your comments in the prompt with the lines
  they quote, and nothing is sent until you send it. Comments follow lines that
  move, say when what they quote changed, and stay with the session until you
  quit Servo.
- **Bring a fork's changes back.** `/fork take` shows what a copy changed, file
  by file, and `t` copies it into the original's checkout uncommitted; in the
  original, `/fork take` lists the copies to choose from and `--undo` puts back
  what was taken. When a file does not fit because you changed the same lines,
  the page marks it and names the `git merge` that combines them. `servo
  session take <id>` does the same for a closed fork, with `--yes` and
  `--undo`. Taking asks first when a job or agent in either session may be
  writing files, and the original's model is told which files changed.
- **Start a fork from an earlier turn's files.** At the end of each turn the
  worktree plugin records the checkout's files. When you fork at an earlier turn
  and the files have changed since, `/fork` asks whether the copy starts with
  the files as that turn left them or as they are now; `--files turn` or
  `--files now` answers it, and `servo session fork` takes `--files` too.
  Without a record, only the files as they are now are offered and the reason
  is named. The records of the latest 100 turns are kept; `worktree.snapshots`
  changes that, and `servo storage` and `storage.trim` know them as `snapshots`.
- **Use an MCP server's prompts and resources.** Each prompt a server offers is
  a slash command named `/<server>:<prompt>`, with its arguments in the
  completion list and your line given back when one is missing. A resource is
  named with `@<server>:<address>` and found by its title, name, or address;
  Servo reads it when the turn starts and sends it after your words, and names
  non-text data with its type and size instead. The model can list and read
  resources with `mcp-<server> --resources` and `mcp-<server> --read
  <address>`. Names and addresses are cached under `cache/mcp/` so they can be
  offered before a server starts.
- **Choose the model that reviews commands.** In `/permissions`, press `r` on
  `Auto` to pick the reviewer from the models made for decisions, such as
  TypeSafe's Jev, or from your own models. The list shows what each one costs,
  whether its key is set up, and which companies receive your commands; Servo
  says what they get and asks before a company sees them for the first time.
  The choice is saved as `model.permissions` and reviews the next command.
- **TypeSafe's Jev is a built-in provider.** A `typesafe` preset serves Jev as
  a decision model for `model.permissions` and `model.decision`, priced at
  $0.042 per million input tokens. `servo provider add typesafe --reviewer`
  sets it up with `TYPESAFE_API_KEY`, and `--reviewer` on `servo provider add`
  makes a model the reviewer while naming the companies that receive your
  commands. Jev is also served by the `openrouter` (`typesafe/jev-1.16`),
  `opencode`, and `opencode-go` presets without `api_by_model`.
- **Start a background session from the list.** In `/sessions`, `Ctrl+N` opens
  a field for a task in place of the list: `Enter` starts it in the background
  and returns you to the list, `Ctrl+Enter` also goes to it, and `Tab` chooses
  the project folder, or a path you type. It uses the settings of its folder,
  asks about a project you have not trusted, and keeps your text if it cannot
  start. `tui.start: "sessions"` makes plain `servo` open the list.

### Changed

- **Breaking: plugins must be rebuilt for 0.17.** Plugins and applications
  built against `servo-agent-sdk` 0.16 need to depend on 0.17 and be rebuilt to
  work with this release.
- **Breaking: a fork works in its own worktree.** `/fork`, `servo session
  fork`, `servo -r --fork`, and `servo run -r --fork` now put the copy in a git
  worktree on a branch of its own, with your uncommitted changes as one commit
  on that branch; files git ignores are not copied. Outside a git checkout, or
  with the worktree plugin off, the copy works in the source's folder and says
  why. `--here` keeps a fork in the source's folder. A fork's worktree that
  nothing was done in goes when the fork closes and is made again if you resume
  it, and `servo session ls --json` gains `workspace` under `forked_from`.
- **Breaking: /plugin and /config open pages.** `/plugin` opens a page showing
  what each plugin gives you, its settings, and why one cannot be turned off; a
  change applies at once, or when a running turn ends, without `/reload`.
  `/config` opens a page of every setting grouped by subject, with its value,
  default, choices, when it applies, and what overrides it for this session;
  values are checked before they are saved and `u` resets one to its default.
  The typed forms still answer in the transcript: `/plugin ls`, `enable`,
  `disable`, and `/config ls`, `get`, `set`, `unset`.
- **Breaking: /undo shows changes before restoring.** `/undo` opens a page that
  groups changes under your messages and lists each file as changed back,
  re-created, or removed, with line counts; `Enter` shows the changed lines,
  and `r` restores after asking. `/` finds a change by its label, your message,
  or a file it touched, and what is shown is compared with your files when you
  opened the page.
- **Breaking: /worktree opens a page of worktrees.** `/worktree` lists the
  repository's worktrees in three groups: the one you are in, ones another
  session is in, and free ones. Each shows its branch, the sessions in it,
  uncommitted files, and commits its upstream lacks; `Enter` goes to a session
  or starts one in a free worktree, `n` creates one, `x` removes a free one
  Servo created after asking, and `a` turns automatic worktrees on or off.
  `/worktree ls` still prints a table.
- **See and change permissions from one page.** `/permissions` opens a page
  with the mode, your rules, the last 20 reviews, and the sandbox. `Enter`
  changes a mode or a rule, writing your user config so it applies from the
  next command, `Ctrl+S` also makes a mode your default for new sessions, `a`
  adds a rule, `c` checks what would happen to a command without running it,
  and `/` searches all four parts. `/sandbox` opens the same page on its Sandbox
  part.
- **MCP servers are managed from a /mcp page.** `/mcp` opens a page of your
  servers, those that need you first, where `Enter` does what a server needs,
  such as approving a project's server or logging in, or shows its tools,
  prompts, and resources; `Ctrl+K` lists every action: approve, log in or out,
  try again, restart, turn on or off, and remove. `a` adds a server in guided
  steps, with its key kept in the keychain. A change there applies at once, or
  when the running turn ends, without `/reload`, and other servers keep running.
- **See jobs and agents on their own screens.** `/jobs` opens a screen of the
  session's background jobs, running ones first with the last lines of their
  logs, how each stands, `Enter` for the whole log, `x` to stop a running one
  after a question, and `/` to search names, commands, and logs; `/jobs list`
  prints a table. `/agents` lists working agents, then ended ones with their
  answers, then the definitions to start one from, with details beside the list
  and `/` to search them all.
- **Side questions answer in a sidebar.** `/btw` shows its answer in a sidebar
  over the right of the transcript, where `c` copies it, `p` puts it in your
  prompt without sending, and `r` asks again after an error; `Esc` closes the
  sidebar while the question goes on, `Ctrl+C` stops a question that has no
  answer yet, and the status row says when an answer is ready. The last
  question stays in the terminal's memory, so bare `/btw` opens it again.
- **Stored sessions take less space.** A changed request now stores only the
  messages that differ from the request before, and a session's restore points
  are packed when it ends, so long sessions use much less disk. `storage.trim`
  now defaults to `checkpoints`, `snapshots`, `outputs`, and `jobs`; over
  `session.storage.session_limit` the oldest turn snapshots go first, and
  `servo storage` and `/storage trim` accept `snapshots`.

### Removed

- **/jobs no longer lists agents.** `/jobs` lists the session's background
  commands only, `/agents` is the screen for agents, and `/jobs list --only` is
  gone.

## [0.16.0] - 2026-12-26

### Added

- See and switch between your sessions in one list. `/sessions` (`/resume` is a
  second name), `Ctrl+G` from the prompt, and `servo -s` from the shell open
  it: the running sessions of every project, with the ones that need you
  first, then the ones that run, then work that ended while no terminal showed
  it, and this project's saved sessions below. Move with the arrows or `j` and
  `k` and press `Enter` to go; the session you leave keeps running. `/` finds a
  session by its title or folder, `Tab` lists the saved sessions of every
  project or only of this one, `Ctrl+X` stops one after a question, and
  `Ctrl+K` offers the other actions: stop, mark as seen, rename, and show all
  projects. Words after `/sessions` open a session by its title or ID at once.
  `Finished` sessions stay listed with their last words until you open them or
  mark them as seen, for at most 7 days, and what you wrote without sending
  stays with its session in this terminal. Opening a session of a project you
  have not trusted asks about it first. `servo -s` takes only `--cwd` and `-c`.
- Preview a session from the list with `→`: its conversation takes the place
  of the list while you stay in the session you came from. Send it a message,
  or answer its question or permission request with the same choices as in the
  session, and it goes on without you switching to it. `Enter` with nothing
  written opens the session, and `Esc` or `Ctrl+C` goes back to the list,
  leaving a question open. `PgUp` and `PgDn` scroll, and `Ctrl+Y` brings up a
  question that waits behind what you are writing. `@` names a file as in the
  prompt and files in an unsent message go with it; a line that starts with
  `/` or `!` needs the session open, where a second `Enter` takes it, and a
  command too long to show in full can only be approved there. A saved session
  shows its last messages and starts again for your message, asking about
  trust first when needed. Previewing does not count as a terminal showing the
  session, and a time in `session.on_ask_detached` does not run out while you
  look.
- Look through everything a session did with `/inspect`. Every step is listed
  in order under the message it answers, with the selected step's details
  beside the list, and `Enter` gives it the whole page. `Tab` and `Shift+Tab`
  move between Everything, Commands, Problems, Permissions, and Cost & time,
  and `/` finds text in messages, commands, output, reasoning, and the system
  prompt. A step shows a command's line, how it ended, its output, what let it
  run or why it was refused, blocked hosts, the hooks that ran, and its time
  and cost; a turn that ended early says what ended it and how to go on, and a
  message shows what Servo added to what you typed. Compactions and dropped
  messages stay in the list dimmed and link to the steps they replaced, and a
  compaction that failed is listed under Problems with its reason. Press
  `Enter` on an agent to see its own steps, `g` to go to the agent a step
  belongs to, and `o` to sort Cost & time by the slowest or most expensive
  step. When something is wrong with the log on disk, the page says so.
- See what the model and the reviewer were sent from `/inspect`. Press `m` on
  a step for the system prompt, tools, and messages of the request that made
  it, with what is new since the request before marked `New`, and `e` to open
  every part. `r` shows the exact body of the request rebuilt from the log and
  checked against the hash recorded when it was sent, and on a reviewed
  command `m` again shows the reviewer's instructions, the command it saw, and
  its questions, with `r` for the file Servo kept of the review. `r` on a step
  shows the log records it was made from, laid out by field and again as the
  exact lines, and `c` copies them. A reviewed command in the `auto` mode also
  shows what the reviewer decided and why and what the review cost. Sessions
  from older versions of Servo open with the parts they did not record marked
  as missing, and `/compact` now keeps why it failed in the log.
- See the files that changed and how each one changed with `/diff`, which
  changes no file and sends nothing to the model. It opens on what the last
  turn did, and `Tab`/`Shift+Tab` or `/diff uncommitted`, `/diff session`, and
  `/diff branch` compare since the last commit, since before the session's
  first turn, or since the branch left the default branch. The selected file's
  changes are beside the list, each file names the command that last changed
  it, `Enter` opens a file at full width, `[` and `]` go to the previous or
  next change, `/` looks for text in names and changed lines, and `Ctrl+R`
  shows the files as they are now. Files git ignores are left out; a binary
  file shows its size before and after, a file git filters shows that, and a
  file over 1 MiB or with more than 20,000 changed lines shows only its counts.
  An agent that changed files in a worktree of its own is listed apart. The
  last turn and session views need the checkpoints plugin, and the uncommitted
  and branch views need the worktree plugin; the branch view also needs a
  default branch. `tui.diff_tint: false` turns off the colored backgrounds on
  added and removed lines, keeping the `+` and `-` marks. Servo runs nothing
  that the repository configures.
- `/help` with no argument opens a screen of every command by topic, with your
  agents and skills after them. `Enter` or `Right` opens a topic, `/` searches
  names, aliases, subcommands, help text, agents, and skills, and `Enter` on a
  command, skill, or agent closes the screen and writes it in the prompt,
  ready to send; an agent writes `/agents start --agent <name>`. In a terminal
  under 110 columns wide it shows one list at a time.
- `/keybinds` opens with the keyboard on its list, groups the bindings by
  where they work, and searches after `/` or for the text after the command.
  After a space, the completion list now offers arguments for `/effort` (the
  levels the model supports), `/branch` (branches with what you type in their
  name, newest first), and `/fork` (finished turns, newest first), as well as
  `/sessions`, `/diff`, and `/help`.
- Attach an image, a PDF, or a recording to a message. Press `Ctrl+V` for an
  image on the clipboard, paste or drag full paths (up to 10 files at once),
  or name the file with `@path`, outside the project too as in
  `@~/Desktop/shot.png`. Images can be PNG, JPEG, GIF, or WebP, and recordings
  WAV or MP3, each at most 32 MiB and 128 MiB together in one message. A
  clipboard, dragged, or pasted-path file shows as a placeholder such as
  `[Image: pasted-1.png]` that `Backspace` or `Delete` removes with the file,
  and a message may hold files alone. Servo never attaches a protected file
  such as one in `~/.ssh`, or one in `sandbox.read_deny`. On macOS `Ctrl+V`
  reads the clipboard with `osascript`, and on Linux with `wl-paste` on Wayland
  or `xclip` on X11; over SSH it is refused, so copy the file over and name it
  with `@`. If the model does not take that kind of file, the message comes
  back to the prompt with its files. A `/` or `!` command, a line that loads a
  skill, and a message to an agent cannot carry a file. The history keeps your
  text and not its files, and `Ctrl+E` shows each placeholder as its label.
- Ghostty and kitty draw an image you sent in the conversation under its file
  name, up to 60 columns wide and 16 rows high and never more than half the
  window's rows. A resumed session shows its images too, and an animated GIF
  shows its first frame. Other terminals, tmux, screen, Zellij, `NO_COLOR`,
  and an image over 64 million pixels show the file name alone.

### Changed

- **Breaking:** plugins and applications built against `servo-agent-sdk` 0.15
  need to depend on 0.16 and be rebuilt to work with this release.
- `/sessions` is now the command that lists and switches sessions, and
  `/resume` stays as an alias. `/sessions keep [off]` is its subcommand, and
  the line at startup that names other running sessions says `/sessions`
  instead of `servo session ls --running`. `servo session` with no subcommand
  opens the list in a terminal, and in a pipe or a `bash` call prints the list
  as before. `/help` with no argument opens the screen instead of printing the
  list in the conversation, `/inspect` opens the step view instead of the
  message table, and `/keybinds` opens on its grouped list.
- An open session and its agents stay under `session.storage.session_limit`, 1
  GiB by default. Over it, the oldest restore points go first and their space
  is freed, then saved output and job logs of agents that have ended; points
  made since your latest message stay, and a kept session drops nothing and
  stops at its limit. Servo warns once when no more room can be made, and what
  changed meanwhile becomes one restore point, `Changes since the last
  checkpoint`, once there is room again. While the disk has under 1 GiB free,
  new restore points and saved full command output stop with a warning, while
  job logs continue. A session's temporary folder, which commands use as
  `TMPDIR`, is emptied when the session ends, with those of its agents, and by
  the daily cleanup after a crash.
- Restore points leave out a file larger than `checkpoints.max_file_size`,
  50 MiB by default, and warn once naming it; `/undo` leaves such a file as it
  is and restores the rest. Both `checkpoints.max_history` and `max_file_size`
  are user-only and refused in a project `.servo.json`.
- The diagnostic log begins a new file each day and at 25 MiB, keeps up to six
  earlier days as `servo.log.<date>`, and holds at most 50 MiB in all, dropping
  the oldest lines first. The sandbox's log of refused connections keeps at
  most 10 MiB in two files.
- Switching to a model that cannot read earlier thinking now says so once per
  switch, naming the model switched to. The thinking stays in the conversation
  and is sent again if you switch back. On Google's Interactions API a thought
  goes back to any model of the same provider entry, while on Generate Content
  it goes back only to the model that wrote it.
- A file attached to a message you edit or recall returns as placeholders at
  the start of the line, and deleting one sends the message without that file.
  A message with files returns only to the terminal that sent them. In a line
  recalled from the input history or edited with `Ctrl+E`, `@` attaches only a
  file inside the project folder.

## [0.15.0] - 2026-12-26

### Added

- Review commands with a model in the new `auto` permission mode. A command no
  rule decides goes to the reviewer: a harmless one runs, and a risky one is
  refused with the reason and the model is told to find a safer way. You are
  asked when it repeats the same line, another command of the same kind is
  flagged, three are flagged in a row, ten in total, or a review fails. Choose
  `auto` with `permissions.mode`, `--permissions auto`, `/permissions auto`, or
  `Ctrl+P`; the choice is saved with the session. `Ctrl+P` skips `auto` with
  the reason when its reviewer cannot work. Your `ask` and `deny` entries still
  come first, commands that only read run at once, and plain project edits run
  without a review when the sandbox and a restore point confirm they can be
  undone. MCP calls that `manual` would ask about are reviewed too.
- Choose the reviewer with `model.permissions`, then `model.decision`, then
  your session model. It can be an ordinary model or a decision model such as
  TypeSafe's Jev through the `systemone` API, with a `flag_above` cutoff.
  `permissions.auto.allow` and `auto.flag` give the reviewer policy in plain
  words, and `auto.context` chooses whether it sees earlier commands or the
  text of scripts; a project can add `auto.flag` entries but cannot choose
  `auto` or its reviewer. Reviews count toward token and cost limits,
  `/permissions` lists the last 20 with their answers,
  `servo permissions check` reports `review`, and `servo doctor` names the
  reviewer. The new built-in `reviewer` plugin can be turned off with
  `reviewer.disabled`, which leaves `auto` unavailable.
- Set up a model provider without editing JSON. With no model configured,
  `servo` opens a guided setup: pick a provider, give its key or use the one
  its environment variable holds, wait for a free check, and choose a model.
  Nothing is written until the last step. `/provider add` opens the same setup,
  and `/provider` lists, removes, and tests providers and applies a change to
  the open session at once. `servo provider add|ls|show|rm|test` does the same
  for scripts without asking anything; `add` refuses an existing name or an API
  no enabled plugin speaks, `ls` and `show` never print a key, and `rm` removes
  a provider and its stored key unless another provider uses it or a model role
  needs it. Only `ls` and `show` are available to the model's `bash` tool.
- Built-in provider presets fill in an address, preferred API, and prompt
  caching, so an entry needs only its key, such as
  `"anthropic": { "preset": "anthropic", "api_key_env": "ANTHROPIC_API_KEY" }`.
  Sixteen hosted presets and three local ones ship; Ollama, LM Studio, and
  llama.cpp are found on this machine during setup and sent no key unless you
  name one. Once downloaded, the models.dev catalog's other providers are
  searchable in setup, marked `From models.dev` with the address shown to
  confirm.
- Choose among the models of every configured provider with `/model`. The list
  groups models by provider, shows context window, price, effort levels, input
  kinds, and what switching costs, and searches with `/`. `Enter` uses a model
  for this session, `Ctrl+S` also starts new sessions on it, `←`/`→` change its
  effort, `Ctrl+R` asks providers for fresh lists, and a last row opens
  provider setup. Models known not to call tools are hidden until searched, and
  a model with a window smaller than the conversation cannot be chosen.
- Servo speaks Anthropic's Messages API, OpenAI's Responses API, Google's
  Generate Content and Interactions APIs, and the `systemone` decisions API
  natively, all built into core. Built-in presets pick their API and prompt
  caching; a gateway can choose an API by model with `api_by_model` and a URL
  by API with `base_url_by_api`. Each API carries thinking across steps while
  it stays valid, keeps conversations stateless where the provider offers it,
  and uses the provider's cache scheme, including `caching.ttl` for Claude.
  `servo session inspect request` replays the built-in Chat Completions,
  Messages, Responses, Generate Content, and Interactions requests. Settings
  the API does not take, such as `seed` on Messages, `store: true` or
  `previous_response_id` on Responses, or `temperature` on Interactions, are
  refused with an error naming them, and audio attachments are sent only where
  the API takes them.
- See what Servo knows about your models, and where each fact came from, with
  `servo provider test <name>`. It asks the provider for its model list, which
  is free, keeps the list, and prints each model's context window, effort
  levels, input kinds, and structured output with their source. Your config
  always comes first, then the provider's list and the models.dev catalog
  (which refreshes in the background at most once a day), and conflicting facts
  resolve by their own rule, such as the smaller context window. `--probe` asks
  the endpoint with a few short billed requests after saying how many, and
  records rejected settings so Servo refuses them later; a declaration in your
  config overrides it. `SERVO_MODELS_DEV_URL` points the catalog elsewhere or
  turns it off.
- Keep stored sessions under a disk limit. Conversations are always kept, while
  restore points, saved long command output, and background job logs can be
  removed: by default anything unused for 30 days, then from the least recently
  used sessions when all stored sessions exceed 16 GiB. Set the
  `session.storage` keys `limit`, `trim`, `trim_after_days`, and
  `over_limit: "warn"` to change it. The cleanup runs at most once a day beside
  a session; open, kept, and sessions whose commands may still run are never
  trimmed, and a trimmed session still resumes and forks, with `/undo` saying
  when older restore points went. See usage and what goes next with
  `servo storage [--json]`, and remove files now with `servo storage trim`
  (`--dry-run`, `--yes`, `--older-than`, `--session`, and kinds). In a session
  use `/storage`, `/storage sessions`, and `/storage trim`; protect a session
  with `servo session keep <id> [--off]` or `/sessions keep [off]`, and see
  storage in `servo doctor`. Worktrees, the voice model, and logs stay outside
  the limit.
- Get told when a session needs you while you look elsewhere. With
  `tui.notifications.method` set to `auto`, a terminal that is not in front
  shows a notification in Ghostty, kitty, WezTerm, or iTerm2 and rings the bell
  in any other; `bell` always rings and `off` does nothing. `on` chooses what
  you hear about: `needs_you` for a command, question, or keychain wait,
  `error` for a failed or stopped turn, and `finished` for completed work, and
  `min_work_s` sets how long work must take before `finished` tells you; work
  with an agent always counts, and agents working side by side give one
  notification at the end. Notifications of one session are at least 5 seconds
  apart and combine what happened between. While no terminal shows the session,
  `detached: "system"` sends a system notification with `osascript` on macOS
  (under Script Editor) or `notify-send` on Linux, following `on` and
  `min_work_s`; other open Servo terminals show a line about the session too.

### Changed

- **Breaking:** session logs use a newer format (schema version 9). This
  release still opens older sessions, but older versions of Servo cannot open a
  session it wrote. `servo run --json` streams carry schema version 9.
- **Breaking:** plugins and applications built against `servo-agent-sdk` 0.14
  need to depend on 0.15 and be rebuilt to work with this release.
- **Breaking:** a project's `.servo.json` can no longer set
  `checkpoints.max_history`; setting it is a configuration error. The first
  restore point after your latest message is always kept beyond the cap, and
  restore points of sessions unused for 30 days may be removed by the storage
  cleanup.
- A provider entry with no `preset` and no `api` whose `base_url` is exactly a
  built-in provider's now gets that provider's defaults, including its API and
  caching; set `api` to keep another, such as `chat_completions`.
- Effort levels, input kinds, structured output, output limits, and tool
  calling now also come from the provider's saved model list and the models.dev
  catalog. `/effort` names where its levels come from, refuses a level a source
  rules out, warns once and sends the level when no source lists any, and
  returns to the previous level if the provider rejects it. Request options and
  attachments a model is known not to support are refused before sending,
  naming the source or setting; your config still wins.

### Fixed

- A configured provider header that never carries a credential
  (`anthropic-beta`, `api-revision`, `user-agent`, `x-opencode-session`, or
  `x-title`) is no longer treated as a secret, so its value matching a folder
  name no longer hides that folder in replies or in the system prompt. Other
  header values are still redacted.
- Starting in a very large project, such as a home directory, no longer repeats
  a failed trust walk in the session process, which could run into its time
  limit, so the start opens. `Ctrl+C` now always leaves while Servo waits to
  open: the first press clears what you typed, and the next quits.
- A provider reply of `402` reporting `insufficient_quota` is treated like
  spent credit and is not retried.

## [0.14.0] - 2026-12-25

### Added

- Each session you open in a terminal runs in a process of its own, so closing
  the terminal, losing the connection, or typing `/detach` leaves the turn, its
  agents, and background jobs running. Come back with `servo -r` or
  `servo session resume`: it joins a session that is running and opens one that
  is saved, takes the running session in this checkout when given no id, and
  lists the running ones and asks when there are several. A session left with
  nothing to do ends after 10 minutes and is saved, and a session nobody has
  written in yet ends when you leave it. Updating Servo does not end a running
  session, which goes on with the version it started with.
- `/quit`, and `Ctrl+C` on an empty prompt, asks when a turn, an agent, or a job
  is still running, with `Detach` first and `Stop` second. While another
  terminal shows the session, `/quit` closes only that terminal and says so.
  `session.on_disconnect` (`"detach"`, `"finish_turn"`, or `"stop"`) decides what
  a lost terminal does, and `session.on_ask_detached` (`"wait"`, `"refuse"`, or
  a time such as `"30m"`) decides what becomes of a question while no terminal
  shows the session. A question waits without a limit by default.
- When a session no terminal shows needs you, stops with an error, or finishes
  work that took at least 30 seconds or used an agent, Servo sends a system
  notification under the session's title (Script Editor on macOS, `notify-send`
  on Linux) and shows a line in other open terminals.
  `tui.notifications.detached` set to `"off"` turns the system notifications
  off, while other open terminals still show the line.
- Several terminals can show one session at once. All see the same conversation
  and the same waiting messages, any can type and answer, the first answer
  counts, and each keeps its own draft, scroll position, size, and theme.
  `/new`, `/resume`, `/fork`, and `/worktree new` leave the session you were in
  running and say what is still going in it, and `/fork` now works during a
  turn.
- Find, end, and script running sessions: `servo session ls` says `working`,
  `needs you`, or `idle` for a running session in its `STATUS` column,
  `servo session ls --running` lists only running ones from every folder, and
  `servo session stop <id>...` or `--all` interrupts the work, stops its agents
  and jobs, and saves the session. Starting Servo says how many other sessions
  are running and how many need you. `servo session ls --json` adds a `running`
  object with `state`, `since`, `line`, `agents`, and `surfaces`.
- Leave a headless run in its own process with `servo run -d`/`--detach`, which
  prints the session's id and exits once the task is in the log, and name a
  session with `--name`. The run's limits, `--output-schema`, `--on-ask`,
  `--approve`, `--allow`, and `--deny` hold until the run ends, and
  `--on-ask wait` keeps a question for you instead of refusing it.
- Wait for a session with `servo session wait <id>`, which prints its last answer
  and exits as `servo run` would have, with `--timeout <seconds>` (exit `124`),
  `--progress`, and `--json`. It works after the session has ended too.
- Give a running or saved session another message with
  `servo session send <id> <message|->`, with `--steer` to deliver it to the
  turn that runs, `--attach <path>`, `--from <name>`, and `--wait` to wait for
  the answer. `-` reads the message from standard input.
- Mark text that somebody else wrote, such as an issue or an email, with
  `--from <name>` on `servo run` or `servo session send`. The name holds at most
  40 letters, digits, and `-_./#:`. The model reads the text between lines that
  say where it came from and that it does not speak for you, the transcript
  shows it under that name, and a message from elsewhere can be dropped but not
  edited.
- Messages that wait are listed above the prompt as `Queued Messages`,
  `Steering Messages`, and `Not sent` (from a session that stopped or crashed
  before sending). `Alt+Up` and `Alt+Down` (`Option` on macOS) open the next or
  newest waiting message in the prompt to change or drop, `Ctrl+X` drops every
  waiting message, and an edited message keeps its files and returns to its
  place. Messages that still waited when a session ended are never sent by
  themselves when it opens again.
- Type speech into the prompt with voice input: press `Ctrl+T` or type `/voice`,
  speak, and the words appear at the cursor to edit before you send them.
  Recognition runs on your machine in a process of its own that ends when idle,
  and audio stays in memory. One terminal records at a time. The first use
  offers to download NVIDIA's NeMo-Speech.cpp and a Nemotron model (about 710 MB)
  after showing their sources and licenses.
- Choose what language voice input speaks with `voice.language` (`"en"` by
  default, a locale such as `"de-DE"`, or `"auto"` for the multilingual model),
  record only while holding the key with `voice.record` set to `"hold"` in a
  terminal that reports key releases, and cap one recording with
  `voice.max_recording_s` (300 seconds by default). `servo voice rm` deletes the
  downloaded models and program.
- A long session opens at its newest messages and loads older ones as you scroll
  up; `Ctrl+Home` loads and shows the first message.
- `servo doctor` warns on Linux when logging out would end the sessions you left
  running, because `KillUserProcesses` is on for you.
- `servo session fork` can read a session in the middle of a turn.

### Changed

- **Breaking:** session logs use a newer format (schema version 7). This release
  still opens older sessions, but older versions of Servo cannot open a session
  it wrote. `servo run --json` streams carry schema version 7.
- **Breaking:** plugins and applications built against `servo-agent-sdk` 0.13
  need to depend on 0.14 and be rebuilt to work with this release.
- The default `dark` theme is darker: page `#17151c`, band `#231f29`, and
  selected `#2f293a`, and the documentation's dark surfaces moved with it.
- Joining a running session with `servo -r` applies the permission mode at once
  and the model and effort when the current turn ends, warns that `-c` changes
  nothing there, and refuses `--read-only`, `--agent`, and `--simple`.
  `servo run -r`, `servo session move`, and `servo session rename` refuse a
  running session; rename it with `/rename` or end it with `servo session stop`
  first.
- A `@file` mention is read when the turn for its message starts, so a message
  that waited behind a turn sends the file as it is when its own turn comes.
- A detached session's commands take `SSH_AUTH_SOCK`, `SSH_CONNECTION`,
  `DISPLAY`, `WAYLAND_DISPLAY`, and `XAUTHORITY` from the terminal attached last,
  when `sandbox.env_allow` passes them; one the last terminal lacks is unset.
- The slash commands that act on the session, such as `/model`, `/config`,
  `/fork`, and `/reload`, are now a built-in `commands` plugin linked in every
  build. Setting `commands.disabled` to `true` turns them off, including
  `/plugin`; the default build now links seventeen plugins, adding `voice` and
  `commands`.
- `servo run`, `servo secret`, and `servo mcp` say on stderr when they wait for
  the OS keychain, also with `--quiet`, and a second signal during that wait
  ends `servo run`.
- A question from an agent shows its name cut to 40 characters and the folder
  the command runs in.
- When the model starts agents, its `agent` command now prefers `agent start`
  over `agent run` for most uses, and keeps `agent run` for piping the answer
  into another command.

### Fixed

- A message whose turn is stopped while it waits for the provider's key, or that
  a hook refuses, returns to the prompt with the messages behind it and its
  files, ready to edit and send again. A line still on its way to the prompt
  when the terminal quits goes to the input history.
- A line typed behind a slash command whose only sign of success is a notice,
  such as `/branch`, `/worktree rm`, `/jobs kill`, `/mcp add`, or `/undo`, now
  goes out when the command has done its work instead of waiting.
- The reason a hook gives for stopping a turn, its hint, a fault's error, and
  what a plugin reports with `warn`, `notice`, and `progress` are redacted
  before they are shown or logged, like the rest of the log.
- Servo's lock files cannot be read or written by commands, so a command can no
  longer hold one to block a later start, and every wait for a lock has a limit.
- Listing sessions reads only the files on disk, so a session whose process
  hangs no longer holds the listing up.

## [0.13.0] - 2026-12-25

### Added

- Commands that name the same shell share a folder and exported variables, so
  the model can activate a virtual environment once and run the tests in the
  next command. Each command is still a fresh process: functions, aliases, and
  running programs are gone when it ends, and quitting Servo clears every
  shell. The transcript shows the name in front of the command, such as
  `[py] pytest`. Values stay in memory and are never recorded. Once a shared
  shell's variables change, commands there that would run without asking ask
  first, and the question names the changed variables.
- Try permission rules before relying on them with
  `servo permissions check "<command>"`. It runs nothing, prints the verdict
  (`allow`, `ask`, `deny`, or `unreadable`), and lists each command or file
  with the entry, mode, or reason that decided it. `--mode all|manual` tests
  another mode and `--json` prints the table as data.
- Agents now ask you for permission instead of having their command refused. The
  question opens in your session, with the agent's number, name, and folder; the
  agent waits while the other agents go on. Press `Ctrl+Y` to answer sooner. The
  status row counts agents that wait, and stopping an agent withdraws its
  question. One `This session` or `Always` answer also settles the other waiting
  questions it covers.
- Open a tool no MCP server tagged as read-only to read-only agents by allowing
  the server and tool by name, such as `"mcp-github search_issues": "allow"`.
  Answering `Always` to a question about such a tool writes the same entry. A
  tool the server marks destructive stays refused.
- Start the terminal with the options `servo run` has:
  `servo -r [<session>]`, `-p <text>`, `-m <model>`, `--effort <level>`,
  `--worktree[=<name>]`, `--no-worktree`, `--base <ref>`, `--fork`,
  `--agent <name>`, `--attach <path>`, `--name <title>`, `--read-only`,
  `--simple`, and `--cwd <dir>`. Open a session with a line already sent with
  `servo -p "fix the failing test"`, or with files at the start of the prompt
  with `servo --attach shot.png`. A first line can be a slash command, a `!`
  command, or a skill, as if you had typed it.
- Resume by words from a title from the command line: `servo -r "login test"`
  opens the matching session, and words that match several list them and exit
  `2`. Every command that takes a session id accepts the start of one.
- Run any command in another folder with `--cwd <dir>`, as in
  `servo --cwd ../api -r` or `servo run --cwd ../api "run the tests"`. A session
  whose folder no longer exists names the path and hints how to move it.
- Start without your setup with `--simple`: skills, hooks, MCP servers,
  instruction files, agents, and every other plugin Servo can do without are
  off, while core, the terminal, secrets, sandbox, budgeting, compaction,
  context, and model providers stay. Nothing is saved, so the next start is back
  to normal.
- Keep a session or a run from writing to the project with `--read-only`. A
  resumed session stays read-only, and an agent or nested run started from a
  read-only session is read-only too. Where the sandbox cannot enforce it, Servo
  warns. In a read-only session, `mcp-<server>` marks each tool it cannot call
  with `[refused]`.
- Branch a new worktree from another commit with `--base <ref>`, and work in
  this directory despite `worktree.auto` with `--no-worktree`.
- Complete commands in your shell with `servo completions zsh|bash|fish`. The
  script asks the installed Servo each time you press Tab, so it completes
  commands, flags and their fixed choices, your sessions and their titles,
  models, effort levels, agents, skills, MCP servers, plugins, worktrees, secret
  names, config keys, trusted projects, and manual pages. It never uses the
  network, opens the keychain, prints a secret's value, or offers anything from
  an untrusted project's config.
- See every setting in force and what set it with `servo config ls --resolved`
  and `servo config get --resolved <key>`. Each row names its source (a file,
  `$VARIABLE`, or `-c`), and a value an untrusted project sets is listed as
  waiting for trust. `--json` adds `source` and `waits_for_trust`. `-c` works
  here too.
- List only the newest sessions with `servo session ls --limit N`, and see the
  whole git checkout you are in: `servo session ls` and resuming without an id
  now cover the repository root and every folder below it, with each worktree
  counted as a checkout of its own.
- Give a stored session another folder with `servo session move <id> <dir>`
  after moving or renaming a project, or to carry a session to a new clone.
  Nothing is moved on disk: the next resume runs in the new folder with its
  config, trust, and sandbox, the model is told the folder changed, and
  instruction files are shown again. What you allowed for the session and its
  restore points do not carry over. Its agents move with it when their folders
  exist under the new one.
- List every project you trust, and whether its files have changed since, with
  `servo trust ls [--json]`, and revoke another project with
  `servo trust revoke [<path>]`.
- Inspect and clean up worktrees without opening a session:
  `servo worktree ls [--json]` and `servo worktree rm <name|path> [--yes]`. `rm`
  shows what would be lost and asks first, deletes the branch only when Git has
  merged it, and refuses the main checkout, a worktree Servo did not create, one
  a session is open in, or a locked one.
- Report usage for the whole project, its worktrees and agents included, with
  `servo usage --here`.
- Add an MCP server from the JSON its documentation gives with
  `servo mcp add-json [<name>] <json|->`, including keys `add` has no flag for.
  Turn a server off without deleting it with `servo mcp disable <name>` and on
  again with `enable` (`mcp.servers.<name>.disabled`). Delete a stored OAuth
  login while keeping the entry with `servo mcp logout <name>` or
  `/mcp logout <name>`.
- An MCP tool call that asks for input through elicitation now prompts you,
  sends your answers, and continues the call, for up to 10 rounds. A call that
  asks for sampling or roots, or asks again after the tenth round, fails naming
  what it asked for.
- Pipe material into `servo run` beside a task, as in
  `git diff | servo run "review this"`, up to 1 MiB. Add `--max-time 30m` to
  stop a run that takes too long (exit code `4`), `--fork` to send the task to a
  copy of a resumed session, `--allow <command>` and `--deny <command>` to add
  one permission entry for the run, and `--trust` to trust the project for the
  run and save nothing.
- Edit the prompt with vim commands by setting `tui.editing_mode` to `"vim"`.
  The prompt, a one-line answer, and an agent's message field get INSERT and
  NORMAL modes, the status row shows which is active, and `Esc` goes from
  INSERT to NORMAL.
- The scrolling keys now work on every screen: pickers, pages, answer boxes,
  the `/agents` list, `/keybinds`, and the transcript behind a question. Pages
  gain `Shift+Up`/`Ctrl+U` and `Shift+Down`/`Ctrl+D` to move half a page. A
  running turn goes on behind `/keybinds` and the other pages.
- The interface draws at once from your own settings while the project is
  checked, and a wait over 200 ms says what it waits for. You can type as soon
  as the prompt appears: a line sent before the session opens, or while a slash
  command runs, waits under `Queued Messages` and goes out in order. A line held
  behind `/new` or `/resume` goes to the session that opens. If the work ahead
  fails, held lines come back to the prompt or your input history instead of
  being sent.
- A picker or question ignores `Enter` for its first half second, and the trust
  question ignores `Up`, `Down`, and `Enter`, so a key meant for the prompt
  cannot answer something you have not seen yet.

### Changed

- **Breaking:** the startup trust question opens with no choice marked. `Up` or
  `Down` marks `Trust` or `Decline`, `Enter` takes the marked choice, and `Esc`
  or `Ctrl+C` declines at once. Letters and `Space` are text now, so a sentence
  cannot trust a project.
- **Breaking:** plugins and applications built against `servo-agent-sdk` 0.12
  need to depend on 0.13 and be rebuilt to work with this release.
- An unapproved project MCP server no longer registers an `mcp-<name>` command
  at all. `servo mcp login` and `servo mcp tools` on it name
  `servo mcp approve <name>`.
- Text an MCP server sends, including names, descriptions, results, and errors,
  is escaped before it prints: control characters other than newline and tab,
  and bidirectional formatting characters, show as `\u{...}`.
- `servo run -r` takes a session id after a space as well as after `=`. A single
  word that looks like an id exits `2` instead of being sent to the latest
  session as a task; pipe it in or write the task in full.
- `-c` works with `servo config --resolved`, and is refused for `servo mcp add`,
  `add-json`, `rm`, `enable`, and `disable`, which read and write only the file.
- An agent's worktree is kept, and the answer says why, when its changes cannot
  be committed, it is no longer on its branch, it is in the middle of a merge or
  a rebase, it holds a repository of its own, or it cannot be removed. Starting
  a worktree agent is refused when the `worktree` plugin is disabled.

### Fixed

- A request whose endpoint asks for a wait longer than the remaining attempts
  can cover, as a subscription that has used up its monthly allowance does, now
  fails at once with the wait named instead of retrying.
- While a request waits to retry, the line above the prompt counts down to the
  next attempt and gives the endpoint's reason.
- A link in a provider's error message is shortened to the site, since the rest
  can name your account, and configured secrets are removed from what is shown.
- Errors and hints no longer cite internal spec references or mention planned
  work.

## [0.12.0] - 2026-12-24

### Added

- Hand work to agents. Each has one task and a conversation of its own, and its
  answer comes back to your session. Ask for them in your prompt, or start one
  with `/agents start <task>`. Up to eight work at once
  (`agents.max_running`), and agents can start agents of their own, two levels
  deep (`agents.max_depth`).
- Watch agents with `/agents`: see each one's state and cost, open its
  conversation, send it a message, or stop it. A count above the prompt shows
  how many agents and background jobs are at work.
- Give an agent a git worktree of its own with `--worktree`. It starts from what
  you have now, uncommitted files included, and its answer names the branch and
  the command that applies its changes. `--read-only` takes away write access to
  the project. Only the macOS sandbox can enforce that, so elsewhere a read-only
  agent is refused unless you set `agents.allow_unenforced_read_only`.
- Save an agent as a Markdown file in `~/.servo/agents/` or a project's
  `.servo/agents/`, with its own instructions, model, skills, commands, and
  limits. Servo also finds agents written for Claude Code, Gemini, OpenCode, and
  Copilot. `servo run --agent <name>` runs one from a script.
- Choose which commands run, ask first, or are refused with
  `permissions.commands`, such as `"git push": "ask"`. An entry also matches
  inside a longer line, such as `cd api && git push`. You can answer no, once,
  for this session, or always. With no entries set, every command runs as
  before.
- Protect files with `permissions.files`. Servo checks the paths written in a
  command before it runs, and the macOS sandbox blocks the same files while it
  runs, so a script is stopped too.
- Be asked about every command that does more than read with the `manual`
  permission mode. Set it with `permissions.mode`, `--permissions manual`,
  `/permissions manual`, or `Ctrl+P`. `/permissions` lists the mode, entries, and
  answers, and `/permissions forget` takes an answer back.
- A project's `.servo.json` can add `ask` and `deny` entries and choose `manual`,
  but it cannot loosen your permissions.
- In `servo run`, a command that needs permission is refused and listed at the
  end. `--on-ask fail` ends the run at the first one with exit code `5`. A
  `permission_request` hook in your user config can answer instead.
- Cap what one `servo run` and its agents spend with `--max-requests`,
  `--max-tokens`, and `--max-cost`. A run that reaches a limit exits `4`.
- Get the answer of `servo run` as JSON that fits a JSON Schema with
  `--output-schema <file>`. Exit code `6` means no fitting answer was given. The
  model must be known to support structured output.
- Run without keeping the session with `servo run --no-session`.
- See your permission mode and entries in `servo doctor`.

### Changed

- **Breaking:** session logs use a new format. This release still opens older
  sessions, but 0.11.3 and earlier cannot read sessions it writes.
- **Breaking:** trust now covers agent definition files, so a project that has
  any, such as in `.claude/agents/`, must be trusted again.
- **Breaking:** the model loads a skill with `skill <name>` instead of
  `skill load <name>`, and its `skill ls` is gone. Update instructions that name
  the old commands. `servo skill ls` and `servo skill load <name>` still work.
- Plugins and applications built against `servo-agent-sdk` 0.11 need to depend on
  0.12 and be rebuilt to work with this release.
- Request, token, and cost budgets now cover the sessions a session starts, and
  compaction requests count toward a running session's budget at once.
- Context files such as `AGENTS.md` are shown up to 3500 tokens or 200 lines by
  default (was 1500 tokens or 300 lines). A longer file is cut after a whole
  line, and the note says how many lines were shown.
- The system prompt size warning starts at 10,000 tokens by default (was 4,000).
- Quitting asks first while a turn, a command, an agent, or a background job is
  still running.
- `/jobs` lists agents too, with a new Kind column. `--only agents` or
  `--only commands` shows one kind.
- While an approval question is up, `PageUp` and `PageDown` scroll its command
  when it does not fit the box.

### Fixed

- Compaction summaries no longer miss how a long command ended, such as a failed
  test run. The summarizer now sees the start and the end of long output, and
  the reply that ended the work.
- `context`, `/inspect`, and the size reported after a compaction count the
  reasoning sent back to the model, so sizes are larger for models that use it.
- `servo secret set` refuses names under `mcp/`, which are reserved for MCP
  logins, so it can no longer overwrite one.

## [0.11.3] - 2026-12-24

### Added

- Choose what `/compact` summarizes. `/compact messages` summarizes only the
  work between your messages, and `/compact full` folds everything before the
  last turn into one summary. The new `compaction.strategy` setting picks what a
  plain `/compact` does.
- Turn automatic compaction on or off with `/compact auto [on|off]`, for the
  project or, with `-g`, for all your projects.
- Read or search the manual built into Servo with `servo docs`, offline and for
  the version you run. The agent can read it too.
- Check `config.json` and `.servo.json` in your editor against the JSON Schema
  at `https://getservo.dev/config.json`. Servo adds `$schema` to config files it
  creates.
- A command you type with `!` is no longer refused the `servo` commands reserved
  for you. `!servo secret get` pipes a stored secret into another program while
  your screen, the model, and the session log see `[redacted]`. The sandbox
  still applies, so on macOS Servo first asks to run that line without it.
- Name the current session with `servo session rename --current`, from a `!`
  command or a command the model runs.
- Turn automatic worktrees on or off with `/worktree auto [on|off]`, and remove
  the worktree you are in with `/worktree rm`.
- Complete the arguments of slash commands such as `/resume` and `/help`, and
  open a session with `/resume` by words from its title.
- See `mermaid` diagrams drawn, `diff` blocks coloured, footnotes rendered, and
  links made clickable in the transcript. The mouse wheel now scrolls boxes and
  pages.
- Show a slash command's help with `--help` or `-h` right after its name,
  without running it.
- List every tool of an MCP server with `mcp-<server> --all`. A `--grep` that
  matches nothing now suggests close names.

### Changed

- **Breaking:** new worktree branches are named `<prefix>/<name>`, such as
  `agents/fix-login`, instead of `servo/<name>`, and `worktree.default_prefix`
  now applies to names you choose too. Update anything that matches `servo/*`.
- **Breaking:** plugins and applications built against `servo-agent-sdk` 0.11.2
  need source updates for 0.11.3.
- **Breaking:** installing 0.11.0, 0.11.1, or 0.11.2 with `cargo install` now
  needs `--locked`. Without it, the build fails against the 0.11.3 libraries.
- Compaction now keeps your messages and the model's answers, and summarizes the
  work between them. It folds in older messages only when that would not free
  enough. It shows a progress line and reports the context size before and
  after.
- Compaction asks the `summarizer` model directly instead of starting a child
  session. `servo usage` counts those requests at once, but a running session's
  budget counts them only after a resume or `/reload`.
- Automatic compaction starts at 90% of the context window by default (was 80%),
  and the model is warned from 85% (was 90%).
- A linked worktree of a trusted project is trusted, and has its MCP server
  approvals, while its `.servo.json` and `SKILL.md` files match the main
  checkout's. An approved server that runs a script from the repository runs the
  worktree branch's copy of it.
- `/worktree rm` and `/undo` ask you to confirm from a list that starts on
  **Keep**. After you confirm, `/worktree rm` can remove a worktree with
  uncommitted changes, which deletes them.
- `/resume` lists sessions from the whole repository, worktrees included, and
  `/new` starts in the directory your session works in.
- The transcript shows `!` lines as your own turns, colours command names,
  counts MCP calls in the condensed view, and mutes short command answers.
- `/reload` answers with one line, and warns only when commands are confined
  differently, a setting is ignored, or your reasoning effort was cleared.
- The system prompt no longer states the date or the shell, so resuming on a
  later day keeps the provider's prompt cache.
- `/system-prompt` and `servo session inspect --system-prompt` mark where the
  prompt starts and ends and name what each block comes from. The `--json`
  report gains `sections`.

### Fixed

- On macOS, a session in a worktree at the default `worktree.root` can write its
  files again. The sandbox had denied every write there since 0.11.0.
- On macOS, a failed command no longer asks to leave the sandbox only because
  the shell was refused `/dev/tty`.
- A message sent while a turn runs has its attached files checked when you send
  it, so a refused file no longer loses the message.

### Security

- On macOS, a sandboxed command can no longer read the arguments or environment
  of processes it did not start, including Servo's provider keys. `lsof` now
  lists only the command's own processes, and `launchctl print` is refused.
- On macOS, a command can no longer move or clone a protected or `read_deny`
  path to a place where it can be read.
- With the macOS sandbox, Servo refuses to resume or reload a session whose
  directory, or a folder above it, was replaced by a symbolic link.

## [0.11.2] - 2026-12-23

### Fixed

- Changing the user config with `servo config set`, `servo config unset`,
  `/config set`, or `/config unset` now refuses an edit whose result the config
  parser cannot read, such as a number out of range like `1e999`, and leaves the
  file as it was. Before, the edit could write a file Servo then failed to load.
- A sent turn that has not started yet no longer freezes the terminal. While the
  turn waits, for example for a locked OS keychain to be unlocked, the surface
  keeps drawing and answering keys, shows the wait, and lets Ctrl+C stop the turn
  before the model is asked. A turn that cannot start is now reported above the
  prompt.

## [0.11.1] - 2026-12-23

### Fixed

- Startup in a repository with linked worktrees inside it, such as
  `.claude/worktrees/`, is no longer slowed or stopped by the project trust
  check, and changes inside those worktrees no longer end the parent project's
  trust. This covers registered worktrees under a `worktrees` or `.worktrees`
  directory. A project that had `.servo.json` or `SKILL.md` files in them asks
  for trust once more.

### Security

- Project trust now covers `.servo.json` and `SKILL.md` files spelled with
  different letter case, such as `skill.md`, on filesystems that ignore case.
  Servo loaded these files without their contents being part of the grant. A
  project that has one asks for trust again.

## [0.11.0] - 2026-12-23

### Added

- Run your own program or HTTP endpoint at session events with hooks. List
  handlers under `hooks.handlers` in your user config or a trusted project's
  `.servo.json`, each with an `event`, a `type` (`command` or `http`), an
  optional `matcher` regular expression, and an optional `timeout_s` (1 to 600
  seconds, default 30). The 18 events are `session_start`, `session_end`,
  `user_message`, `turn_end`, `interrupt`, `headless`, `instructions_loaded`,
  `tool_before`, `tool_after`, `pre_compaction`, `post_compaction`,
  `permission_request`, `worktree_create`, `worktree_remove`,
  `pre_model_switch`, `post_model_switch`, `mcp_elicitation`, and
  `mcp_elicitation_result`. A command handler runs an absolute path without a
  shell and reads the event as JSON on stdin; an HTTP handler POSTs the same
  JSON to an `https` or loopback URL. Secrets are redacted from the event first,
  and handlers run with your rights, outside the sandbox.
- Hooks can block prompts, tool calls, compaction, worktree creation and
  removal, and model switches, answer a request to rerun a sandbox-refused
  command, and deny an MCP server's question. They cannot rewrite prompts or
  tool calls. A hook that errors does not block the action, one that times out
  is turned off until `/reload`, and `servo plugin disable hooks` or
  `hooks.disabled` turns them all off.
- Answer questions from MCP servers (elicitation). A form asks one question per
  field, and a URL request shows the address with `Accept` and `Decline` without
  opening a browser. Where nobody can answer, such as `servo run` and child
  sessions, the request is declined. Servo never accepts on its own, and the
  session log records field names, not your answers.
- Attach WAV and MP3 audio with `servo run --attach`, and declare `audio` in
  `capabilities.parts`. Audio is refused before the run starts when your
  declared parts leave it out or the model catalog lists no audio input. Secrets
  spoken in a recording are not redacted.
- Describe how your Chat Completions endpoint differs with
  `capabilities.system_role` (`system` or `developer`) and
  `capabilities.reasoning.echo` (`reasoning_content`, `reasoning`,
  `reasoning_details`, or `none`).
- Set request options per model under `models.<id>.request`: `tool_choice`,
  `parallel_tool_calls`, `response_format`, `strict_tools`,
  `max_completion_tokens`, and `seed`. An option the model is known not to
  support fails at startup and names the key. These keys, `system_role`, and
  `reasoning.echo` are user-only.
- See how many tokens the model spent thinking, when the endpoint reports it: on
  the thought line, the title row, and `servo session inspect response`.
- Get a warning when a reply ends in a content filter or an unknown reason, when
  the endpoint serves a different model from the one you asked for, or when its
  backend fingerprint changes while prompt caching is on. A request that was too
  long for the model is now reported by `context usage` and the meter line.
- Read the system prompt with `/system-prompt`, a full-screen page showing the
  prompt as the model reads it with the estimated token size of each
  contribution and tool definition. It works while a turn runs.
- Look through a session's messages with `/inspect`: each message with its role,
  estimated tokens, and commands run, and `Enter` opens its records as the log
  stores them. It is read-only and works while a turn runs.
- Name skills in the middle of a prompt. `/` at the start of a later word
  completes skill names, and sending the line loads every skill it names with
  the whole line as their arguments.
- Get more from `/help`: a new Shortcuts section, help for a single subcommand
  such as `/help jobs list`, and `/help <skill>` for a skill's path, scope, and
  files.
- Tune MCP servers per entry with `start: "eager"` (connect when the session
  begins), `timeout_s` (how long a tool call may run), and `cwd` (a stdio
  server's directory). `mcp-<server> --grep <pattern>` filters tools, and a
  plain listing shows at most 40.
- Cap saved command output with `bash.max_output_bytes` (default 64 MiB). A
  command that goes past it keeps running, but the rest is not saved.

### Changed

- **Breaking:** session logs use a new format. This release still opens older
  sessions, but 0.10.0 and earlier cannot read sessions it writes.
- **Breaking:** `--json` consumers need updates. `warning` is now
  `session.warning`, `model.response` carries ordered `blocks` instead of `text`
  and `tool_calls`, `model.request` replaces `message_ids` with a count and
  hash, and a successful automatic compaction is a `session.notice` event
  instead of a warning.
- **Breaking:** MCP config is stricter. A plain `http://` URL needs `"insecure":
  true` (`--insecure` on `servo mcp add`), user-config stdio servers start in
  the Servo home instead of your project, relative paths resolve from the config
  file that names them, and a tool call over 120 seconds fails unless you raise
  `timeout_s`.
- **Breaking:** with `budgeting.limits.cost` set, a model with no known price
  now stops the turn instead of running uncounted. Set the model's `pricing`
  (`0` is allowed) or remove the limit.
- **Breaking:** `n` above 1, `logprobs`, `top_logprobs`, `modalities`, `audio`,
  or `web_search_options` in a provider's `extra_body` now fail at startup.
  Remove these keys.
- **Breaking:** plugins and applications built against `servo-agent-sdk` 0.10
  need source updates for 0.11.
- Warnings and errors in the terminal are marked `▲ Warning:` or `▲ Error:`,
  each with a `✦ Hint:` line on how to resolve it, and are written as plain
  text.
- The prompt is colored by what you type: slash commands and skills, `@`
  mentions, pasted text, and `!` shell lines each stand out. Themes can set the
  new `key`, `paste`, and `shell` colors.
- The model catalog is fetched in the background, at most once a day, unless
  your config declares everything it would supply. Set `SERVO_MODELS_DEV_URL` to
  an empty string to turn it off.
- Long and idle sessions are lighter: less CPU while idle, faster transcript
  drawing, and much less disk growth after compaction or context edits.

### Removed

- The required `headless` plugin no longer appears in `servo plugin ls`. `servo
  run` works as before.

### Fixed

- `SIGTERM`, `SIGHUP`, and `SIGQUIT` (from `timeout`, CI cancellation, or
  `docker stop`) now stop the turn and its command, close the session, and
  restore the terminal.
- A silent endpoint no longer hangs a turn, and a long reply that keeps
  streaming is no longer cut off at 10 minutes. In-stream errors are retried, a
  stream that ends early is reported as broken, parallel tool calls are no
  longer merged on endpoints that number them poorly, and commands in a reply
  stopped by a content filter or unknown reason are not run.
- A refusal shows the model's text instead of reading as an empty reply, an
  exhausted quota is no longer retried, retries honor `retry-after-ms` and a
  dated `Retry-After`, and reasoning sent in the `reasoning` field is shown.
- Compaction no longer replaces your history with a summary the content filter
  cut off, backs off after a failed summary, and limits what it sends to the
  summarizer. Summary and title requests no longer send a `response_format` from
  `extra_body`.
- Resumed sessions show context usage right away, and context files are no
  longer reattached because of other output or missed around comments and `cd`.
- Huge command output no longer exhausts memory, and a failing subagent no
  longer leaves its turn and processes behind.
- MCP connections recover better: stalled calls time out, an old failure no
  longer drops a new connection, and parallel sessions no longer race to refresh
  one OAuth login.
- `/worktree rm` no longer refuses a worktree only because it holds ignored
  files, `servo config set session.auto_title` is accepted, piping output to
  `head` no longer panics, and a renamed or symlinked `servo` binary runs
  normally.

### Security

- **Breaking:** project trust now covers the contents of `.servo.json` and
  `SKILL.md` files, so a change asks again, and every project must be trusted
  again after upgrading. A project's `extra_body` now needs trust, and a project
  can only lower `bash` limits.
- **Breaking:** each project MCP server also needs `servo mcp approve <name>`
  for its exact definition, and server config can no longer reference secrets
  under `mcp/`.
- **Breaking:** commands inherit only the environment variables in
  `sandbox.env_allow`, on every platform and in every sandbox mode. Add any
  others your tools need, such as `GITHUB_TOKEN` or `AWS_PROFILE`.
- **Breaking:** the macOS sandbox is tighter. Commands cannot write `/tmp` or
  other shared temporary space (use `$TMPDIR`), write `/dev/tty`, or read common
  credential and shell history files (`sandbox.read_deny`), and they reach only
  a few system services. Folders you grant keep Git metadata and `.servo.json`
  protected.
- **Breaking:** `--approve always` and `permissions.approval.headless: "always"`
  approve only writes inside `permissions.approval.roots` and hosts in
  `permissions.approval.hosts`. Both start empty, so set them for automated runs
  that rely on reruns.
- **Breaking:** in `allowlist` network mode, HTTPS tunnels need a rule with a
  port (`github.com:443`), local and private addresses need a rule naming them,
  and tunnels close after 30 minutes.
- Secrets are redacted from live output, saved output files, job logs, and
  provider errors. A failed redaction or budget check now blocks the result or
  stops the turn.
- The approval box shows the whole command and offers an unsandboxed run only
  after you scroll to the end. Hidden text-direction characters and MCP server
  text are neutralized, and commands run by the model can no longer get around
  refused `servo` commands or redirect a nested `servo run` with `SERVO_*`
  variables.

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

- **Breaking:** session event logs that record approvals cannot be opened by
  earlier versions.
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

- **Breaking:** `reasoning_effort` set in a provider's `extra_body` is no longer
  sent, and Servo warns about it at startup. Declare
  `capabilities.reasoning.efforts` and `default_reasoning_effort` instead.
- **Breaking:** `servo session inspect request` can no longer verify requests
  recorded by earlier versions.
- **Breaking:** plugins and applications built against `servo-agent-sdk` 0.3
  need source updates for 0.4.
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

- **Breaking:** on macOS, `sandbox.mode` now defaults to `macos`, so
  model-started commands run under Seatbelt instead of unconfined. Set
  `"sandbox": { "mode": "none" }` in user config to opt out.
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

[Unreleased]: https://github.com/brandonburrus/servo/compare/v0.20.0...HEAD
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
