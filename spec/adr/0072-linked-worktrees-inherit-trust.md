---
type: Architecture Decision Record
title: "ADR-0072: A linked worktree inherits its trusted checkout's trust"
description: A registered linked worktree of a trusted main checkout is trusted while every trust file it has is byte-identical there, so files only the checkout has no longer leave a fresh worktree untrusted.
tags: [spec, adr, config, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0072: A linked worktree inherits its trusted checkout's trust

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amended by**: [ADR-0097](0097-draw-before-trust.md) · [ADR-0131](0131-skills-are-trusted-by-name.md)
**Amends**: [ADR-0017](0017-project-trust-store.md) · [ADR-0028](0028-worktree-plugin.md) · [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)

## Context

Trust is bound to a root and a digest of every `.servo.json` and `SKILL.md`
below it ([ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)).
A linked worktree was a project of its own, and Servo copied the source's grant
to a worktree it created only when the two digests were equal.

A checkout usually holds trust files git does not: a skill inside an installed
dependency is enough. A fresh worktree never has them, so its digest differs and
it starts untrusted. In Servo's own repository this was every worktree. A
worktree made with `git worktree add` got no decision at all.

## Decision

A directory with no matching grant of its own is trusted when all of these hold:

- it is a linked worktree that its repository lists, not only a directory with a
  `.git` file that points there;
- the repository's main checkout is trusted for its current content;
- every `.servo.json`, `SKILL.md`, and agent definition
  ([ADR-0056](0056-subagents-are-background-jobs.md)) below the worktree is, at the
  same path, one of the files in the main checkout's digest, with the same bytes.

The answer is worked out each time trust is asked about and is never stored, so
revoking the checkout, or changing a trust file in either place, ends it at once.
The bytes compared are the ones each digest was made of. A checkout that cannot
be read lends nothing, and the worktree is asked about on its own. git records no
main checkout for a repository with a separate git directory, so nothing is
inherited there.
`servo trust revoke` in such a worktree says where the trust comes from, because
it has no grant of its own to remove.

When a worktree of a trusted checkout does not qualify, Servo says why, naming
the file: in the terminal's trust question, in the refusal of a headless run, in
`servo trust status`, and as a warning on a session in a worktree it has just
made.

Servo still grants a new worktree the source's trust when the digests are equal
and inheritance does not reach it, which is the case of a worktree made from a
trusted worktree of an untrusted checkout.

Restrictions that exist only in the main checkout do not apply in a worktree that
lacks the file. A worktree holds what its branch holds, and that is accepted.

A worktree that qualifies also has the checkout's approvals of project MCP
servers, so an approved server starts there without being approved again. A
relative `command` or `cwd` is matched as it anchors in the checkout, and runs as
it anchors in the worktree. Approving a server in such a worktree grants the
worktree for itself and records the approval there, and it keeps the checkout's
approvals for as long as it qualifies. Nothing travels back to the checkout.
The host marks which approvals are inherited, and only those are matched as they
anchor in the checkout: an approval a worktree was given itself is for what runs
there.

## Alternatives Considered

### Leave ignored files out of the fingerprint
- **Pros**: fixes the common cause and keeps worktrees separate.
- **Why rejected**: an ignored `.servo.json` or `SKILL.md` still loads
  ([ADR-0065](0065-trust-walk-skips-linked-worktrees.md)).

### Require equal digests and ask for each worktree
- **Why rejected**: the person already reviewed every file the worktree would
  load.

### Store a grant when a worktree qualifies
- **Why rejected**: it would outlive a revoke of the checkout it came from.

## Consequences

- **Easier**: a fresh worktree of a trusted project is trusted, whoever made it.
- **Unchanged**: a worktree that installs a dependency shipping a `SKILL.md` the
  main checkout lacks is untrusted until granted, as its content changed.
- **Harder**: a trust decision in a worktree of a granted checkout walks that
  checkout too.
- A script that a project file names, such as a hook, runs as the worktree's
  branch has it, as it does after a branch switch in the main checkout.
- An approval covers a server's definition, not the files it runs. A worktree
  made from someone else's branch runs that branch's copy of any in-repository
  script an approved server names, as long as the trust files match. The owner
  accepted this.

## Related

[Tech spec: Configuration](../tech/config.md) · [ADR-0065](0065-trust-walk-skips-linked-worktrees.md)
