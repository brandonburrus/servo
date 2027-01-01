---
type: Technical Spec
title: Agent Plugins
description: "Support for Agent Plugins, built: installing plugins made for coding agents, in the format of the Agent Plugins specification, Claude Code's, and GitHub Copilot's, how the owner approves and updates them, and how their skills, MCP servers, hooks, agents, and commands run in Servo."
tags: [spec, tech, plugins, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# Agent Plugins

**Status**: Approved by the owner on 2026-12-26. Built (`S842` to `S847`) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F183`, `F215`) · **Decisions**: [ADR-0103](../adr/0103-packages-in-the-formats-of-other-agents.md)

An **Agent Plugin** is a folder of skills, MCP servers, hooks, agents, and commands that somebody published for a coding agent, in one of the
formats below. It is not a [harness plugin](plugin-system.md), which extends Servo itself. This document calls an Agent Plugin a *package*. Servo
installs one from a git repository or a folder, shows what it would run, and loads the parts it knows. It defines no format of
its own.

## Formats

| Format | Manifest | Parts |
|---|---|---|
| [Agent Plugins specification](https://github.com/agentplugins/agent-plugins-spec) 1.0.0 and 1.1.0 | `plugin.json` in the root, with a `$schema` of that standard | `skills/`, `mcp.json`, `hooks.json` |
| Claude Code | `.claude-plugin/plugin.json`, the plugin's entry in a list, or none | `skills/`, `.mcp.json`, `hooks/hooks.json`, `agents/`, `commands/`, `bin/`, and the paths that the manifest gives for them |
| GitHub Copilot | `.plugin/plugin.json`, a root `plugin.json` without that `$schema`, or `.github/plugin/plugin.json` | `skills/`, `agents/`, `.mcp.json` or `.github/mcp.json`, `hooks.json` or `hooks/hooks.json`, and the paths that the manifest gives for them or for `commands` |

- **The first that is there is read, in this order, and only that one.** A root `plugin.json` of an unknown version of the standard
  is passed over with a warning when the folder has Claude Code's manifest too, and is refused when it has not.
- **A package of the standard can have parts for Copilot** in `com.github.copilot/`. Its `agents/`, `commands/`, and `hooks/hooks.json` load, and its rules,
  language servers, and extensions are named and skipped.
- **A path that Copilot's manifest gives replaces the usual place**, and may leave out the `./`. Claude Code's manifest adds skills to
  those in `skills/`.
- **A folder without a manifest is a package** when it has a `skills`, `agents`, or `commands` folder, an `.mcp.json`, or a `SKILL.md`. It takes the name of its folder or
  repository.
- **A path in a package never leaves it.** A package with a link that leads out, a device or a pipe, or two names that differ only
  in case or in how Unicode writes them, is refused whole.
- **What Servo does not know is named and skipped**, and never stops the rest.

## Installing

| Command | What it does |
|---|---|
| `servo plugin add <source> [<name>] [--yes] [--install-packages]` | Install a package, after the owner approved it |
| `servo plugin update [<name>] [--latest] [--yes] [--install-packages]` | Bring one or every package to the version it may have |
| `servo plugin rm <name> [--yes]` | Remove a package and its settings. Its data folder goes too, after a question when it holds something |
| `servo plugin ls\|enable\|disable` | As for built-in plugins. A package's row has its version, source, and state |

`/plugin add|update|rm` do the same in a session, for the owner only ([the page](surfaces.md#agent-plugins-on-the-page)).

| `<source>` | Installs | Follows updates |
|---|---|---|
| `owner/repo`, or an `https` git address | The default branch of the repository | Yes |
| `<repository>@<branch>` | That branch | Yes |
| `<repository>@<tag>` | The commit the tag names at that moment | No |
| `<repository>@<sha>` | Exactly that commit | No |
| A folder (`./`, `/`, or `~/` in front) | A copy of the folder | Only by `update` by hand |

- **A commit is pinned by its whole SHA**, of 40 or 64 hex digits. A shorter one is never taken for a commit, because another commit
  can be made to match it: a tag or a branch of exactly that name is taken, and without one it is refused. It has to be on a branch or a tag of the repository, because GitHub also serves the commits of forks under the
  address of the original. One that is not is refused.
- **`<name>` picks one plugin from a list.** A repository with a `marketplace.json`, in `.claude-plugin/`, `.agents/plugins/`, `.github/plugin/`, `.plugin/`, or the root,
  the first that is there, can hold many plugins or point to other repositories. Without a name, and with no plugin in the root, the command lists the names and
  exits `2`. With `@`, it is the list that is pinned, and the plugin to the commit it led to then. A SHA in the list's
  entry is held to in any case. The approval and `ls` show both commits.
  An entry with a source other than a path, a git repository, or a folder in one is refused.
- **Git does the fetching**, with the owner's own credentials, so a private repository works. No install script runs. The
  repository is not trusted while it is read:
  - It is fetched bare, over `https` alone (`GIT_ALLOW_PROTOCOL`). Where the owner's git settings (`url.<base>.insteadOf`) turn the
    address into one of another protocol, such as `ssh`, Servo holds git to the address as written. A rewrite to another `https`
    address is followed, because it can be a mirror or hold a login. A private repository needs an `https` login in git. The
    `GIT_*` variables of the environment are cleared, hooks and `fsmonitor` are off, and nothing is asked on the terminal.
  - Files are written from the commit's tree and never checked out, so no filter or attribute of the repository or the owner
    runs. Submodules and LFS files are not fetched, and the approval says when there are any.
  - Addresses, refs, and folders are checked and passed after `--`, those of a list too. An address with a user name or a token in
    it is refused, because it would be stored. A name that is both a branch and a tag is the tag.
- **A package is the owner's, never a project's.** Nothing in a repository can have Servo install or enable one.
- **Its name is the manifest's**: 1 to 64 lower-case letters, digits, dots, and hyphens, starting and ending with a letter or digit.
  One that is taken by a package or a built-in plugin is refused.
- Without a terminal, and without `--yes`, `add` and `update` change nothing and exit `2`. All three are refused under `SERVO_BASH`.

**In a session it is there at once.** `/plugin add` ends with the reload that every change made in a session gets. While a turn runs
the reload waits for its end, and the answer says so. The model is told [what is new](agent-loop.md#a-prompt-that-changes) before the next message.

**npm and Bun packages are fetched only after a question of their own.** A package whose `package.json` has `dependencies`, and that came
without a `node_modules`, needs them. Its programs would otherwise fail or fetch code at each start.

- **`--yes` does not answer it, `--install-packages` does.** Without a yes the package is installed without them, and `ls` says so.
- **Only what a lockfile pins is offered**: `bun.lock`, `npm-shrinkwrap.json`, or `package-lock.json`, where every entry comes from a registry
  at an exact version with a checksum. Otherwise the approval says why they cannot be installed.
- **None of their code runs.** `npm ci` or `bun install --frozen-lockfile` runs with `--ignore-scripts`, a cleared environment, and a
  minute at most, in a folder with the list and the lockfile alone, so an `.npmrc` of the package has no say.
- When it fails, nothing is installed.

**An install that was cut off leaves nothing for long.** Each one works in a private folder beside the packages and holds a lock in it. The
next install, update, or removal deletes those that nobody holds, and those without a lock after a day.

## Approval

Servo writes the files to a private folder first and reads them there. Then the owner sees, and says yes to:

- the source, the commit, and its date as the repository gives it;
- every program the package runs, with its arguments: its MCP servers and hooks. A remote server is shown by its address. The programs in
  its `bin/` are named;
- every variable the package names. One that the environment has is given to the package only after a question of its own;
- the names of its skills, agents, and commands;
- what Servo skips, and why, with a hook that can never fire here first.

A line warns of a program that fetches code when it starts, such as `npx name@latest`: approving it does not fix what it runs.

**Only the parts that were shown load.** The record keeps each one with a SHA-256 of how it is run. A newer Servo that knows more kinds of parts, or reads
one another way, does not run what the owner never saw: the part is left out with a warning that says to add the package again.

**What was shown is what is installed.** The copy that was read is moved into place, and Servo keeps a SHA-256 over the path, the
kind, the executable bit, and the content of each file and the target of each link. It checks it when a session starts or reloads,
before anything of the package loads. What programs leave behind in a `node_modules` or `__pycache__` that the package did not come
with is not counted. If anything else differs the package is off, with a warning. `servo plugin update <name>` then shows the
difference and puts the recorded commit back, for a pinned package too. It never approves the changed files.

The `macos` sandbox lets commands read the packages and not write them. Without a sandbox the check notices an accident, and not
somebody who means it: such a command runs with the owner's rights, and could rewrite the record as well.

## A plugin for Servo itself

A package whose `package.json` has `servo` holds [a program beside each session](plugin-system.md#plugins-that-are-programs)
([ADR-0185](../adr/0185-a-plugin-says-what-it-adds-before-it-runs.md)). It can hold skills and the other parts too. Without a manifest of
its own, the package is called, described, and versioned as its `package.json` says.

- **`servo.adds`** names its `tools`, `commands`, `canvases` (by title), `hooks`, and its `prompt`. Without it, this part is not installed.
  `servo plugin check --write` writes it.
- **`servo.uses`** names what it asks of sessions: `turns`, `conversation`, `agents`, `shell`, `servo` (the session's commands on its lines),
  and `context` (change what the model reads).
- **The approval** shows the command line, that nothing holds the program back, what it can do in sessions, and all that it adds with the
  text for the model in full. All of it is one part of the record, so a version that differs in any of it waits for the owner.
- **Servo holds it to that.** A program that adds something else does not start, and a call that `uses` does not name is refused. This keeps
  the approval true. It is no sandbox, as the program has the rights of the owner.
- **Variables** in `servo.env` are asked about one by one. What the owner gave comes from the environment or a stored secret, is given to this
  program alone, and is redacted from everything that the model and the log get.
- **It starts from the approved copy**, and Servo's SDK is beside the copies and not in them. One that cannot start is left out of the session with a warning.
- **A folder named with `--plugin`** takes the place of an installed plugin of the same name, for whoever works on it.
- **Names.** Its id is its name with `_` for `-`. One that a built-in plugin has is refused.

## Updates

```jsonc
"packages": {                    // user config only
  "auto_update": true,           // default false
  "min_age_days": 7,             // default 7; 0 takes the newest
  "overrides": {
    "superpowers": {
      "auto_update": false,
      "min_age_days": 14,
      "disabled": true,          // what `servo plugin disable` writes
      "env": {                     // what its programs may have
        "GITHUB_TOKEN": { "secret": "github-pat" },
        "AWS_PROFILE": { "env": "AWS_PROFILE" },
        "PORT": "27182"
      }
    }
  }
}
```

- **Nothing updates by itself unless the owner turned it on.**
- **A version is the files, and what a list says of the package.** A commit that changes neither is no other version, and one that brings
  back what is installed takes back what came between.
- **A version has to have been seen for `min_age_days` first.** The age counts from when Servo first saw the commit at the head of
  what the package follows, because a date in a commit is whatever its author wrote. Without automatic updates Servo looks only
  when `update` runs, so the first look may have nothing old enough. The answer then says from when there is.
- **The newest commit that is old enough is taken**, if the head still contains it. One that was removed is never installed.
- **A pinned package never gets another version.** `add` it again with another tag or commit.
- **`update` keeps to the age too.** `--latest` takes the head. It always shows what changed and asks, or takes `--yes`.
- **Automatic updates look once in 24 hours**, when a terminal starts, in the background. They never run in `servo run`, in a
  session host, or for the agent. A check that fails says nothing. `servo plugin ls` shows the day of the last one,
  and an update that waits.
- **Some updates wait for the owner**: any that adds or changes a program, its arguments, a server's address, a hook, or a variable,
  and any where a list now leads to another repository or folder, or the format or the name is another. The age then counts anew.
  The terminal says so in one line, at most once a day. Everything else, a changed script included, installs by itself.
- **A running session keeps its version until it reloads**, and its agents have the same one. A resume takes the current one. Each
  version has its own folder. The process of a session holds a shared lock for each it loaded, never for one whose
  files are not the approved ones, and a folder that nobody holds is removed at the next update.

## Names

| Part | Name |
|---|---|
| Skill | `<package>:<skill>`, for `skill` and as a slash command |
| Agent | `<package>:<agent>`, for `agent start --agent` and `@` |
| Command | `/<package>:<command>` |
| MCP server | The command `mcp-<package>-<server>`, or `mcp-<package>` when both have the same name |

- A package's name is always there, so installing one never renames or hides anything else, and texts that name
  `superpowers:brainstorming` are right here too.
- **This needs longer names than Servo takes today.** Slash commands, skills, and agents of packages take a colon with up to 64
  characters on each side, and either side may start with a digit. A command in a subfolder has the names of the folders between, as in `demo:db:migrate`. A command `mcp-` of a package may have 64 in all. Dots, capitals, and
  underscores of a server's name become lower case and hyphens there.
- **Two parts that meet never stop a start.** A skill goes before a command of its package, the owner's own MCP server before a package's,
  and otherwise the package that was installed first. The other part is skipped with a warning.
- **A name without a package is looked up in the package first** where a package's own agent lists its `skills`.

## How each part runs

**Skills** are as the owner's own. One without a `name` takes that of its folder. `${CLAUDE_PLUGIN_ROOT}` and `${CLAUDE_SKILL_DIR}` are filled in where Servo
prints a skill, an agent's text, or a command. The data folder is for programs on the host: it may hold a login, so commands in the
sandbox can neither read nor write it. A skill that names `${CLAUDE_PLUGIN_DATA}` is named at approval.

**MCP servers** run on the host, outside the sandbox. They start in the package's folder, in every format. Claude Code starts its own in
the project, but then `npx` and Python take code from there, and opening a repository would run it. A server finds the project in
`CLAUDE_PROJECT_DIR` or the [roots](mcp.md) that Servo advertises. One that needs to be started in it does not work. `streamable-http` is `http` here.

**Agents** load as [files written for other tools](subagents.md) do. Their `tools` list is ignored, which the approval says, because a
reviewer that must not write would otherwise seem to be held to it. One for Copilot is called what its file is, because the name in it is
for display. Its `model` is ignored, because it is a name of Copilot's such as `GPT-5`, and so are the `mcp-servers` and `hooks` of a single agent.

**Commands** are prompts that only the owner can send, with a slash. They exist here for packages alone: Servo has no folder for them,
because a skill does the same.

- `$ARGUMENTS`, `$ARGUMENTS[N]`, and `$1` to `$9` are replaced by what was typed. `$ARGUMENTS[0]` is the first word. So is `$1`, unless the text has `$0`
  too, which then is the first: both ways of counting are in use. One that nothing was typed for stays as it is, and `\$1` is never replaced. When the text has none of them, the arguments follow it, as for a skill.
- A command that Claude Code would run while it reads the text (`` !`git status` ``) is not run. The text tells the model to run it, so that it goes
  through `bash`, the sandbox, and the owner's permissions.
- `description` and `argument-hint` are shown in `/help`. `allowed-tools` and `model` are ignored.

**Programs in `bin/`** are on the `PATH` of the session's `bash`, after everything else on it, so a package adds a name and never takes one over. They run
in the sandbox as any command does.

**Hooks** become [configured handlers](plugin-system.md#hooks) after the owner's own, in the order the packages were installed.

| Servo | Agent Plugins | Claude Code | GitHub Copilot |
|---|---|---|---|
| `session_start` | `SessionStart`, for a new session of the owner's only | `SessionStart`; the matcher sees `startup` or `resume`, and a reload does not fire it | `sessionStart`; no matcher |
| `user_message` | `UserPromptSubmit` | `UserPromptSubmit`, whose plain output is context too, as at `SessionStart` | `userPromptSubmitted` |
| `tool_before` | `PreToolUse`: `bash`, with the profile `shell` | `PreToolUse`: `Bash`, with `command` and `description` | `preToolUse`: `bash`, with `command` and `description` |
| `tool_after` | `PostToolUse` | `PostToolUse` when the command worked, else `PostToolUseFailure` | `postToolUse` when the command worked, else `postToolUseFailure` |
| `pre_turn_end` | `Stop` | `Stop` | `agentStop` |

- **Each handler gets the input of its own format, and its answer is read by the rules of its format.** Exit code 2 blocks for Claude Code
  and is a failure for the standard. A Claude Code command line runs through `bash -c`, and one with `args`, or of the standard, directly.
  In a line for `bash`, `CLAUDE_PROJECT_DIR` is left to the shell, because anybody can choose the name of a folder.
- **`if: "Bash(git push *)"`** is matched against each command of the line, without the variables set in front of it. It is a filter and no
  guard: where it cannot tell what would run, as with a `$`, the hook is asked.
- **`async` hooks run beside the session**, and their answer counts for nothing.
- **The first refusal ends it.** The hooks after it are not asked, where Claude Code would ask all of them.
- **A hook of a package can refuse and never approve.** `allow` counts as no answer. A request to ask the owner, or to change the
  command, refuses the call, and the reason says what the hook wanted: running it unchanged would drop a guard without a word.
- **Where it runs.** A hook of the standard runs in the package's folder. One of Claude Code's runs in the session's folder when the
  project is trusted, else in the package's.
- **Agents have them too**, but for `session_start`, `user_message`, and `pre_turn_end`, which are for the owner's session.
- **A failing hook lets things go on**, as the owner's own does, but for one of Copilot's before a command. `onFailure: "block"` is not followed, and the approval says so.
- **A matcher that can only match tools that Servo lacks**, such as `Edit|Write`, is named at approval as a hook that never fires.
- **Copilot's hooks** follow [its reference](https://docs.github.com/en/copilot/reference/hooks-reference), with these choices:
  - An event may also have Claude Code's name for it. Its hook is then told in `snake_case` and about `Bash`, and its matcher is
    compared with either name. A matcher has to fit all of the name. A file may group hooks below a matcher, as Claude Code's do.
  - **Before a command, a hook that fails or cannot start refuses it**, whatever its answer says. One that takes too long lets it go on.
    At other events a failure lets things go on.
  - Of the lines for a shell, `osx` or `linux` goes first, then `bash`, then `command`. `exec` runs directly.
  - It runs in the package's folder, or in the one below it that `cwd` names. Copilot's reference has the root of the repository, but
    published plugins name their scripts from their own folder, and a project could put a program where the hook looks for its own.
  - What `env` sets is shown at approval. A hook is skipped when that needs a variable that is not a folder of the package.
  - Lines of its output that only report progress are left out. An answer that would change a command's output is a failure, which
    the owner sees.
- Other events, and the handler types `http`, `prompt`, `agent`, and `mcp_tool`, are skipped. So is a hook for PowerShell, or with `${user_config.…}`. There is no `transcript_path`.

## Environment and secrets

- **A program of a package starts with a cleared environment.** It gets the variables that [hook handlers](plugin-system.md#hooks) get, the folders of
  the package, and what `packages.overrides.<package>.env` grants. The folders are `PLUGIN_ROOT` and `PLUGIN_DATA`, and for Claude Code's format
  the same with `CLAUDE_` in front and `CLAUDE_PROJECT_DIR`. Copilot's has all of these, and the folders with `COPILOT_` in front. The owner's environment may hold keys that are none of its business.
- **The owner's side wins**, for a hook and for a server alike. A variable that the package sets in `env` is replaced by the folder
  variable or the grant of the same name.
- **A grant is a value, a secret (`{ "secret": "<name>" }`), or a variable of the environment (`{ "env": "<name>" }`).** The approval offers to write the last
  kind for each variable that the package names and the environment has. `--yes` grants none, and `ls` names what is missing. A package
  chooses the names it asks for, so nothing is given because of its name alone.
- `${NAME}` and `${NAME:-default}` in the MCP servers of Claude Code's and Copilot's format are filled from the grants, else from the default. A server
  with one that has no value does not start, and says which. The names in these are what the package names. A hook's script can read a
  variable without saying so, and the owner then grants it by hand.
- A package that needs `userConfig` loads without the parts that use it.

## Storage

```text
~/.servo/
  packages/packages.json        # source, commits, digest, approval, and the versions seen since: commit and when
  packages/<name>/<digest>/     # the installed copy of one version
  packages-data/<name>/         # PLUGIN_DATA, kept over updates; protected like `sessions`
  locks/                        # the lock of the record, and one for each version
```

## Where it lives

Core fetches, checks, and records packages, beside the trust store and the administration of plugins. At a start it hands the parts
of the approved ones to the plugins through an extension of `HostContext`, as config layers are. The `skills`, `mcp`, `agents`, and
`hooks` plugins each load their kind as they load the owner's, and `skills` has the commands too. A disabled plugin loads none.
So no plugin depends on another, and none runs a package by itself.

`servo plugin` and `/plugin` share the functions of core. `/plugin` reaches them through `PluginAdmin::packages()`, whose `PackageAdmin` has two
steps for `add` and `update`: one that fetches and answers what there is to approve, and one that installs exactly that. `disable` writes the
package's override. In a session whose terminal is a client, the session's process fetches, and the terminal shows and answers.
Only the owner has a `PackageAdmin`: a command that the model runs gets none.

## What this does not protect from

- **A bad first install.** Servo has no history of a new package. The approval and a pinned commit are what there is.
- **A bad version that was fixed later and not removed.** It gets old enough before its fix does. The delay gives the owner time to hear
  of it, and `min_age_days` can be longer for one package.
- **A changed script behind an approved hook or server**, with automatic updates on. Only the delay stands before it.
- **A program that fetches its own code**, and anything a package's program does: it runs with the owner's rights.

## Testing

End-to-end tests cover each row, with repositories made in the test and no network.

| Area | Cases |
|---|---|
| Sources | Each kind; a short, a wrong, and a missing SHA, and one of a fork; a moved tag; a list with and without a name; an entry that points elsewhere, with a SHA; a private repository without credentials |
| Formats | Each, several at once, none, 1.0.0, 1.1.0, and an unknown version; a path and a link that lead out |
| Hostile repositories | A link out; names that differ in case; a filter, a hook, and a submodule; a ref and an address that look like options; an address with a token; one that the owner's git settings rewrite to `ssh` |
| Names | A skill and a command of one name; two servers whose commands meet; 64 characters |
| Approval | Yes, no, nobody to ask, `--yes`; a file changed after it; a hook that never fires; under `SERVO_BASH` |
| In a session | `add` while idle and in a turn; `rm` of a package whose server runs |
| Updates | Off, on, too young, removed, pinned, `--latest`; one that changes a program; an override; a session open across one |
| Hooks | Each event in each format; `allow`, `ask`, changed input, exit 2, a failure, a program that is not there |
| Commands | Arguments, none, positions; a line that would run a command; a name that does not fit |
| npm and Bun | No, `--yes`, `--install-packages`; no lockfile, one of another tool, an entry from elsewhere; an install that fails or hangs |
| Environment | A variable that was not granted stays out, also with `--yes`; a secret; a missing one; a server started in a repository with its own `node_modules` |

## Out of scope

- A list of Servo's own, search, and signatures.
- Packages of a project. A project's own skills and agents already load from its folders.
- LSP servers, output styles, themes, monitors, workflows, channels, and mods.
- Copilot's extensions, which are programs for its own SDK, and its rules.
