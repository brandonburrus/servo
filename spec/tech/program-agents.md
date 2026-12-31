---
type: Technical Spec
title: Claude Code and Codex as agents
description: "@claude-code and @codex: how a session hands a task to the owner's own Claude Code or Codex, what Servo can and can't guard there, and how the answer comes back."
tags: [spec, tech, agents, plugins]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Claude Code and Codex as agents

**Status**: The owner approved the screens of the [mock](https://claude.ai/artifact/MBMRvSo7UbddHbSbo45PC4#agents) on 2026-12-30. Built. Still open: OpenAI's terms, and a trial of the real Codex on the owner's plan · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F223`) · **Decision**: [ADR-0167](../adr/0167-an-agent-can-be-another-program.md) · **Builds on**: [Subagents](subagents.md)

An owner who pays for a Claude or ChatGPT plan can use it only in the tools of that company. Here Servo hands a task to the Claude Code or Codex that they installed, as it does to any other agent, and the plan
pays for it. It also gives a second opinion from a tool that works differently.

```
Have @claude-code review the refund change, and fix nothing
```

## What it is

- **Two agents, `claude-code` and `codex`**, that need no definition file. One is offered when its program is installed. A definition of the owner with the same name wins.
- **They start like any agent**: the owner mentions one or uses `/agents`, and the session's model runs `agent start --agent codex`. They take a slot, count for the depth, are listed, stopped, and continued, and their
  answer comes back as [every agent's result](subagents.md#results), as text that is not trusted.
- **They are not Servo sessions.** The program runs its own loop with its own tools and its own model. This is what ADR-0167 allows.
- **They can't start Servo's agents**, and get no command of Servo's. What agents of their own they start is their own affair.
- **Colors.** `@claude-code` is Claude's orange, `#d97757` on dark and `#b04a28` on light. `@codex` is the blue of Codex's icon, `#7a9dff` and `#3941ff`. Every other agent stays purple. The `ansi` theme has purple for all.

## Before the first use

The first start in a project asks the owner, whoever started it. The model can't answer.

- **It says** which program and version would run, that it has its own sign-in and plan, that it runs commands and edits files by its own settings, and that Servo's permissions and sandbox don't cover it.
- **The choices** are a worktree of its own, which comes first, this folder, and no. The answer is kept for the project, for each of the two, in Servo's own state and not in a file of the project.
- **Refused** in a project that isn't trusted, where nobody can answer and the owner hasn't said yes yet, and always in a run that must have [no network](automations.md), whatever was answered before.
- **After the yes, a start is still a command that acts.** Only the model's own line can start or message one (`Command::model_only`), so a script that runs in the sandbox can't. `manual` asks each time, and `auto` reviews the task as it
  reviews a command, unlike [the start of a session](auto-permissions.md), whose every command is checked.
- **The model hears of the two only from the owner**: from a mention, or from an agent that the owner started. They are not in the prompt's list of definitions, also after a yes, nor in the refusal of a name that nothing has. A model
  that knows the name can still ask to start one.

## How it runs

Servo starts the program itself, as the owner installed it. Nothing is downloaded, and no other program stands between them.

| | Claude Code | Codex |
|---|---|---|
| Which program | The first `claude` in an absolute folder of `PATH` that no command of a session can write | The first `codex` there |
| How | `claude -p --input-format stream-json --output-format stream-json --verbose` | `codex app-server`, JSON-RPC over its input and output |
| A question about a command | `--permission-prompt-tool`, a tool on an MCP server that Servo gives it for this run | `item/commandExecution/requestApproval` and its siblings |
| A message while it works | Another line of input | `turn/steer` |
| Going on later | `--resume <id>` | `thread/resume` |

Neither is shown, offered, or told to the model unless its program is there. Where agents are listed, in `/help`, `/agents`, and `/handoff`, the programs stand last under `External Agents`, each name in its own color. In the `@` list they come after the files.

- **It keeps the owner's settings of it**, its permission mode included. Servo passes no option that loosens them, and never `--dangerously-skip-permissions` or its like.
- **It gets no settings from the project.** A `claude -p` run [uses](https://code.claude.com/docs/en/permissions#what-runs-before-you-trust-a-folder) a project's hooks, `env` block, helper commands, and MCP servers even in a folder it was never told to trust, and
  Servo's own model can write some of those files. `--setting-sources user` leaves them out, and a project's `CLAUDE.md` with them, so the task names the project's context files for it to read. Codex reads a project's `.codex/config.toml` once
  the owner trusted that folder there, and such a file can turn its questions off. Servo passes `-c projects={"<folder>"={trust_level="untrusted"}}` for each folder of the project, and then asks `config/read` which files count. If one of the project's
  still does, the agent fails before it is told anything.
- **What it asks, the owner answers.** The question has its name and folder on it, and waits like [those of other agents](permissions.md#questions-from-agents). A command in another folder than its own is shown with the `cd` in front. There are two answers, once and no. "From now on" belongs in its own
  settings. Servo's `deny` entries and the commands that Servo always refuses are answered with no without asking. That holds only for what it asks about.
- **What it is given** of the environment: the usual variables of a login, with only those same folders on `PATH`, the proxy and certificate ones, `SERVO_BASH`, and a marker of its own under which `servo run` is refused, because such a run would start with none of the session's rules. A key such as `ANTHROPIC_API_KEY` is held back, because
  the program could bill it in place of the plan. `agents.programs.<name>.env` names variables to hand on, for an owner who wants that.
- **`agents.programs.<name>`** also has `path` and `disabled`. Only the owner's own config sets any of it, never a project's.

### Not through the ACP adapters

[claude-agent-acp](https://github.com/agentclientprotocol/claude-agent-acp) and [codex-acp](https://github.com/agentclientprotocol/codex-acp) would give one protocol for both. They need Node.js or a download of their own, and the first
is built on the Agent SDK. Anthropic [says](https://code.claude.com/docs/en/legal-and-compliance) that products built on that should sign in with an API key, and that no product may route requests through a plan for its users. The same page allows
running the unmodified Claude Code, signed in by the end user. Running `claude` itself is therefore the way that fits, under conditions that the owner reads and accepts before a release:

- The program is run as published, and no way to sign in to it is taken away.
- Servo never signs in for anyone, reads no token, and pays for nobody's use.
- The product may say in plain text that it runs Claude Code. The name and logo are not part of a name of Servo's.

OpenAI's terms for this were not read yet, because its pages can't be opened from where this was written. Reading them is part of `S1054`.

## What Servo can't promise there

| Servo's promise | With these two |
|---|---|
| Commands run in the sandbox | They don't. Claude Code can't save its conversation in a sandbox that can't write the home folder, and the two have sandboxes of their own |
| The permission rules decide | Only for what the program asks about |
| A limit stops the work | A plan has no price for a task. Tokens are shown when the program tells them, and no budget counts them. An option that sets a limit for one is refused. `agents.limits` doesn't apply, and the start says so |
| The network setting holds | It doesn't. The program needs the network, and what it runs has whatever its own settings give |
| Servo's own files, and git's settings and hooks, are protected | They aren't. It can write what the owner can |
| `--read-only` is enforced | It can't be, so it is refused, also below a session that is read-only |
| Every way to start an agent works | `servo run --agent` and a [workflow](workflows.md) step refuse them: there is no session to run, and no typed result |
| `--model`, `--effort`, `--fork` | Refused. Its own settings decide, and it starts without the conversation |
| Secrets are redacted | In what it reports to Servo, as everywhere. Not in what it reads and sends |

## In the terminal

- **The questions** use the forms of [permission questions](permissions.md#questions-from-agents), with the program's name in its color. The second answer opens the field for a reason.
- **While one works** and the session is idle, the line over the prompt says `Waiting for @claude-code`. What it does now is under `/agents`.
- **Its result** stands on its own line, `@claude-code completed`, with the time and `Claude plan` in place of a cost. It is never folded with those of other agents.
- **`/agents`** shows its version, its tokens and plan, that no budget counts it, and the command that opens its conversation.

## How it is built

| Part | Where |
|---|---|
| Asking the owner, running the process, its questions, its log | `core/src/agents/program.rs` |
| The protocol of each, without input or output of its own (`ProgramDriver`) | `plugins/agents/src/program/` |
| Finding the program, its version and sign-in, its environment | `cli/src/program.rs` |

Claude Code asks through an MCP server that it starts itself. That is `servo __agent-side <socket>`, a hidden command that only passes lines between its input and a socket that the session listens at, which the same user alone can open.

## Records

- **The parent's log** has the same `agent.queued` and `agent.ended`, with the program, its version, and its own session ID. An older Servo refuses such a log.
- **There is no session log.** What the program reported is kept in `agents/<number>.jsonl` in the folder of the parent's session, in the format of a session's log and through redaction, and `agent transcript` prints it. It has the commands as the program describes them.
- **Opening it directly** is not possible with `servo session resume`. The page in `/agents` names the command that does it, such as `claude --resume <id>`.
- **Its worktree** follows the [rules of every agent's](subagents.md#worktrees), the turn that asks it to commit included.

## Failure modes

| Failure | What happens |
|---|---|
| Not signed in | The start is refused with the program's own words and the command to run |
| The version is older than the one Servo was tested with | Refused, with both versions |
| The plan's limit is reached | The agent is `limited`, with the time the limit ends when the program tells it |
| It stops, or sends something Servo can't read | The agent is `failed` with its last words. `agent send` continues its session |
| Servo ends or crashes | Its input closes, and its process group is stopped, by the next Servo after a crash. The agent is then `interrupted` |
| It asks and nobody is there | As `session.on_ask_detached` says |

## Testing

A stand-in for each program speaks its protocol in end-to-end tests: start, a question and both answers, a message while it works, stop, continue after a restart, every row of the failure table, both colors, and a session in which
both work at once. One ignored test for each runs the real program on the owner's machine. No test uses anybody's plan without their word.

## Out of scope

- **Other programs**, such as Cursor's or Gemini's.
- **Their models as models of Servo's.** That is what [providers](providers.md) are for, and [ChatGPT plans](chatgpt-plans.md) for OpenAI.
- **Watching sessions that were started elsewhere**, and moving a conversation between the tools.
