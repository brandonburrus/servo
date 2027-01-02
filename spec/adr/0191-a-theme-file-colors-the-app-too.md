---
type: Architecture Decision Record
title: "ADR-0191: A theme file colors the desktop app too"
description: The terminal and the desktop app read the same theme files. What only the app shows is under an entry app, and the app chooses its theme for itself, one for light and one for dark.
tags: [spec, adr, config, design]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-02T00:00:00Z" }
---

# ADR-0191: A theme file colors the desktop app too

**Status**: Accepted
**Date**: 2027-01-02
**Deciders**: @brandonburrus
**Amends**: [ADR-0033](0033-themes.md)

## Context

The desktop app had one look for dark and one for light. The owner wants custom themes in it, and decided where they are: in the terminal's theme files, with what is only the app's under `app`. They also asked for more control, such as
another color for each sidebar.

## Decision

1. **The app reads the terminal's theme files**, and those without an `app` entry work in it. What they don't say follows from their page and their roles.
2. **`app` is part of the file's strict format.** The terminal checks it and draws nothing from it, so a mistake shows wherever the file is read first.
3. **The parts of the window have colors of their own**: the left sidebar, the side panel, the message field, code, and the terminal. A part that says nothing is as the window is.
4. **The app chooses for itself**, a theme for light and one for dark, apart from the `theme` key. Its own look is neither `dark` nor `light` of the terminal, so those two are not offered, and a file that extends one of them
   changes only what it says.
5. **The names are for what the owner sees**, such as `sidebar` and `border`, not the names in the app's styles.

## Alternatives Considered

- **Theme files of the app's own.** A scheme would have to be written twice.
- **One choice for both**, with the `theme` key. A terminal often has a scheme that the app's windows should not have, and the other way around.
- **Any style of the app by its own name.** Each change of the app's styles would break somebody's theme.

## Consequences

- A new color for the app needs a name in `core/src/config/theme.rs` and in `app/page/src/model/themes.ts`, and an older Servo refuses a file that uses it.
- Nothing measures the contrast of a theme file, as in the terminal.

## Related

[The theme file](../tech/config.md#themes) · [Themes in the app](../tech/mac-app.md#themes) · `S1169`
