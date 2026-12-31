---
type: Technical Spec
title: Other harnesses
description: "The files of other coding agents: which project files Servo reads beside AGENTS.md, and /import, which copies a person's own setup from six other tools."
tags: [spec, tech, plugins, config, tui]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Other harnesses

**Status**: Built, `/import` with the screens that the owner approved on 2026-12-30 · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F220`, `F216`) · **Builds on**: [ADR-0125](../adr/0125-user-level-context-files.md), [ADR-0127](../adr/0127-project-mcp-json-interoperability.md), [ADR-0171](../adr/0171-trust-opens-files-it-does-not-cover.md)

A person who comes from another harness should lose nothing. Two parts do that, and the line between them is who owns the file:

- **A project's files are read where they are**, because the team goes on using them ([below](#project-files)).
- **A person's own setup is copied once**, when they ask ([`/import`](#import)). Servo doesn't read another tool's home folder at each start, apart from the skills, agents, and commands that it reads there.

"Cursor" here is the tool that has been called Grok Build since 2026-11-30. It still reads `.cursor/`.

## Project files

| File | From | What Servo does with it |
|---|---|---|
| `.claude/CLAUDE.md` | Claude Code | A root file, right after `CLAUDE.md` |
| `CLAUDE.local.md` | Claude Code | A root and nested file, right after `CLAUDE.md` of the same folder. Git usually ignores it, and it is read all the same |
| `AGENTS.override.md` | Codex | Takes the place of `AGENTS.md` in the same folder, root or nested |
| `.claude/rules/**/*.md` | Claude Code | A scoped rule. `paths` in the front matter is what `globs` is to a Cursor rule, and a rule without it always applies |
| `@path` in `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, and `AGENTS.md` | Claude Code, Copilot | [Imported](#imports-in-a-context-file) |
| `.cursor/agents/*.md` | Cursor | One more folder of [agent definitions](subagents.md), after `.copilot` |
| `.claude/commands/**/*.md` | Claude Code | [Commands](#commands) |
| `.cursor/mcp.json` | Cursor | [MCP servers](#mcp-servers) |
| `.worktreeinclude` | Claude Code, Codex | [Ignored files for a new worktree](#ignored-files-in-worktrees) |

The `context_files` plugin reads the first five. Its rules hold for them: nothing outside the workspace, also through a symlink, the limits per file, one copy
of files with the same text, and loading without trust. A file that a `read` rule or the sandbox closes to the model is not shown, and a symlink is followed only to a file that [an import](#imports-in-a-context-file) could
name. A file in a subfolder is attached only when it is the project's own: not one below `node_modules` or `site-packages`, nor one in a folder that git ignores, unless git tracks it. The rest need a trusted project, as project skills and servers do. Agent definitions are part of what trust covers. `.claude/commands` and `.worktreeinclude` are not, so a later change to
either, also from a pull, doesn't ask again ([ADR-0171](../adr/0171-trust-opens-files-it-does-not-cover.md)). The trust question names both files, and says of a `.worktreeinclude` what it does. An edit to either by the model is never a [plain edit](permissions.md).

- **`context_files.files` gets the new names in its default list.** A config that sets the list replaces all of it, as today. `AGENTS.override.md` is not in the list: it
  counts wherever `AGENTS.md` does.
- **`context_files.claude_rules`** has `enabled` and `directories`, as `rule_files` has, with `.claude/rules` as its default.
- **Reflection** counts these files as context files that the project uses ([reflection](reflection.md#which-context-files-the-project-uses)).

### Imports in a context file

A line can name another file, as in `See @docs/style.md for naming.` The name stays in the text, and the file follows it as a file of its own, under its path.

- A path is relative to the file that names it. An `@` in a code span, in a code block, or inside a word, such as an email address, is text.
- An imported file can import others, up to four files deep. A file that is already shown is not shown again, which also ends a circle.
- **Only a text file inside the workspace.** One that is outside, missing, or that a `read` rule of the [permissions](permissions.md) denies is not read. Neither is one
  that git ignores, one in `.git`, or one that the sandbox keeps from commands: `@.env` and `@.git/config` would otherwise put a secret in the prompt of a project that nobody has trusted. Outside a git
  repository, no file whose name or folder starts with a dot is imported.
- Of the names in one file, the first 100 are looked up.
- Each has the limits of a context file. All imports of one file together have four times the limit, and the rest are named.
- One that was not read is named to the model:

```text
[CLAUDE.md names @~/style.md, which is outside this project and was not read]
```

The owner's own files in the Servo home import nothing. The rest uses the headings that context files have today.

### Commands

A file in `.claude/commands` is a slash command that only the owner can send, as a command of an [Agent Plugin](agent-plugins.md) is: the same arguments, the
same ignored fields, and no command run while the text is read. A folder is a part of the name, as there: `db/migrate.md` is `/db:migrate`. A skill or a built-in command with the same name
wins, and `servo skill ls` names the one that lost. `~/.claude/commands` is read too, as `~/.claude/skills` is.

Servo has no folder of its own for commands. A new one is better written as a skill.

### MCP servers

`.cursor/mcp.json` has the shape of `.mcp.json`, and goes through the same reader, the same project trust, and the same approval of each server. `${env:NAME}` means
`${NAME}`, `${workspaceFolder}` the project root, and `${userHome}` the home directory. It is the lowest source of all, so a server in `.mcp.json` with the same name wins.

### Ignored files in worktrees

`.worktreeinclude` in the root of the main checkout lists patterns in the format of `.gitignore`. When Servo makes a worktree, for a session, a fork, or an agent, it copies
the files that match **and** that git ignores. A tracked file is never copied this way, because the checkout has it.

- Only in a trusted project. The file decides that secrets such as `.env` get a second copy, so the trust question names it.
- Regular files inside the checkout. No symlink is followed or copied, in the checkout or on the way to the new place, and a file that already exists in the worktree stays.
- Not a file that a `read` rule or the sandbox closes to the model. The rule could name the original by its full path, and would miss the copy.
- A fork's model is told today that ignored files were not copied. The text then names the ones that were, up to ten, or the folders they are in.
- The copy shares its blocks with the original where the file system can, so a large `node_modules` is quick on a Mac. At most 50,000 files and 2 GB, and a line says when that ends it.
- Nothing is copied back. [Cleanup](fork-worktrees.md) keeps a worktree that holds an ignored file, so a copied one counts there only when it is no longer the same as when it was copied: its size and the time of its last change, which the worktree's git directory keeps. That holds in a folder that is ignored as a whole too, where no other file counts. When the record of the copies cannot be read, the worktree stays, and when it cannot be written, nothing is copied.
- A failure is a warning, and the worktree is used without the file.

## `/import`

Code: [`cli/src/imports.rs`](../../cli/src/imports.rs) reads and writes, [`plugins/tui/src/importing.rs`](../../plugins/tui/src/importing.rs) shows, and `ImportAdmin` in the SDK is between them.

```
/import [claude|codex|cursor|copilot|opencode|pi]
servo import [claude|codex|cursor|copilot|opencode|pi] [--dry-run] [--yes]
```

It shows what it found, and copies what the owner leaves ticked into Servo's own files. Without a name it looks for all six. In a terminal the command opens
the same screen. `--dry-run` prints the list. `--yes` takes what is ticked by default, for a script. Both are refused from a `bash` call.

The owner approved the screens of the [mock](https://claude.ai/artifact/MBMRvSo7UbddHbSbo45PC4) on 2026-12-30 and asked for Copilot, OpenCode, and Pi as well.

### What is copied

| Kind | Claude Code | Codex | Cursor | Goes to | Ticked |
|---|---|---|---|---|---|
| Instructions | `~/.claude/CLAUDE.md`, and rules in `~/.claude/rules` without `paths` | `~/.codex/AGENTS.md` | Not possible: they are in the app's own database | The end of `~/.servo/AGENTS.md` | Yes |
| MCP servers | `mcpServers` in `~/.claude.json`, those of all projects | `[mcp_servers]` in `~/.codex/config.toml` | `~/.cursor/mcp.json` | `mcp.servers` in the config | Yes |
| Commands denied or asked about | `permissions` in `~/.claude/settings.json` | `prefix_rule` | Not yet | `permissions` in the config | Yes |
| Commands allowed | The same | The same | Not yet | The same | **No** |
| Skills and agents | They work already, and the screen says so | Skills do, and agents in TOML are listed as not copied | They work already | Nowhere | |

| Kind | GitHub Copilot | OpenCode | Pi |
|---|---|---|---|
| Instructions | `~/.copilot/copilot-instructions.md`, and files in `~/.copilot/instructions` without `applyTo` | `~/.config/opencode/AGENTS.md` | `AGENTS.override.md`, or else `AGENTS.md` or `CLAUDE.md`, in `~/.pi/agent` |
| MCP servers | `mcpServers` in `~/.copilot/mcp-config.json` | `mcp.servers` in `~/.config/opencode/opencode.json` or `.jsonc` | `mcpServers` in `~/.pi/agent/mcp.json` |
| Permission rules | None: it keeps approvals for each folder, and the screen says that they are not copied | `permissions` with the action `shell` | None: Pi has no such rules |
| Skills and agents | They work already | Not read from `~/.config/opencode` today, and listed as not copied | Skills in `~/.agents/skills` work already |

- **Variables.** `{env:NAME}` of OpenCode and `$NAME` of Copilot become `${NAME}`. Claude Code's `${NAME:-value}` means the same in Servo and stays. `{file:path}` and a value of Pi that runs a command (`!command`) are not copied, and are listed with the reason.
- **OpenCode's last rule that matches wins**, and in Servo a denied command always is. So a rule is copied only when no later one contradicts it. `git push *` becomes `"git push"`, and a pattern with a `*` or `?` elsewhere is listed as not copied.
- **A server that is switched off** there (`disabled`, `enabled: false`), or of which only some tools are used there, starts unticked.
- **The same thing in two tools is copied once**: instructions with the same text, and servers with the same name and the same address or command. Two servers that share only the name are both listed, and one can be ticked.

Not copied, and named with the reason when they are there: hooks, because each tool gives them other input; the model, because it needs a provider in Servo; themes and keys;
logins; and memories and conversations. Memories can follow once their format is stable.

### Rules

- **Nothing is written before the last `Enter`.** `Esc` leaves everything as it was. The other tool's files are never changed.
- **Read only when asked.** Before that, Servo looks only at whether a folder is there.
- **An allowed command starts unticked.** Another tool's list grew with other checks behind it, and `auto` mode makes most of it unnecessary.
- **A permission rule is copied only when it means the same.** `Bash(git push:*)` and `Bash(git push *)` become `"git push"`. A rule for one of Claude Code's other tools, or with a `*` in a place
  that Servo reads differently, is listed as not copied, in its own words.
- **A key never lands in the config.** A value in `env` or `headers` goes to the keychain and the config names it there. The screen says how many
  keys that is and shows none. With no keychain the server is not copied, and the screen says why. The same goes for a server with what looks like a key in its arguments or its address.
- **`${NAME}` in a server** is filled from the environment in the owner's own config, as it is in a `.mcp.json`. A `.servo.json` is not filled in.
- **Files that can hold keys are closed to the model**: `~/.claude.json`, `~/.codex/config.toml`, `~/.cursor/mcp.json`, `~/.copilot/mcp-config.json`, `~/.config/opencode/opencode.json` and `.jsonc`, and `~/.pi/agent/mcp.json`.
- **An imported server is not started by the import.** The next session does it, as for one that was added by hand. One that needs a sign-in shows `needs login`.
- **An allowed command is copied only when Servo's rule is no wider.** A Servo rule also allows what follows the words, so `Bash(npm test)`, which allows that line alone, is listed as not copied.
- **Too long is said.** `~/.servo/AGENTS.md` is cut at 3,500 tokens or 200 lines, like every context file. When the import would pass that, the screen says how much the model would not see.
- **What Servo has wins.** A server or rule with the same name is left as it is and listed so.
- **Instructions are copied as they are**, with nothing of Servo's around them, because the model reads the file (the owner, 2026-12-31).
- **Again.** A second import offers only what is new or changed. The copy from before is found by its text, and the new one takes its place. One that the owner changed or took out is
  left alone: the row starts unticked, shows what changed in the other tool, and adds the new text at the end when it is ticked. `imports.json` in Servo's home keeps the day, the texts, the servers without their keys, and what was on the list. The model can read it and not write it.
- **At the end** one screen lists each file that was written, so that it can be undone by hand.

### In the first setup

When a folder of one of the six tools is found, the [setup](provider-setup.md#setup) gets one step before **Done**: "Bring your setup from Claude Code?" with **Choose what to bring**, which opens the screen above, and
**Not now**. `Esc` means not now. It is asked once. A person who has used Servo already is not asked, and finds `/import` in `/help`. What was chosen is written right after the provider. When that fails, the owner can try again or go on without it.

## Later

Kilo as a source. `.vscode/mcp.json` and `.codex/config.toml` of a project
could join the project's servers.

## Left out

- **Continuing a conversation from another tool.** The owner skipped it on 2026-12-30.
- **Keeping two tools in step.** An import is a copy.
- **Writing files for other tools.**
- **Hooks and permissions of a project** in `.claude/settings.json`. A team that wants them in Servo has `.servo.json`.
- **Agents in TOML**, as before.

## Tests

| Area | Cases |
|---|---|
| Rules | `paths` as a string and as a list, none, a bad pattern, a file in a subfolder, a symlink that leaves the project |
| Imports | In a code span, four and five deep, a circle, outside, missing, ignored by git, denied by a rule, over the limit |
| Overrides | Root, nested, with and without `AGENTS.md` beside it |
| Worktrees | Untrusted, a tracked file that matches, a symlink, an existing file, over the limit, a fork and an agent |
| Import | A key in `env`, no keychain, each rule form, a name that Servo has, a broken file, twice, twice with the owner's changes, left with `Esc` at each step |
| Sources | Each of the six alone and all together, the same text and server in two, each form of a variable, a contradicted OpenCode rule |
| Setup | None of the tools there, one, all six, asked only once |
