---
type: Architecture Decision Record
title: "ADR-0136: Servo draws the mermaid kinds that the renderer does not"
description: Ten kinds are drawn by the terminal crate, and requirement and C4 diagrams are written as a kind that vt-mermaid lays out.
tags: [spec, adr, tui]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0136: Servo draws the mermaid kinds that the renderer does not

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0070](0070-mermaid-drawn-or-shown-as-source.md)

## Context

`vt-mermaid` draws ten kinds of diagram. A reply with any other kind showed its source,
and the owner asked for the twelve that models use: pie, mindmap, user journey,
requirement, quadrant, Sankey, XY, packet, kanban, radar, treemap, and C4.

## Decision

1. **`plugins/tui/src/diagram/kinds/` reads and draws them**, in the terminal crate and
   with no new dependency.
2. **Reading is strict.** A line that a kind does not know, or a text with no place,
   leaves the source, as ADR-0070 decides for the rest.
3. **A kind takes the form that reads best in cells**, not the one of mermaid's picture.
   A pie is one bar, a Sankey diagram a list of flows, and a radar chart a row for each
   axis. The owner approved each form from a mock.
4. **Requirement and C4 diagrams are laid out by `vt-mermaid`**, written as a class
   diagram and a flowchart. Each text goes in as a run of a private-use letter and comes
   back as the text, so no text can mean something to the other kind, and one that is
   not drawn whole is noticed.

## Alternatives considered

### Another renderer beside `vt-mermaid`
- **Pros**: less code of our own.
- **Cons**: a second look, and no way to know what it left out.
- **Why rejected**: the guard of ADR-0070 needs to know that.

### Add the kinds to `vt-mermaid`
- **Pros**: others have them too.
- **Cons**: their release decides ours, and their forms may not be the approved ones.
- **Why rejected**: the owner wanted them now. It stays possible.

## Consequences

- **Easier**: every kind that models commonly write is drawn.
- **Harder**: Servo follows changes of mermaid's syntax for twelve kinds. One that it
  does not know shows as source.

## Related

[Design: Markdown](../DESIGN.md) · [Tech spec: Surfaces](../tech/surfaces.md)
