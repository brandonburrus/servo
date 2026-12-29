---
type: Architecture Decision Record
title: "ADR-0148: A diagram's label with no room beside its line is listed under the drawing"
description: Where a mermaid diagram's labels do not fit, its lines have numbers and the texts are listed below, in place of showing the source.
tags: [spec, adr, tui]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-29T00:00:00Z" }
---

# ADR-0148: A diagram's label with no room beside its line is listed under the drawing

**Status**: Accepted
**Date**: 2026-12-29
**Deciders**: @brandonburrus
**Amends**: [ADR-0070](0070-mermaid-drawn-or-shown-as-source.md)

## Context

ADR-0070 shows a diagram's source when one label finds no room. Models write diagrams
where that is common: a state with six ways out, each with a few words, or a line from a
node to itself. A wider terminal does not help, because the renderer finds no room for the
label of such a line at any width. The owner met two of them in one reply, a state diagram
and a sequence diagram, and saw code for both.

## Decision

1. **When a label does not fit, each label beside a line becomes a number**, `(1)`, and the
   texts are listed under the drawing. One of four columns or fewer, such as `Yes`, stays.
   This is for flowcharts, state, class, entity relationship, and block diagrams.
2. **A line with no room for its number is named by its ends** in the list:
   `(3) running → running: next step starts`.
3. **In a sequence diagram only the title of a frame is listed**, and only one that is cut.
   Messages wrap, so they never need it.
4. **A drawing still leaves nothing out.** Each number is looked for in the drawing, and
   where one cannot be accounted for the source is shown, as ADR-0070 has it.
5. **Names and marks that a sequence diagram's grammar misreads are hidden from it.** A
   participant may be called `Opt`, and a message may hold `#` or `;`.

## Alternatives considered

### Put each label in the layout as a node of its own
- **Pros**: the words stay on the lines.
- **Cons**: the state diagram above took 90 rows, with lines crossing all over.
- **Why rejected**: it is harder to read than the source.

### Number only the labels that do not fit
- **Pros**: more words on the lines.
- **Cons**: each round of numbers moves the layout, and other labels lose their room.
- **Why rejected**: more drawings for a mix of two forms, and a wider, more tangled one.

### Leave out a label that does not fit
- **Why rejected**: ADR-0070 already says why. The drawing says something its author did not.

## Consequences

- **Easier**: a crowded diagram is drawn, and more compact than with its words.
- **Harder**: reading a numbered line takes a look at the list.
- Servo finds the labels in the source by itself. Where it misses one, the source is shown.

## Related

[Design: Markdown](../DESIGN.md) · [Tech spec: Surfaces](../tech/surfaces.md)
