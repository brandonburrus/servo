---
type: Architecture Decision Record
title: "ADR-0043: Project trust is bound to project content, and hosts enforce manifest-declared narrowing"
description: Trust records a root's content digest and no longer survives edits or a worktree with different content; plugins declare narrow-only keys and bash limits become narrow-only; an unpriced model under a cost cap fails closed.
tags: [spec, adr, config, security]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T00:00:00Z" }
---

# ADR-0043: Project trust is bound to project content, and hosts enforce manifest-declared narrowing

**Status**: Accepted
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amended by**: [ADR-0056](0056-subagents-are-background-jobs.md) · [ADR-0065](0065-trust-walk-skips-linked-worktrees.md) · [ADR-0072](0072-linked-worktrees-inherit-trust.md) · [ADR-0097](0097-draw-before-trust.md) · [ADR-0098](0098-a-workflow-is-a-folder-that-servo-runs.md) · [ADR-0099](0099-github-references-resolve-through-gh.md) · [ADR-0105](0105-trust-covers-whole-skills.md) · [ADR-0109](0109-an-edit-in-an-app-keeps-trust.md) · [ADR-0124](0124-reflection-edits-memory-and-proposes-the-rest.md) · [ADR-0131](0131-skills-are-trusted-by-name.md) · [ADR-0134](0134-a-start-checks-the-files-it-knows-first.md) · [ADR-0171](0171-trust-opens-files-it-does-not-cover.md)
**Amends**: [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0017](0017-project-trust-store.md) · [ADR-0028](0028-worktree-plugin.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md)

## Context

[ADR-0017](0017-project-trust-store.md) keyed trust to a canonical project root.
The model's `bash` tool can write git index entries, objects, and refs, so it
could stage a `.servo.json` without writing that path, and the host would write
it out later on a checkout, reset, pull, or worktree creation. Trust is about
the project content the person reviewed, not only the path they opened.

[ADR-0029](0029-publish-the-budgeting-plugin.md) hard-coded the `budgeting`
plugin id and four limit names in core's config merge to make a project only
tighten caps. A fifth limit would silently miss that protection, and an
SDK-only plugin could not declare the same guarantee for its own limits.
Core also let project config raise `bash` timeouts and inline output limits,
and let a project choose an unpriced model under an active cost cap so the cap
counted nothing with only a warning.

## Decision

### Trust identity includes project content

A trust identity is a canonical local project root plus a SHA-256 digest of
that project's trust-relevant content. The digest covers every `.servo.json`
and every `SKILL.md` below the root, and since
[ADR-0056](0056-subagents-are-background-jobs.md) every agent definition, excluding `.git`
directories, and hashes
each sorted relative path and its exact bytes, each length-prefixed, under the
domain separator `servo-project-content-v1\0`. Symlinks are followed with cycle detection, a
walk of more than 100,000 directories fails closed, and any unreadable entry
fails closed. The root path itself is not hashed, so two checkouts with
identical relevant content have the same digest (a worktree can inherit trust);
changing a config or project skill changes it.

`$SERVO_HOME/trust.json` is schema version 2:

```json
{"version":2,"trusted":[{"root":"/canonical/path","content_sha256":"<64 lowercase hex>"}],"approvals":[{"root":"/canonical/path","plugin":"mcp","entry":"server","definition_sha256":"<64 lowercase hex>"}]}
```

The optional `approvals` list is omitted when empty; each entry is unique by
`(root, plugin, entry)` and sorted, its root must have a grant in `trusted`, its
plugin and entry names must be valid, and its digest must be 64 lowercase hex.
Entries are unique by root and sorted by root. Unknown fields (including in an
approval), malformed digests, relative roots, invalid approval names, unapproved
roots, and other versions are refused. Approvals are per-plugin-entry
commitments to an exact effective definition; granting trust retains them and
revoking trust removes the root's approvals, while an approval is valid only
while the root is trusted for its current content. Any definition change changes
its digest. A version 1 store is
read without error but grants nothing until the user grants each project again;
it is not silently upgraded. Writes remain atomic under an exclusive lock,
owner-only (`0600`), with the parent directory synced.

Every trust decision re-resolves the current content. An untrusted prompt
re-resolves at answer time and refuses a grant if content changed while the
question was open. `servo trust grant` records the current digest and `revoke`
removes the root and its approvals; changing the content makes existing approvals
unusable until the project is trusted again for the new content, and even then a
changed plugin definition needs fresh approval. `servo trust status --json` keeps its `{"root","trusted"}`
shape.

When Servo creates a worktree it copies the source's grant only if the source
is trusted and the new worktree's digest equals the source's; otherwise it
revokes the root rather than carrying trust. Removing a worktree revokes it.
Editing one of these files in a trusted checkout, or pulling or
checking out such a change, makes the project untrusted again.

### Manifest-declared narrowing

`Manifest` gains `narrow: &'static [NarrowRule]` (default empty), built with
`Manifest::with_narrow`. Each rule names a key relative to the plugin's settings
block and a comparator:

- `Limit`: the key is a numeric cap. A project layer may add it when unset or
  non-numeric, or set a value no greater than the effective number; raising it,
  replacing the parent object with a non-object, or erasing a numeric effective
  limit with `null` or another non-number is a config error.
- `DefaultOn`: the key defaults to on when unset, null, or non-boolean. A
  project layer may set it true or null, but setting it false while the
  effective value is on is a config error.

Core enforces these rules over each layer the host parsed, for every installed
manifest including a disabled plugin, before registration. It merges user
layers first, compares each project layer against the effective result so far
(a nearer project file can only tighten a farther one), and exempts `-c`
overrides as the person's own command line. Errors name the project file and
key with a hint to move the setting to user config. Core no longer knows the
`budgeting` id or its key names. The budgeting manifest declares `Limit` rules
for `limits.turns`, `limits.requests`, `limits.tokens`, and `limits.cost`, and a
`DefaultOn` rule for `predictive_stopping`.

### Bash limits are narrow-only

Project layers may lower or keep the effective `bash.default_timeout_s`,
`bash.max_timeout_s`, `bash.inline_output_bytes`, and
`bash.inline_output_lines`, and may not raise them; comparisons include user
config, defaults, and earlier project layers, and `-c` remains exempt.
`bash.env_strip` stays user-only. A project's non-numeric value still fails
shape validation.

### An unpriced model under a cost cap fails closed

With `budgeting.limits.cost` set, the budgeting plugin stops at turn start and
before sending a request when the session's model has no known price (neither
explicit `providers.<id>.models.<model>.pricing` nor the catalog), or when no
model is known. The reason starts `budget cannot be checked:` and names the
provider/model when one is known; the CLI hint says to price the model or
remove the cost limit before resuming. An explicitly priced zero-cost model is
priced and allowed. Without a cost limit, an unpriced model still runs with
turn, request, and token limits; an unpriced model is no longer merely warned
about under a cost cap.

## Alternatives Considered

- **Hash only the top-level `.servo.json`:** a project `SKILL.md` is model-facing
  instructions too, and plugins can read project skills, so both are covered.
- **Include the project root in the digest:** then identical worktree content
  could never inherit a grant, which ADR-0028 explicitly relies on.
- **Keep trust per root and only invalidate on observed writes:** the sandbox
  never sees git-object writes, so detection at use time is the only reliable
  boundary.
- **A user opt-in to allow unpriced models:** an opt-in would be another
  project-relevant safety switch with no proven need; failing closed with a
  clear hint is simpler and matches the log-unreadable fail-closed rule.

## Consequences

- **Easier:** trust decisions match what the person reviewed even after git
  plumbing, pull, reset, or checkout writes project files; plugin authors get
  the same narrowing guarantee core gave budgeting.
- **Harder:** every trust check walks the project tree to hash `.servo.json` and
  `SKILL.md` files, so very large trees cost a directory walk; edits to project
  configs or skills require a fresh grant; existing v1 grants must be re-granted.
  A session with an active cost cap refuses to run until its model is priced or
  the cap is removed.
