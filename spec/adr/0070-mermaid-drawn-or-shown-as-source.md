---
type: Architecture Decision Record
title: "ADR-0070: A mermaid diagram is drawn only when every label survives"
description: The TUI draws mermaid fences with vt-mermaid, pinned to one version, and shows the source wherever the drawing would lose a label.
tags: [spec, adr, tui]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0070: A mermaid diagram is drawn only when every label survives

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amended by**: [ADR-0137](0137-servo-draws-the-kinds-the-renderer-does-not.md), [ADR-0148](0148-a-label-without-room-is-listed.md)

## Context

Models answer with `mermaid` fences, which a terminal shows as source. Drawing
them helps only if the drawing can be trusted: a diagram that silently drops an
edge label says something its author did not. `vt-mermaid` draws in box
characters, but drops a label it finds no room for without a mark. The diagram in
[the architecture overview](../ARCHITECTURE.md) loses two labels at 80 columns.

## Decision

**`servo-agent-tui` draws a closed `mermaid` fence with `vt-mermaid`**, and shows
the fence's source when any of these holds:

- the diagram does not parse, is of a kind not drawn, or does not fit the width
- the renderer's `measure` report lists a label or shape it could not place
- a label was cut and marked `⋯`
- a text at the end of a class diagram's relation is not drawn. The renderer
  drops one without a mark and `measure` does not check them, so the diagram is
  drawn again with a marker in each one's place
- the fence is still open, or the renderer panics

`measure` does not cover sequence diagrams, gantt charts, git graphs, or
timelines. The cut mark is their only guard. In trials a sequence diagram wraps
its text and loses none, and the other three mark what they cut.

**The version is pinned exactly** (`=0.6.1`), with its `measure` feature. The
report is hidden from the crate's documentation, so no release promises it. An
upgrade is a deliberate change that reruns the tests in
`plugins/tui/src/diagram/tests.rs`.

A node's `click` address comes from the model and is not linked.

## Alternatives considered

### Draw whatever the renderer returns
- **Pros**: more diagrams drawn.
- **Cons**: a lost label cannot be seen from the drawing.
- **Why rejected**: a wrong diagram is worse than its source.

### Compare the drawn text with the labels in the source
- **Pros**: no hidden feature, and no exact pin.
- **Cons**: needs a second mermaid parser, and wrapped labels do not match as
  text.
- **Why rejected**: the renderer already knows what it failed to place.

### Render images through a terminal graphics protocol
- **Pros**: the picture mermaid itself would draw.
- **Cons**: needs a JavaScript renderer and a terminal that shows images.
- **Why rejected**: two large dependencies for one kind of fence.

## Consequences

- **Easier**: a diagram in a reply reads as a diagram, with no setting.
- **Harder**: a wide diagram shows as source in a narrow terminal, and resizing
  changes which is shown.
- Two crates are added, both MIT: `vt-mermaid` and `vt-canvas`.

## Related

[Design: Markdown](../DESIGN.md) · [Tech spec: Surfaces](../tech/surfaces.md)
