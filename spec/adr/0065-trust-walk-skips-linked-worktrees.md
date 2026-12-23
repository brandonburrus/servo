---
type: Architecture Decision Record
title: "ADR-0065: The trust fingerprint leaves out the repository's own linked worktrees"
description: A linked worktree nested below the project root is a separate project, so its files are no longer walked or hashed for the parent's trust decision.
tags: [spec, adr, config, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0065: The trust fingerprint leaves out the repository's own linked worktrees

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)

## Context

[ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) walks every
directory below the project root except `.git`, and fails closed past 100,000.
Agent tools create linked worktrees inside the repository, and each one builds
its own output tree. In Servo's own checkout, worktrees held about 74,000 of the
78,000 directories walked, so startup took about a minute or failed outright.
Their `SKILL.md` files were also part of the parent's digest, so adding or
updating a worktree ended the parent's grant.

A linked worktree is its own project: a session inside it resolves its root to
the worktree and asks for trust there.

## Decision

The walk leaves out a directory when all of these hold:

- a parent directory in its path below the root is named exactly `worktrees` or
  `.worktrees`;
- it is registered in the repository's `worktrees` administration directory;
- it still has a `.git` file, so it resolves as a root of its own;
- it was reached as a real directory, not through a symlink.

The name rule is an allowlist. A default skill file sits at
`<root>/<tool>/skills/<name>/SKILL.md`, and no directory above it is named
`worktrees`, however the filesystem folds case. Submodules, nested clones, and
other repositories' worktrees are walked as before. A registry file that is
missing, not a regular file, or over 4 KiB leaves out nothing.

## Alternatives Considered

### Leave out every nested directory with its own `.git`
- **Pros**: smaller walk, no registry to read.
- **Cons**: drops submodules, which a skill directory can be or link into.
- **Why rejected**: files the root loads would leave the digest.

### Leave out every nested linked worktree except under `skills` directories
- **Pros**: covers a worktree wherever it is put.
- **Cons**: a worktree at a tool directory, under a name the filesystem folds to
  `skills`, or directly under a configured skill directory still loads.
- **Why rejected**: excluding by name fails open.

### Leave out files git ignores
- **Pros**: also covers build output such as `node_modules`.
- **Cons**: an ignored `.servo.json` or `SKILL.md` still loads.
- **Why rejected**: it would end the guarantee ADR-0043 gives.

### Raise the directory limit
- **Cons**: startup stays slow and the digest still follows worktrees.
- **Why rejected**: it moves the failure and fixes neither cause.

## Consequences

- **Easier**: worktrees kept in a `worktrees` directory, as agent tools keep
  them, no longer slow startup, hit the limit, or end the parent's grant.
- **Unchanged**: a worktree anywhere else is still walked and fingerprinted.
- **Changed**: a root that already had `.servo.json` or `SKILL.md` files in
  skipped worktrees gets a new digest once and asks again.
- **Harder**: a custom `skills.project_dirs` entry that itself names a
  `worktrees` directory is not fully fingerprinted. Covering it needs plugin
  settings before the project is trusted.

## Related

[Tech spec: Configuration](../tech/config.md) · [ADR-0017](0017-project-trust-store.md) · [ADR-0028](0028-worktree-plugin.md)
