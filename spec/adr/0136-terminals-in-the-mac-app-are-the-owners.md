---
type: Architecture Decision Record
title: "ADR-0136: Terminals in the Mac app are the owner's, and Servo sees nothing of them"
description: The Mac app runs the owner's own login shells in its panel, outside Servo and its sandbox, and only what the owner attaches reaches a session.
tags: [spec, adr, desktop, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0136: Terminals in the Mac app are the owner's, and Servo sees nothing of them

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md)

## Context

The [Mac app](../tech/mac-app.md) had no terminal: a `!` line runs one command, and a button opens the folder in Terminal. The owner asked for
one in the side panel, with several at once. A terminal is a shell with everything the owner may do, their keys and logins included, next to
a model that may do much less. What passes between the two has to be settled before it is built.

## Decision

1. **The app runs the shell itself**, as the owner's login shell in the session's folder. It is no job, no `!` command, and no process of Servo's.
2. **It has no sandbox and no permission rules**, just as in any terminal app.
3. **Servo sees nothing of it.** There is no call, event, or log record about a terminal, so no session can read one, type in one, or know that it is there.
4. **Only the owner carries text over**, by attaching a command's output or selected lines to a message, which is redacted as any message is.
5. **A terminal belongs to a session in the app, and not to its record.** It goes on while other sessions are in view, ends with the app, and is never stored.

## Alternatives Considered

- **Shells in `servo rpc`.** The web interface and the Linux app could have them too, also over SSH. But whoever reaches that connection would then hold a shell without
  a sandbox, and the process that has to stay small would carry terminals.
- **A shell that the model can read or type in.** It could help with what is on screen. It would also reach the owner's keys and get around the sandbox, and `bash` and
  jobs are there for the model's own commands.
- **The sandbox around it.** The owner's own work, such as `git push` or `ssh`, would fail for no gain, since the owner is the one who types.
- **Only `Open in Terminal`.** Nothing to build. The owner wants to stay in one window.

## Consequences

- The app needs a terminal view, most likely a library, which the owner approves first.
- A program in a terminal prints whatever it likes, so the view must not let output reach the clipboard, open links, or answer for the owner.
- A command that the model talks the owner into pasting there has no guard. This is so in any terminal, and Servo offers no button that pastes a command into one.
- The web interface and the Linux app have no terminal from this.

## Related

- [Mac app](../tech/mac-app.md#terminals), `F66`
