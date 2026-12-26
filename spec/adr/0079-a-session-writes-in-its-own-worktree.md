---
type: Architecture Decision Record
title: "ADR-0079: A session writes in its own worktree under the Servo home"
description: The macos executor's deny of the Servo home excepts the session's workspace when it is in a linked worktree under the home's worktrees directory, so the default worktree.root works under the sandbox.
tags: [spec, adr, sandbox, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0079: A session writes in its own worktree under the Servo home

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amends**: [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0028](0028-worktree-plugin.md)
**Amended by**: [ADR-0080](0080-a-directory-that-became-a-link-is-refused.md) · [ADR-0106](0106-a-chat-is-a-session-in-a-folder-of-its-own.md)

## Context

`worktree.root` defaults to `<SERVO_HOME>/worktrees`
([ADR-0028](0028-worktree-plugin.md)). The `macos` executor allows writes to the
workspace and then denies them to the whole Servo home, which holds host-owned
state ([ADR-0015](0015-macos-containment-policy-and-egress.md)). In a seatbelt
profile the later rule wins, so a session in a worktree at the default location
could write nothing in it. This was so from 0.11.0, and `sandbox.mode` defaults
to `macos`.

## Decision

The deny of the Servo home excepts the session's workspace when the workspace is
in a linked worktree strictly below `<SERVO_HOME>/worktrees`. A linked worktree
is what ADR-0015 already requires before it opens git history: the repository
points back at it. The directory name is `WORKTREES_DIR` in the SDK, which the
`worktree` and `sandbox` plugins share.

The exception is part of the deny (`require-not`), not an allow after it, so
every other rule about the workspace still holds: protected and `read_deny`
paths, git metadata, and `.servo.json`.

It applies only when the session's recorded directory is its own resolved path.
The pin on a workspace stops that session's commands from swapping it for a link,
but a session rooted higher up can swap a directory that another session started
in, and a resume would follow the link into another worktree.

## Alternatives Considered

### Move the default root out of the Servo home

- **Why rejected:** it keeps "nothing in the Servo home is writable but scratch",
  but every existing worktree would stay unwritable, and `/worktree rm` would
  refuse it as outside the root, unless the old root were handled too. It also
  changes a documented default.

### Except the whole `worktrees` directory

- **Why rejected:** one rule, but a session could then write every other
  session's checkout.

### Allow the workspace after the deny

- **Why rejected:** a later allow also lifts every earlier rule about a path
  inside the worktree.

### Except a linked worktree anywhere in the Servo home

- **Why rejected:** it would cover a custom `worktree.root` there, but widens the
  exception from one named directory to the whole home.

## Consequences

- **Easier:** worktrees at the default location work under the sandbox, the ones
  already made included.
- **Harder:** the Servo home has a second writable place besides the session's
  `tmp/`.
- A `worktree.root` set elsewhere inside the Servo home stays read-only to
  sandboxed commands.
- A resumed session still follows a link left in its recorded path to somewhere
  outside the Servo home, in a worktree as in any checkout. Closing that means
  refusing the resume, decided in [ADR-0080](0080-a-directory-that-became-a-link-is-refused.md).

## Related

[ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0028](0028-worktree-plugin.md)
