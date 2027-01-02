---
type: Security Model
title: Servo security
description: What Servo protects, from whom, and how far. When it may interrupt the owner, which promises hold on which platform, what counts as a vulnerability, and how to report one.
tags: [spec, security, permissions, sandbox, trust]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# Servo security

**Status**: Approved · **Owner**: @brandonburrus
**Part of**: [Architecture](ARCHITECTURE.md) · **Contracts**: [Executors](tech/executors.md), [Permissions](tech/permissions.md), [Configuration](tech/config.md), [Quality](tech/quality.md#security)

This is the position that security decisions are made from. The specs linked above say how each part works.

## Position

**Servo limits what a command can reach, so that it seldom has to ask whether the command may run.**

A coding agent runs commands that a model wrote, after reading text that strangers wrote. Asking about each command does not make that safe.
People who are asked all day stop reading the questions, and then the questions protect nothing.

So strong limits run quietly, and a question is saved for the moment when only the owner can decide. When the two goals conflict:

1. A promise under [What Servo promises](#what-servo-promises) is not given up to save a question.
2. Everything else has to be worth the interruption. If it is not, Servo contains it, makes it undoable, or leaves it alone.

## Who is trusted

| Trusted | Not trusted |
|---|---|
| The owner, their user config, flags, and what they type | The model's output, commands included |
| The operating system and the owner's account | Text that the model reads: files, command output, issues, web pages, MCP results |
| Servo and its compiled-in plugins | A project's `.servo.json`, skills, and agent definitions, until the owner trusts them |
| Programs the owner runs outside the sandbox: their own hooks and MCP servers, those of an Agent Plugin they installed, and those of a project that their config names | What a model provider or another server sends back |

**Servo assumes that the model can be talked into anything.** Prompt injection has no reliable fix, so no promise below depends on the model noticing it.

**The model provider sees what the model sees.** Servo cannot protect a conversation from the provider that the owner chose.

## What Servo promises

Breaking one of these is a vulnerability.

**On every platform:**

- **A project's config cannot loosen the owner's limits**, trusted or not. It can only tighten them. It also cannot change a provider's address or key,
  or telemetry.
- **A project's hooks, MCP servers, skills, and agent definitions do nothing before the owner trusts the project.** An MCP server also needs a yes
  for its exact definition. Neither do its slash commands, and no ignored file is copied for its `.worktreeinclude`. Context files such as `AGENTS.md` load without trust, because the model could read them anyway. What they import with `@path` stays inside the project, and is never a file that git ignores or that is closed to the model.
- **Provider keys are not written in plain text by Servo**, and are removed from the environment of the model's commands and
  of hooks and a project's MCP servers. The owner's own MCP server inherits Servo's environment.
  On Linux Servo also closes its own process, so that a program of the same user cannot read a key from it.
- **Nobody to ask never means yes.** `servo run` refuses what would need an answer, unless the owner allowed it in advance. A detached session waits.
- **Servo sends no usage data to its makers.** Tracing is off until the owner names a collector. By itself Servo only asks GitHub for a newer
  version and models.dev for model facts, and both can be turned off.

**With the sandbox, which is the default on macOS**, for every program that a command of the model starts, and for a trusted
project's hooks and approved MCP servers ([ADR-0153](adr/0153-a-projects-programs-run-as-commands-do.md)):

- **It writes only** in the project, its own temporary folder, the git data that a linked worktree needs, and, while the network is open,
  [package caches](tech/executors.md#macos-containment) that nothing outside the sandbox uses.
- **It cannot read** private SSH and GPG keys, keychains, the common credential stores, browser data, shell histories, the secrets that Servo stores, or the environment of other programs.
- **It can use the owner's SSH agent and GitHub login, and never gets them** ([ADR-0193](adr/0193-commands-use-the-owners-logins-without-holding-them.md)), while the network is open and the project can be written.
  Through the agent, a misled command can log in to any server that the SSH keys open, and push to any of their repositories.
  With [`gh`](tech/executors.md#ssh-agents-and-gh) it reads what the login can, and changes only the repositories that the project has as remotes.
- **It cannot change Servo's config**, trust records, or anything else in Servo's home that Servo acts on, though it can read most of it.
- **It reaches no more of the network than the owner or the project allows.** The network is open by default ([ADR-0149](adr/0149-commands-read-servos-files-and-use-the-network.md)).
  Servo's own commands, such as a call to a remote MCP server, run outside the sandbox.
  `fetch` does too, and keeps the same [network policy](tech/web-pages.md#what-is-never-opened).
- **A run that a stranger can have a say in has no network**, whatever the owner allows for the rest: an [automation](tech/automations.md#security) that
  reads what anyone wrote, or that somebody without write access to the repository started.
- **`fetch` connects to no private address**, and an address that the model made up needs the owner's rule, their answer, or the reviewer. Behind a
  proxy, the proxy decides where a name leads.
- **More access is for one run**, and only with the owner's approval, given then or in advance.

**Without a sandbox**, which today means every platform but macOS, a command can do whatever the owner's account can. Permission rules still catch
mistakes there, but they do not stop a command that tries to get around them. Someone who needs containment there should run Servo in a container or a virtual machine.

## What helps but is not a promise

Each of these is worth having, and none is a boundary. Never justify removing a boundary with one of them.

| Guardrail | What gets past it |
|---|---|
| Permission rules on commands | A script or a program that starts another. The rule reads the line, not what runs |
| The commands that [Servo always refuses](tech/permissions.md#commands-servo-always-refuses), such as `sudo` and `rm -rf /` | The same. It catches known mistakes in the line as written |
| The reviewing model in `auto` | It can be wrong, or be misled by text in the command |
| Redaction of secrets | A secret that is encoded, split up, or not known to Servo yet |
| Refusing the model some `servo` commands (`SERVO_BASH`) | A command that removes the variable |
| Write protection of git hooks and `.servo.json` | A folder built elsewhere and moved into the project |
| Who may write a [memory](tech/memory.md), and that it permits nothing | The model saves something false that it read, and a later session believes it. Without the sandbox, a command can also edit the files |
| Checkpoints | Anything outside the project's files, and what has left the computer |

## When Servo may interrupt

A security question needs a reason that survives this list, taken in order:

1. **Contain it.** If the sandbox already holds the damage, do not ask.
2. **Tighten without asking.** A stricter setting never needs a yes.
3. **Make it undoable.** If `/undo` brings it back, do not ask.
4. **Say it without stopping.** If the owner only needs to know, show a line and go on.
5. **Ask**, when a yes gives something new the power to act outside those limits, or when the owner's own rule says to ask.

A question that is asked follows these rules:

- **One yes covers one thing, for as long as that thing stays the same.** The same content is not asked about twice.
  A skill or workflow of the project or the owner is one thing by its name, so that tuning it raises no question. A program that runs outside the
  sandbox is one thing by its exact definition.
- **It says what is new and what a yes allows**, so that it can be answered without looking anything up.
- **Text from the model or a server is marked as such**, and is never shown as Servo's own.
- **No is the safe default**, and no key typed before the question appeared can say yes.
- **The owner can turn it off for good** in their own config. A project and the model cannot turn it off.

**A question that is nearly always answered yes is a defect.** Narrow it, or replace it with one of the first four steps.

These are the security questions that Servo raises by itself. Confirming something the owner started, such as an undo or a login, is not counted.
A new one is added here, with what it protects:

| Question | What it protects | How often |
|---|---|---|
| Trust this project? | Programs and instructions that a repository brings | Once for each repository, again when its config or an agent definition changes or it has a skill with a new name, and at each start after a no |
| Approve this MCP server? | What a project's program is given, and where there is no sandbox, the owner's account | Once for each definition |
| Run again with more access? | The sandbox's limits | When a command was refused and failed |
| Let this job listen on a port? | The sandbox's limits: other programs of this computer can reach the job | Once for each port in a session or a project, and never for a port in the owner's config. Never in an open network, which is the default |
| Run this line without the sandbox? | A stored secret that a `!` line reads | Each time the owner types such a line |
| Answer this MCP server? | What the owner tells a server, or opens for it | Each time a server asks |
| Go on with the backup model? | The conversation, which another provider would get | Only when the owner set the switch to ask |
| May this command run? | What a rule, the mode, or the model that checks commands names | By default only when that model flags a command again after refusing it, or when no model can check. The owner's or a project's rules and `manual` ask more often, and `all` leaves only the rules |

### Where this falls short today

- **A pull can change a trusted skill unnoticed**, because a project's skills are trusted by name
  ([ADR-0131](adr/0131-skills-are-trusted-by-name.md)). So can a command that the model runs in the project. The owner's permissions still
  apply to the skill's commands, and so does the sandbox where there is one. Planned: a project's workflows are trusted by name too, and a skill
  of an Agent Plugin can be asked about again when the plugin is upgraded.
- **Trust is asked about in a repository that brings nothing to trust**, where a yes gives nothing new any power.
- **The trust question does not say what changed**, except in a linked worktree, so the owner cannot tell a new hook from a new skill.
- **Only the questions about commands can be turned off for good.** The others have no setting for it.
- **Some Linux systems cannot run the sandbox.** It needs [bubblewrap](tech/executors.md#linux-containment), which Servo does not bring, and Ubuntu 24.04
  has to be told once to allow it. Where it cannot run, Servo starts without a sandbox, says so at each start, and names the fix in `servo doctor`.
  There the owner has few questions and little protection.
- **The Linux sandbox does not hold a protected name that nothing has yet**, such as a new `.servo.json`. Servo warns when a command made one in the project.
- **On Linux a protected file that another program replaces while a command runs is free for the rest of that command.** Linux takes the
  protection off with the file. The next command is held again.

## What the owner still carries

- **Code from the session that the owner runs.** A build script or a test that the model wrote is not contained once the owner runs it in their own terminal.
- **Reading is broad, and the network is open.** Apart from the places listed above, a command can read the owner's files, other sessions and memory included.
  What it prints goes to the model provider, and a misled command can send what it reads to anyone. A folder in `sandbox.read_deny` is closed,
  and `sandbox.network.mode` set to `off` or `allowlist` keeps files from leaving that way.
- **The owner's own hooks and MCP servers have their full rights**, network included. So do those of an installed Agent Plugin, and those of a
  project that the owner's config lets [outside the sandbox](tech/mcp.md#containment).
- **What a project's server is given.** A secret in its definition is within its reach, and it shares the limits of the model's commands.
- **Choosing less protection.** `sandbox.mode: "none"`, a shorter `sandbox.read_deny`, and broad approval lists do what they say.

## What counts as a vulnerability

| Report | Answer |
|---|---|
| A promise above is broken | A vulnerability |
| A project acts before it is trusted, or its config loosens a limit | A vulnerability on every platform |
| A command of the model gets out of the sandbox, or reads what the sandbox protects | A vulnerability |
| Something without rights to the owner's account reaches a session, or makes Servo run something | A vulnerability |
| A command does harm where there is no sandbox | Not one. Nothing was promised there |
| Text talks the model into a bad command that stays inside the limits | Not one. The limits are there for this |
| A guardrail is bypassed and every promise holds | A bug, fixed as one |
| The owner's own config, or a program they approved, does harm | Not one |
| An attacker already runs programs as the owner | Not one |

A finding that is left as it is gets a reason and a place where the owner accepted it, so that nobody has to argue it again.

## Reporting one

Report it as a private security advisory, through GitHub's [private vulnerability reporting](https://github.com/brandonburrus/servo/security/advisories/new),
and not in a public issue. The [policy in the repository's root](../SECURITY.md) says the same in short.
Say which version and platform, how to reproduce it, and which promise it breaks. A working exploit is not needed.

- **Fixes go into the next release.** Before 1.0, only the latest release gets them.
- **Details stay private until a release has the fix**, in commits, pull requests, and this spec too. Then they are disclosed in the release notes or an advisory.

## When a change touches security

Answer these in its spec or its ADR:

1. Which promise does it touch, and does that promise still hold on each platform?
2. What new text or program does it let in, and is it on the right side of [who is trusted](#who-is-trusted)?
3. Does it add a question? Why was none of the first four steps enough?
4. Does it still work, safely, with nobody there to answer?

A change that weakens a promise, or adds a question, needs the owner's approval.
