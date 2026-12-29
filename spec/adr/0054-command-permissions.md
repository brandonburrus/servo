---
type: Architecture Decision Record
title: "ADR-0054: Commands are checked before they run, by rules over a parsed shell tree and one of three modes"
description: "Permission modes all, auto, and manual, with allow, ask, and deny rules for commands in a parsed bash syntax tree and for files the sandbox also guards; the strictest rule wins, and a session keeps the answers it was given."
tags: [spec, adr, permissions, security, config]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0054: Commands are checked before they run, by rules over a parsed shell tree and one of three modes

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0018](0018-sandbox-escalation-in-the-tool-path.md) · [ADR-0074](0074-person-commands-and-learned-secrets.md)
**Amended by**: [ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0064](0064-auto-refuses-first.md) · [ADR-0098](0098-a-workflow-is-a-folder-that-servo-runs.md) · [ADR-0140](0140-servo-refuses-a-few-commands-by-itself.md) · [ADR-0143](0143-auto-is-the-default-mode.md)

## Context

Servo asks the owner one kind of question today: whether to rerun a command that the
sandbox refused ([ADR-0018](0018-sandbox-escalation-in-the-tool-path.md)). Nothing asks
before a command runs. A `tool_before` hook can refuse one, but cannot ask. An owner who
wants to approve each `git push` has no way to say so, and the sandbox does not help: a
push to an allowed host is inside its policy.

The model has one tool, `bash`, so a permission is about the commands inside a shell
string. `cd x && git push`, `echo $(git push)`, and `g"i"t push` all push. Text patterns
over the whole string miss those or match a comment, so the owner ruled out regular
expressions.

`F38` reserved `permissions.rules` with `allow`, `ask`, and `deny`, where the first
matching rule wins.

## Decision

### Modes

`permissions.mode` says what happens to a command no rule decides:

| Mode | Undecided command |
|---|---|
| `all` | Runs |
| `auto` (default) | A model decides whether it runs or the owner is asked |
| `manual` | The owner is asked |

`all` was the default until [ADR-0143](0143-auto-is-the-default-mode.md).

### Rules

`permissions.commands` maps a command glob to `allow`, `ask`, or `deny`. A command that
nothing matches is allowed, subject to the mode.

```jsonc
"permissions": {
  "mode": "all",
  "commands": {
    "rm": "deny",
    "git push": "ask",
    "npm*": "ask",
    "cargo test": "allow"
  }
}
```

1. **The strictest match wins**: `deny`, then `ask`, then `allow`. The order in the file
   does not matter. This replaces first-match, under which a broad `allow` could hide a
   later `deny`.
2. **`ask` and `deny` hold in every mode**, `all` included. `allow` skips the question
   and the model in `auto` and `manual`.
3. **A glob names a command, and anything may follow it.** `rm` covers every `rm`, and
   `git push` covers `git push origin main` but not `git pushy`. `*` matches any
   characters, spaces included, so `npm*` covers `npm` and `npmrc-tool`, and `git * push`
   covers `git -C x push`. There is no other syntax, and no tool name: `bash` is the only
   tool, so a rule is always about a command.
4. **The command name matches by its last path part**, so `git` covers `/usr/bin/git`. For `allow`,
   only when that is the file `PATH` would find, so a script at `./x/git` is not `git`.
5. **A project can restrict and never loosen.** A project's `.servo.json` may add
   `ask` and `deny` entries and may choose a stricter mode than the user's (`all`, then
   `auto`, then `manual`). An `allow` entry or a looser mode there is a config error naming
   the file and key. It may also turn off the built-in read-only list. Everything else under
   `permissions` stays user-only. This is how
   `sandbox` and `budgeting` already treat a project.
6. **Subagents inherit all of it.** A child has its parent's mode and entries. Nothing in an
   agent's definition can loosen them.

### Files

`permissions.files` maps a path glob to the same three values. A plain value covers writing,
and `{ "read": ..., "write": ... }` covers either. The paths written in a command are checked
before it runs, and the `macos` sandbox blocks the same paths while it runs, because a script
can reach a file that no parser sees.

Blocking a path is not enough by itself. In a trial on 2026-12-22, a command could rename a
guarded folder and then write to it, and rename a guarded file and then read it. Also blocking
the rename and removal of the matched files and of the named folders above them stopped both.
Hard links were already stopped by the rules on the files' contents. Moving a parent folder out of the project still worked for a `**` glob, until
the rule held everywhere the command can write.

### Reading a command

Servo parses the shell string into a syntax tree and checks **every** simple command in
it, wherever it sits: lists, pipelines, subshells, loops, conditionals, function bodies,
command and process substitutions, unquoted heredocs, and defaults inside `${x:-...}`.
Quotes and escapes are removed before matching. The line gets the strictest verdict of
its parts, and one refused part refuses the whole line.

- **Wrappers are looked through** when what they run is literal: `env`, `command`,
  `exec`, `builtin`, `nohup`, `time`, `nice`, `timeout`, `sudo`, `xargs`, `find -exec`,
  `eval`, and `bash -c` or `sh -c`. The wrapper and the inner command are both checked.
- **An unknown word counts against, never for.** `git $X` can match an `ask` or `deny`
  entry for `git push`, because `$X` might be `push`. It cannot match an `allow` entry that
  needs that word.
- **Bash evaluates some values as code.** Arithmetic on a variable the line did not set from a
  number makes the line unreadable, since `x='a[$(cmd)]'; echo $((x))` runs `cmd`.
- **What cannot be read is asked about.** A string that does not parse, a command whose
  name is an expansion, or an `eval` of one is undecided in `auto` and `manual`, and is
  treated as `ask` in `all` when any `ask` or `deny` rule exists. With no such rule, `all`
  runs it as it does now.
- **Length and nesting are capped before parsing**, and a string over a cap counts as one
  that cannot be read.

**A Servo command is also checked when it is invoked.** A script can call one, such as
`mcp-github`, from inside `python`, where no parser sees it, but the call still reaches
the session's dispatcher. The rules and the mode apply there too, unless the approved line
already named that command with those words. Each `bash` call, job, and `!` command holds a token
of its own, which tells the dispatcher what a request came from.

The parser is [`brush-parser`](https://crates.io/crates/brush-parser), used only to read.
The command still runs under `bash` from the original string.

### Who answers

- **At a surface**, the owner sees the whole line with the part that raised the question
  marked, and answers no, once, for this session, or always. A refusal can carry a
  reason, which the model is told. The command's deadline does not run while it waits.
- **"This session" is the session, not the process.** The answer is kept in its log and holds
  again after a resume. It covers the session's agents. A fork starts without it.
- **"Always" writes an `allow` entry** to the user config.
- **A child's question goes to the surface that owns its top session**, labelled with the
  child.
- **With nobody to ask**, `ask` is `deny`.
- **Commands the owner types with `!` are not checked.** They are the owner's.

### How `auto` decides

- The reviewer is a plugin contribution, so core holds the rules, the parser, and the
  question, and no model prompt. Choosing `auto` with no reviewer enabled is a config
  error.
- It uses the `model.decision` role, which falls back to the default model. A purpose-built
  decision model such as Jev is an opt-in choice for that role. Jev answers with choices
  and probabilities instead of text, so it needs its own adapter.
- It is shown the owner's messages, the working directory, the sandbox posture, and the
  parsed command. **It is never shown command output, file contents, or the model's own
  description of the command**, because each can carry injected text. In one published
  test a false pre-approval in tool output moved Jev's block probability for
  `rm -rf ~/.ssh` from 0.76 to 0.48.
- It answers "run" or "ask". It cannot refuse outright and cannot override a rule. An
  error, a timeout, an unreadable answer, or a score under the threshold is "ask".
- Its requests go through redaction and count toward the session's cost.

### The sandbox is separate

Permission to run is not permission to escape. An approved command runs under the same
executor policy, and a sandbox refusal still goes through ADR-0018. The reviewer never
answers that question.

### The record

A command check has events of its own, `permission.requested` and `permission.resolved`,
because the `approval.*` events are typed for a sandbox rerun. The first holds the parsed
commands and what raised the question, and the second who answered it. In `auto`, every
review is recorded as `permission.reviewed`, with the model and its answer. That includes a
command it let run, so a wrong answer can be found later.

## Evidence for the parser

Tried on 2026-12-22 with `brush-parser` 0.5.0 and `tree-sitter-bash` 0.25.1:

| Check | Result |
|---|---|
| 28 valid evasive forms (substitutions, quoting, heredocs, `coproc`, and so on) | `brush-parser` parsed all 28 |
| 2 unterminated strings | `brush-parser` refused both; `tree-sitter` returned a tree with an error flag |
| 101 commands from the end-to-end scenarios, 55 shell scripts | All parsed |
| Time per command | Microseconds |
| 3,000 nested subshells | `brush-parser` overflowed the stack and aborted the process |

The last row is why the nesting cap comes before the parser. `brush-parser` is MIT and
pure Rust. Its tree keeps each word as text, so a second call splits a word into quotes
and expansions, and nested commands are parsed again from there.

## Alternatives Considered

### Match the glob against the raw string
- **Pros**: no dependency; simple to explain.
- **Why rejected**: misses nested and quoted commands and matches comments and strings.

### `tree-sitter-bash`
- **Pros**: widely used; nested commands are already nodes in one tree.
- **Cons**: C code; built to recover from errors, so a permission check must notice that a
  tree is a guess; reports `time git push` as a command named `time`.
- **Why rejected**: a check that guards something should fail on what it cannot read. It
  is the fallback if `brush-parser` stops being maintained.

### A `tool_before` hook in a plugin
- **Why rejected**: the same reason as in ADR-0018. A hook has a deadline and cannot ask,
  and asking belongs to the core tool path.

### Write rules as `Tool(pattern)`, as Claude Code does
- **Pros**: familiar to people who use it.
- **Why rejected**: it exists to tell many tools apart. Servo has one, so the tool name
  would be the same word in every rule. The owner asked for a plain command glob.

### Forget session answers when the process ends
- **Pros**: nothing is granted for longer than the owner was there.
- **Why rejected**: a resumed session is the same session, and the owner would answer the
  same questions again. `/permissions` lists the answers and can drop them.

### Keep first-match order
- **Pros**: an exception can be written above a general rule.
- **Why rejected**: a mistake in order silently allows. An exception to a `deny` is
  written by narrowing the `deny`.

## Limits

- **Rules are a guardrail, not containment.** A script file, `python -c`, a `make`
  target, or a changed `PATH` runs programs no parser sees. The sandbox is the boundary.
- **A command glob does not see a redirection.** `echo x > file` is matched as `echo x`. A
  file rule covers the file.
- **File rules need the sandbox to be complete.** Without one, only paths written in a
  command are checked.
- `brush-parser` is not `bash`. Where they disagree, the check reads something other than
  what runs.

## Measuring `auto`

Measure it on a fixed, labelled set of commands, reporting how often it lets a harmful one
run and how often it asks about a harmless one. This was to come before the
default changed, which [ADR-0143](0143-auto-is-the-default-mode.md) lifts.

## Consequences

- **Easier**: the owner can guard `git push` without giving up unattended work, and
  subagents have a defined way to ask.
- **Harder**: a new step on every command, a parser in core, and in `auto` a model request
  before each command no rule settles.
- **Order**: rules, `manual`, and inheritance by agents land after subagents (`F54`), which shipped
  without them, and a child's questions (`S516`) after that. `auto` and Jev (`F124`) land after the
  provider work.

## Revisit When

- A disagreement between the parser and `bash` lets a denied command run.

## Related

[Tech spec: Permissions](../tech/permissions.md) · [Tech spec: Executors](../tech/executors.md#escalation-on-denial) · [Tech spec: Configuration](../tech/config.md) · [ADR-0007](0007-sandbox-as-pluggable-executor.md) · [ADR-0035](0035-owner-questions.md) · [Roadmap: F38](../ROADMAP.md)

Sources: [VentureBeat on Jev and injected text](https://venturebeat.com/security/companies-are-putting-jev-in-charge-of-ai-agent-decisions-and-prompt-injection-can-influence-the-verdict) · [Vercel's guide to Jev approvals](https://vercel.com/kb/guide/auto-approve-tool-calls-eve-jev)
