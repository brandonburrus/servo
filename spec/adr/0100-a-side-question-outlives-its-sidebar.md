---
type: Architecture Decision Record
title: "ADR-0100: A side question outlives its sidebar, in memory only"
description: Closing the answer of /btw no longer cancels the question. The terminal keeps the last one in memory and /btw with no question opens it again, while Ctrl+C is what stops it.
tags: [spec, adr, plugins, frontends]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0100: A side question outlives its sidebar, in memory only

**Status**: Accepted
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0032](0032-btw-plugin-and-ephemeral-forks.md)

## Context

[ADR-0032](0032-btw-plugin-and-ephemeral-forks.md) shows the answer of `/btw` in a centred box and
drops both when the box closes. An answer closed too early was gone, and a person had to keep the box
open, and leave the prompt alone, for as long as the model took. The box also hid the part of the
conversation that the question was about.

## Decision

- **The answer is a sidebar** over the right of the transcript, which stays in view beside it. How it
  looks and its keys are in [DESIGN.md](../DESIGN.md#aside-sidebar).
- **`Esc` closes it and the question goes on.** `Ctrl+C` stops a question that is out.
- **The terminal keeps the last side question**, with its answer or failure. `/btw` with no question
  opens it again, and a new question takes its place. It is kept in the terminal's memory only, and
  goes with a session switch or when the terminal is left. The log, the transcript, and the model
  still never have it.
- **The terminal does this by the command's name**, as it does for `/agents`. `FrontendServices::aside`
  keeps its shape, and any other command's answer still goes, with its work, when it is closed: what
  such a command does with no arguments is its own.
- **Lines sent after a side question wait for its answer only while it is on screen.**

## Alternatives Considered

### Keep the last answer in the plugin

- **Why rejected:** the plugin runs in the session's process and hands the answer to the surface as a
  future. It would need a copy of what the surface already holds, and a way to say when it was asked.

### An SDK option that marks an aside as kept

- **Why rejected:** `/btw` is its only caller. It can be added when a second command wants it.

### Store it with the session

- **Why rejected:** a side question leaves nothing behind, which is what sets it apart from a message.

## Consequences

- **Easier:** a person can go on working while the model thinks, and look at the answer twice.
- **Harder:** a question that nobody looks at runs to its end and is paid for. The status row says that
  one is still out. An answer that was not copied is gone once another is asked.

## Related

[ADR-0032](0032-btw-plugin-and-ephemeral-forks.md)
