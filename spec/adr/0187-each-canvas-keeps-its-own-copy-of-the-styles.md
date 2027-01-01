---
type: Architecture Decision Record
title: "ADR-0187: Each canvas keeps its own copy of the styles"
description: A page that the model shows looks like the app by default. It gets a copy of the styles that it keeps, and its diagrams are drawn by the app and kept with it.
tags: [spec, adr, desktop, web]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0187: Each canvas keeps its own copy of the styles

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Relates to**: [ADR-0182](0182-a-plugin-s-canvas-is-a-page-with-actions.md), [ADR-0070](0070-mermaid-drawn-or-shown-as-source.md)

## Context

A canvas began as an empty page, so each looked different and the model wrote CSS for every one. The owner wants them to look like the app by
default, with its diagrams and charts, and wants a canvas to stay as it is when the app changes later.

## Decision

1. **A page that the model shows gets Servo's styles**: plain tags, a few classes, icons, colors for light and dark, and cut-down fonts. They are
   in a cascade layer, so any rule of the page wins. `--plain` leaves them out.
2. **Each canvas has a copy**, made when it is first shown and kept in its folder. A page that replaces it uses the same copy.
3. **The page of a plugin gets nothing by itself.** Its author writes the styles beside it with `canvas style`, where they are a file like any
   other. Canvases made for Copilot, and pages from a server, stay as they were.
4. **The app draws `<pre class="mermaid">`** of a page that has the styles, with its own engine and in the colors of that copy. The drawing is kept
   with the canvas, so another version of the engine changes nothing that is there.

## Alternatives Considered

- **One set of styles in the frame, for all canvases.** Nothing to copy, and each change of the app would change, and now and then break, every
  canvas there is.
- **Put the styles into the HTML file.** The model would read 80 KB of CSS and fonts with a page, and the lines of its errors would be wrong.
- **Mermaid in the page.** 3 MB for each canvas, and its own look. The app has the engine already.
- **A library of components with scripts.** HTML has a switch, a dialog, and details by now, and scripts are what breaks.

## Consequences

- A class that a later version adds is missing in a canvas that is older. `canvas style <name>` prints what one has.
- A canvas in the folder of a session takes about 80 KB more.
- An app that changes its look leaves older canvases in the old one, which is what was asked for.
