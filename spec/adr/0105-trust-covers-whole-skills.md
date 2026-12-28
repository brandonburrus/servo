---
type: Architecture Decision Record
title: "ADR-0105: Trust covers every file of a project's skills"
description: Changing any file of a project's skill, and not only its SKILL.md, asks for trust again; caches, installed packages, and .DS_Store are left out.
tags: [spec, adr, config, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0105: Trust covers every file of a project's skills

**Status**: Accepted
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)
**Amended by**: [ADR-0131](0131-trust-can-outlast-a-skill-change.md)

## Context

[ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) ends a project's trust when a `SKILL.md`
changes. A skill is a folder, though. Its instructions tell the model to run `scripts/check.py` or to read
`references/api.md`, so a pull that changes one of those changes what the model does, and nobody is asked.
[ADR-0098](0098-a-workflow-is-a-folder-that-servo-runs.md) covers every file of a workflow already.

What a skill's script can do is limited. The model runs it with `bash`, in the sandbox and under the owner's
permissions, like a `Makefile` of the same repository. So this is about noticing a change, and not containment.

## Decision

The digest also covers, for each `SKILL.md` that the walk finds:

- **every file in the skill's folder**, at any depth, when the folder is directly in one named `skills`. Hidden files
  count. This is where a skill is found by default;
- **only the files in `scripts/`, `references/`, and `assets/` beside it**, anywhere else. Such a skill loads only when
  `skills.project_dirs` names its place, and its folder may be a whole package with its source and build output.

Left out are `.DS_Store` files and folders named `__pycache__` or `node_modules`. `.git` and linked worktrees stay out, as
before. The name `skills` is compared without regard to case, since a filesystem may ignore it. Links are followed, and
a file that cannot be read trusts nothing, as for the files covered today. Files are hashed as they are read, so a large
one is never held in memory.

The digest keeps its domain tag. A project whose skills hold nothing but `SKILL.md` keeps its grant, and any other is
asked about once.

## Alternatives Considered

### Only the three named folders, everywhere
- **Pros**: one rule, and the names that the Agent Skills specification gives.
- **Why rejected**: skills keep files beside `SKILL.md` too, and Servo lists every file of a skill to the model.

### Every file beside every `SKILL.md`
- **Pros**: one rule, with no gap.
- **Why rejected**: a `SKILL.md` at the root of a package would make each build end the project's trust.

### Cover caches and installed packages too
- **Pros**: a committed `.pyc` file, or a changed dependency, would be noticed.
- **Why rejected**: running a skill's script would end the trust it runs under, and people learn to say yes without
  looking.

### Leave it at `SKILL.md`
- **Pros**: fewer questions, and the sandbox holds a script anyway.
- **Why rejected**: the owner reviewed a skill and not only its first page.

## Consequences

- **Easier**: a pull that changes what a skill runs or reads is noticed.
- **Harder**: the question comes more often, also when the model edits a skill of the project it works in.
- **Harder**: a start reads every file of every project skill. The process that a session gets is told where they are, as for
  the other files, and has to look for new ones in these folders too.
- **Limit**: a committed file in `__pycache__` or `node_modules` can change unnoticed.

## Related

[Configuration](../tech/config.md) · [ADR-0017](0017-project-trust-store.md) · [ADR-0024](0024-publish-the-skills-plugin.md)
