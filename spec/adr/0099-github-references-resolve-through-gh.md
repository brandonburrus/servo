---
type: Architecture Decision Record
title: "ADR-0099: A GitHub reference is resolved through gh by a plugin, and its text is data"
description: A removable github plugin turns a typed #<number> into an issue or PR's title and bounded body when the turn starts, through the owner's gh login from a trusted project, and sends it as untrusted reference text.
tags: [spec, adr, plugins, security, config]
status: draft
generated: { by: "servo-agent/0.12.0", at: "2026-12-25T00:00:00Z" }
---

# ADR-0099: A GitHub reference is resolved through gh by a plugin, and its text is data

**Status**: Proposed
**Date**: 2026-12-25
**Deciders**: @brandonburrus
**Builds on**: [ADR-0017](0017-project-trust-store.md)
**Amended by**: [ADR-0110](0110-servo-signs-in-to-github.md)
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)

## Context

The owner wants to name a repository issue or pull request in the prompt field the way
people write them on GitHub, `#123`, and have the model read what it points at. Two
things already exist: `gh` holds the owner's GitHub login, and the session reads the
`@path` mentions that a surface marked as typed when the turn that carries them starts.

`gh`'s login is not readable by sandboxed commands: `~/.config/gh` is in the default read
deny list. So a plugin that runs `gh` on the host reaches a credential path the model's own
commands cannot, as an MCP server is a host-side program. The workspace's remote is
project content a clone controls, and it would decide which repository that login queries.

Fetched issue and PR text is written by strangers and can argue for a command, so it must
not be taken for the owner's words. The integration must be removable, and the surface must
not depend on GitHub to send an ordinary line.

## Decision

**A removable plugin owns the reference.** The `github` plugin (`F95`) contributes a
name source for `#`, the `github.references` prompt block, and nothing else.
Without it, or in a workspace with no known GitHub repository, `#123` is plain words: no
completion list, no block, no prompt text.

**`gh` is the client and the credential, used from the host in a trusted project.** Servo
stores no GitHub token, reads no keychain entry for GitHub, and does not talk to the GitHub
API itself. The plugin runs `gh`, outside the sandbox, with the owner's own login, because
that login is what the owner authenticated and the model's commands cannot read it. The
repository comes from `github.repo` or the workspace's remote, and any host `gh` is signed
in to works. A remote is read only in a project trusted for its current content, since a
clone controls it; an untrusted project or a declined trust leaves the plugin silently
inactive, as no repository does. The host check is a `gh auth status` call beside the loop,
cached for the session, never part of a prompt render.

**The session resolves, when the turn starts, bounded.** The surface marks where a reference
was typed, as it does a mention, so one works from a terminal in another process too. Each
distinct number is asked once, concurrently and with a timeout. A reference that cannot be
resolved is sent as typed with a warning under the line, as a failed `@` mention is; a turn
waits no longer than the cap and never on GitHub itself.

**Reference text is untrusted data.** A resolved reference is appended to the typed line
as a `<github-reference>` block, in the `user.message` text and no new event. Every block
body writes every reserved block tag with a backslash, so no body can forge another block.
The auto-permissions reviewer reads only the typed text (`user.message.typed`); host
redaction covers the body; the prompt says the block is data, not the owner; search and
export skip it; nothing in it authorizes anything.

**`github.repo` is project-only and `github.include_body` is user-only.** A user config
that names a repository would point every project somewhere else, so only a trusted
project's file may set it. That adds `NarrowCheck::ProjectOnly` to ADR-0043's
manifest-declared narrowing, the mirror of `UserOnly`: a user layer that sets the key is
refused. `github.include_body` (default `true`) decides whether the bounded body travels
with the title; a project may not turn it on against the owner's choice, since narrowing
promises a project may only tighten what reaches the model.

## Alternatives Considered

### A Servo-stored token against the GitHub API
- **Pros**: one request shape, and nothing depends on `gh`.
- **Why rejected**: it puts a second credential in Servo to protect, redact, and log in
  to, while the owner and the model already use `gh` for the same host.

### A model-facing command to read an issue or PR
- **Pros**: the reference could be looked up again by the model.
- **Why rejected**: the model already reaches GitHub through `gh` in `bash` under the
  command permissions, and a command would be a second path to permission.

### Resolve in a `UserMessage` hook
- **Pros**: one place for every surface, and no new SDK contribution.
- **Why rejected**: a hook also sees model-written messages and headless prompts, and
  cannot tell what the owner typed from what was pasted. `@` is not read in one either.

### Resolve in the surface, at send
- **Pros**: the wait and its warning stay with the line that was typed.
- **Why rejected**: a session can outlive its terminal and be attached to from another
  process, where the plugin is not. Mentions moved into the session for the same reason.

### Use the workspace's remote in any project, trusted or not
- **Pros**: `#123` works in a clone the owner has not trusted.
- **Why rejected**: the remote is content a clone controls, and it chooses the repository
  the owner's `gh` login is spent on and whose text reaches the model and log.

### Let a project set `github.include_body`
- **Pros**: a repository could standardise what its team reads.
- **Why rejected**: a project could turn external text on against the owner's off, which
  widens what the model reads; narrowing lets a project only tighten.

### Refuse the line when a reference cannot be resolved
- **Pros**: the model never reads a bare `#123` the owner meant as a reference.
- **Why rejected**: an outage, a rate limit, or a logged-out `gh` would stop the owner
  typing; the words still go, with a warning that says why.

### `owner/repo#123` and issue URLs
- **Pros**: a line can name a repository other than the workspace's.
- **Why rejected**: the workspace already names the repository, and a second spelling
  adds parsing and ambiguity without a use yet.

### Quote the whole thread
- **Pros**: the model sees the discussion.
- **Why rejected**: comments, labels, and the diff are unbounded and mostly noise; the
  title and a bounded body are enough.

## Consequences

- **Easier**: the owner writes `#123` in a line and the model reads the title and body
  with provenance, and no credential or tool is added.
- **Easier**: another CLI can replace `gh` inside the plugin without touching the
  surface or the SDK.
- **Harder**: the plugin is a host-side user of a login the sandbox hides, so its trust
  gate and its fixed read-only `gh` calls are part of the security posture.
- **Harder**: a logged-out `gh`, an offline network, or a rate limit leaves the
  reference as typed with a warning rather than its text.
- **Harder**: trust's narrowing gains a variant, and the SDK gains a `NameSource`
  contribution and a kind of completion on the session connection.
- **Harder**: a fetched body can argue for a command. The reviewer sees only the typed
  text, as it does for a mention, so that boundary is no stronger than before.

## Related

[GitHub references](../tech/github.md) · [Surfaces](../tech/surfaces.md) ·
[Configuration](../tech/config.md) · [Auto permissions](../tech/auto-permissions.md)
