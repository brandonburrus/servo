---
type: Architecture Decision Record
title: "ADR-0186: Idle sessions move to a new version"
description: After an update a session goes on in the new Servo as soon as it has nothing to do. Its process ends, and a terminal becomes the installed program.
tags: [spec, adr, sessions, updates]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0186: Idle sessions move to a new version

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus

## Context

Each session has a [process of its own](0005-process-per-session.md), which runs from a copy of the program that no update changes. So a
session stayed in the version that it was started with for as long as it was open, which can be weeks. The owner asked that an update
makes a best effort to get every session to the new version.

A process cannot take over another's turn, commands, or jobs. But a session with nothing to do is all in its log.

## Decision

1. **A session moves when it has nothing to do, and never before.** Its process ends and the next one is of the new version. Work, a job,
   and a question that waits keep it where it is.
2. **A file in Servo's home names the newest version**, which hosts look at. Whoever installs a Servo writes it, and a newer Servo that
   starts raises it.
3. **A terminal becomes the installed program**, in the same window, once the person has typed nothing and done nothing for a moment. It
   starts only what came from a release or Cargo, in a folder that no command of the session can write.
4. **Nothing moves to an older version.**

## Alternatives Considered

- **Ending every session at the update.** At once and simple. It interrupts work, which the owner did not ask for.
- **Telling each host through its socket.** No file to look at. An update by Cargo or of the Mac app has nobody who would tell them.
- **Only the session's process moves, and the terminal stays.** Nothing changes on screen. The terminal would speak for an older version,
  and the next protocol number would part the two.
- **Asking in each terminal.** Nobody is surprised. It is a question for every update in every window, about something that loses nothing.

## Consequences

- The named shells and MCP servers of an idle session start anew, as they do when it ended by itself.
- The screen of an idle terminal changes for a moment without anybody asking.
- `servo web` and editors start hosts of their own version until they are started again.

## Related

- [Detached sessions](../tech/detached-sessions.md#moving-to-a-new-version)
