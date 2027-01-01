---
type: Architecture Decision Record
title: "ADR-0183: Nothing in the Mac app is see-through"
description: The Mac app's windows, sidebar, menus, and dialogs are solid. The plugin for Liquid Glass and the setting for how solid the window is are gone.
tags: [spec, adr, desktop]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0183: Nothing in the Mac app is see-through

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0150](0150-the-mac-app-is-a-tauri-app.md)

## Context

The main window let the desktop through a blur, its menus and groups of buttons were drawn as glass, and a setting said how solid the window was. ADR-0150 took the glass from a plugin that calls a private interface of Apple's. The owner reviewed a new look with fewer boxes, flat buttons, and two grounds, approved it, and asked for "no more glass, remove the window transparency altogether".

## Decision

1. **Every window, sidebar, menu, and dialog has a solid ground.** The quick window stays clear only around its own shape.
2. **The plugin `tauri-plugin-liquid-glass` and the system's blur are gone**, and no private interface draws glass.
3. **How solid the window is can't be set.** A value that an earlier version kept is ignored.
4. **The message field keeps its gradient and lit edge**, which are drawn over its solid ground.

## Alternatives Considered

- **Keep the setting, with solid as its start.** Nobody loses a look that they chose. Every color has to be legible over any desktop, and each new screen checked twice.
- **Keep glass for menus alone.** It is closer to macOS 26. Over a solid page it shows next to nothing, which is why Servo drew it itself.

## Consequences

- A color is the same on every desktop, so its contrast can be measured once.
- A macOS update can't break the glass any more, one of ADR-0150's reasons to look at this again.
- The app looks less like Apple's own on macOS 26. The owner accepts that.
- `Reduce transparency` has nothing left to change.

## Related

[Mac app](../tech/mac-app.md#how-it-looks-and-moves) · [ADR-0150](0150-the-mac-app-is-a-tauri-app.md)
