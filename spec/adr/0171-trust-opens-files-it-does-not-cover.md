---
type: Architecture Decision Record
title: "ADR-0171: Trust opens files that it does not cover"
description: A trusted project's slash commands and .worktreeinclude work from then on, and a later change to either doesn't ask again, because a person starts what they do.
tags: [spec, adr, security, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0171: Trust opens files that it does not cover

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)

## Context

[ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) ties trust to the content of a project's config, skills, and agent definitions, so a change to one asks again.
[ADR-0131](0131-skills-are-trusted-by-name.md) eased that for skills. Servo now reads two more [files of other harnesses](../tech/other-harnesses.md#project-files) that do nothing in a project that nobody trusts:

- **`.claude/commands`** holds prompts. Only the owner can send one, by its name, and no command runs while it is read.
- **`.worktreeinclude`** has ignored files copied into each new worktree, such as `.env`.

The spec first had both join the digest. A team edits its commands often, and each pull would then have asked.

## Decision

1. **Both need a trusted project.** Without trust no command is offered and nothing is copied.
2. **Neither is part of the digest.** Once a project is trusted, a change to them, also one from a pull, doesn't ask again. The owner chose this.
3. **The trust question names them**, and says of a `.worktreeinclude` that ignored files are copied.
4. **An edit to either by the model is never a plain edit**, so the permission mode decides on it as on an edit to a skill or an agent definition.
5. **Definitions in `.cursor/agents` are part of the digest**, like all others, and servers in `.cursor/mcp.json` need an approval each, like those in `.mcp.json`.

## Alternatives Considered

- **Both in the digest:** every change would end the trust of the whole project, its servers and hooks included.
- **Commands trusted by name, as skills are:** it protects against a new name alone, and the owner types each name.
- **Only `.worktreeinclude` in the digest:** its copies stay on the same disk, and nothing in the file runs.

## Consequences

- A pull can change what a command says or which ignored files a new worktree gets, and nobody is asked. The owner reads such a change where they read the rest of a pull.
- A copied secret exists once more on the disk. The copy is closed to the model wherever a rule or the sandbox closes the original, because such a file isn't copied.
