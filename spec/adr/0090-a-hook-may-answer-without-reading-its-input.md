---
type: Architecture Decision Record
title: "ADR-0090: A hook may answer without reading its input"
description: A command handler that exits before Servo has written the event to its stdin is judged by its exit code and output like any other, so a block or a deny no longer depends on timing.
tags: [spec, adr, hooks, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0090: A hook may answer without reading its input

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0040](0040-user-hooks-and-mcp-elicitation.md)

## Context

[ADR-0040](0040-user-hooks-and-mcp-elicitation.md) made a closed stdin a handler error, and an error is never an answer. A
handler that always answers the same has no reason to read the event. When it exited first, Servo's write failed, and a
`block` or a `deny` that it had printed was dropped: the command ran, or the question went on to the owner or the headless
policy.

Whether that happened depended on timing. An event is usually smaller than a pipe's buffer, so writing one that nobody reads
succeeds as long as the handler has not exited yet. Servo therefore cannot know whether an event was read. A test with such a
handler failed at random on Linux, and in none of 360 runs on macOS.

## Decision

A broken pipe while writing the event is not an error. The handler is judged by its exit code and its output, as one that
read everything: exit 0 with a decision is that decision, exit 0 without one is none, exit 2 blocks, and any other exit is a
handler error. Any other failure to write stays a handler error.

This holds for `allow` too. A project's handler still cannot allow a command.

## Alternatives Considered

- **Count only refusals from such a handler.** An `allow` would still be dropped or not by timing, and most would count, as
  before.
- **Keep the error and tell people to read stdin.** A handler that forgets it fails open, now and then, without its author
  seeing why.

## Consequences

- A guard as short as `echo '{"decision":"block"}'` holds every time.
- A handler that stops reading early by mistake, and still exits 0, is no longer reported.

## Revisit When

- An answer has to prove which event it is for.

## Related

[ADR-0040](0040-user-hooks-and-mcp-elicitation.md)
