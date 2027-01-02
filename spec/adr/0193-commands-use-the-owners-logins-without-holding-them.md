---
type: Architecture Decision Record
title: "ADR-0193: Commands use the owner's logins for Git and GitHub, and hold none"
description: The sandbox lets commands connect to the owner's SSH agent, and gh goes through Servo, which adds the login and passes on changes to the project's own repositories only.
tags: [spec, adr, security, sandbox, github]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-02T00:00:00Z" }
---

# ADR-0193: Commands use the owner's logins for Git and GitHub, and hold none

**Status**: Accepted
**Date**: 2027-01-02
**Deciders**: @brandonburrus
**Amends**: [ADR-0149](0149-commands-read-servos-files-and-use-the-network.md)

## Context

Signing a commit, fetching, pushing, and `gh` are a part of nearly every task, and each was refused in the sandbox: a command reads no key, reaches no agent, and has no login. The owner was asked about each, and the only answer that helped was to run the
whole command without a sandbox, where it can read every key. They almost always gave it. The owner decided that both SSH and `gh` should work, and knows what a misled command can do with them.

## Decision

1. **Commands can connect to the owner's SSH agent**: the one in `SSH_AUTH_SOCK`, each one that `~/.ssh/config` names, and 1Password's. An agent signs and never gives a key away.
2. **`gh` goes through Servo.** Each session has a socket that its commands can connect to. The `github` plugin listens there, outside the sandbox, adds the login of `gh` or of Servo to a request, and hands back the answer. A command never has the login.
3. **Through it, a command reads what the login can, and changes only the repositories that the project has as remotes.** There it changes issues, pull requests, and what is said about them, and runs a check again. It doesn't merge, approve, settle a thread, move a branch, report a check, publish, or delete what somebody wrote, so
   [auto-merge](../tech/auto-merge.md) still leaves those to the owner. A list names what is passed on, and the rest is refused.
4. **A refused change is asked about** like a refusal of the sandbox, when the command failed.
5. **Both need the open network** and a project that can be written. An agent is closed in plan mode and to a read-only agent, where `gh` only reads. An agent from elsewhere, a check script, and a run that a stranger can have a say in get neither.
6. **The owner can close an agent** with its path in `sandbox.read_deny`, and the way of `gh` by turning the `github` plugin off.

## The security questions

1. *Which promise does it touch?* That a command cannot read keys and credential stores. It still holds on macOS and Linux. New is that a command can use them: a misled one can log in to any server that the keys open and push to any repository that they
   can write, its default branch included, for as long as it runs. Only the rules of a repository on GitHub keep a branch from that. [Security](../SECURITY.md#what-servo-promises) says so.
2. *What does it let in?* Requests from a command, which the plugin takes for a stranger's. It reads each one by itself, writes a GraphQL request anew, and passes on a few headers. The remotes are read before the first command, from a config that none can write.
3. *Does it add a question?* No, it takes many away. The one about a change to another repository was there before for every use of `gh`.
4. *With nobody there?* It works the same, and what it refuses stays refused.

## Alternatives Considered

- **Let commands read `gh`'s login or a key.** A command could send it anywhere, and it would be good after the command ends.
- **Give `gh` a token for one repository.** GitHub makes those only for apps, which the owner would have to install for each organization.
- **Run `gh` itself outside the sandbox.** It runs other programs, such as git, an editor, and its extensions, and writes files where it is told to.
- **Ask once in each project.** The owner gave the same answer each time.
- **Limit SSH to the project's host and repository.** An agent is not told what it signs for, and Servo would have to speak SSH in the place of `ssh`.

## Consequences

- A mutation or a path that GitHub adds is refused until the list names it.
- `gh` on a host other than `github.com` finds no login in the sandbox, and a rerun without it works as before.
- Servo does not look into what an agent is asked. An agent also takes other requests than for a signature, such as to forget its keys until the owner adds them again.
- An agent that a surface attaches with later is not the one that the session's commands use.

## Related

[SSH agents and `gh`](../tech/executors.md#ssh-agents-and-gh) · [Security](../SECURITY.md) · `F239`
