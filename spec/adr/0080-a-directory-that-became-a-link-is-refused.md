---
type: Architecture Decision Record
title: "ADR-0080: A session directory that became a link is refused under the sandbox"
description: The macos executor is not created for a workspace that resolves anywhere but where the host recorded it, links in the root directory aside, so a planted link cannot widen what a resumed session writes.
tags: [spec, adr, sandbox, resume]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0080: A session directory that became a link is refused under the sandbox

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amends**: [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0079](0079-a-session-writes-in-its-own-worktree.md)

## Context

A session records its directory resolved. The `macos` executor resolves the
workspace again each time it is created, on a resume or a reload, and lets
commands write the result. The profile keeps a session's own commands from moving
its workspace, but a session rooted higher up can replace that directory, or a
folder above it, with a link. The next executor followed the link and granted
writes wherever it led, outside the project included.

## Decision

The `macos` executor is not created, and reports no posture, when the workspace
resolves anywhere but where it was recorded. Links in the root directory
(`/tmp`, `/var`, `/etc`) are followed first: no command can make or change them.

The comparison is made on the same resolution the profile's rules name, so a link
swapped in between two looks cannot pass. It applies to every way an executor is
made, so a resume, a reload, and a child session are covered alike.

An executor already made needs no second check. Its rules name where the
directory was, and the kernel judges a write by where it lands, so a link made
during a session leads that session's commands nowhere.

## Alternatives Considered

### Open the session with nothing in it writable

- **Why rejected:** commands would fail one at a time with "Operation not
  permitted", and nothing would say why.

### Check in the host when it resumes

- **Why rejected:** it covers one of the paths that make an executor, and the
  executor would resolve the directory a second time, after the check.

### Stop sessions from replacing directories below their workspace

- **Why rejected:** a session cannot know where other sessions were started, so
  it would have to pin every directory it holds.

## Consequences

- **Easier:** a link left in a session's path cannot widen what that session
  writes when it comes back.
- **Harder:** a project moved and linked from its old place cannot be resumed
  there under the sandbox. A new session can be started where it is now, without
  the old conversation.
- A host must give the `macos` executor a resolved workspace, links in the root
  directory aside. The `servo` binary records every session that way.
- The host still reads configuration from where the link leads before the
  executor refuses. Project trust gates it, and nothing from it is run.
- With `sandbox.mode` `none` nothing is checked: there is no containment for a
  link to get around.

## Related

[ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0079](0079-a-session-writes-in-its-own-worktree.md)
