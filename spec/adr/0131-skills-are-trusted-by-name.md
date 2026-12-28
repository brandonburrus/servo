---
type: Architecture Decision Record
title: "ADR-0131: A trusted project's skills are trusted by name"
description: Trusting a project trusts its skills by their names, so changing one never asks again. A new name, config, and agent definitions still ask.
tags: [spec, adr, config, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0131: A trusted project's skills are trusted by name

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md), [ADR-0072](0072-linked-worktrees-inherit-trust.md), [ADR-0105](0105-trust-covers-whole-skills.md)

## Context

[ADR-0105](0105-trust-covers-whole-skills.md) ends a project's trust when any file of its skills changes. Someone who
tunes a skill is asked after each edit. A worktree is asked about too whenever its branch has another version of a
skill than the main checkout, which in this repository was most of them. A question that always comes is answered
without looking.

## Decision

- **A grant trusts each skill of the project by its name**, which is its folder's. Changing, adding, or removing
  files of a trusted skill does not ask again, whether the sandbox is on or not.
- **What is still trusted by its bytes** is every `.servo.json`, which holds the project's hooks and MCP servers, and
  every agent definition, also those inside a skill's folder. So are the files of a `SKILL.md` in the project's root,
  which has no folder to be called by.
- **A skill with a name that was not trusted there asks**, and the grant that follows adds it. Names add up until trust
  is revoked, because a branch may lack a skill that the next one has.
- **A worktree inherits** while each skill it has is one that the main checkout has or was trusted with, and its other
  trust files match.
- **The store keeps its format.** A name is an approval with the plugin `skills`, the name as its entry, and the hash of
  the skill's first file when it was trusted, which nothing is decided by. The project's digest leaves the
  files of named skills out, under a domain tag of its own.
- **The list of kinds that are trusted by name** is in one place, so that [workflows](../tech/workflows.md) can join it.

## Alternatives Considered

- **A setting, off by default.** Everyone who writes skills would have to find it, and there is no case left where the
  question helps enough to keep it.
- **Only while the sandbox is on.** The rule would then depend on another setting, and tuning a skill would still ask
  those who work without one.
- **Trust by path.** Moving a skill from `.claude/skills` to `.agents/skills` would ask, and a loader takes a skill by its
  name.

## Consequences

- **Risk**: a pull can rewrite a trusted skill, and its new text and scripts reach the model without a question. So can
  a command that the model runs in the project, and a later session then follows what it wrote. The sandbox and the
  owner's command permissions hold what the model does with it, and without a sandbox only the permissions do.
- **Limit**: a name counts wherever its folder is, so a skill inside an installed dependency also makes its name trusted.
- A grant from before this holds until something it covers changes. It is asked for once more then. An older Servo does
  not know the new digest and asks again.
- Trust for one run (`RunTrust`) follows the same rule.

## Related

[Configuration](../tech/config.md) · [ADR-0017](0017-project-trust-store.md) · [ADR-0098](0098-a-workflow-is-a-folder-that-servo-runs.md)
