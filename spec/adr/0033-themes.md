---
type: Architecture Decision Record
title: "ADR-0033: Themes are built in or extend a built-in, selected by a user-only key, and may paint the page"
description: Ship F27 as five built-in themes, a user-only theme key with an environment layer, user theme files that extend a built-in, a live /theme command, and a page fill that amends the Two Fill Rule.
tags: [spec, adr, config, tui, design]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-18T00:00:00Z" }
---

# ADR-0033: Themes are built in or extend a built-in, selected by a user-only key, and may paint the page

**Status**: Accepted
**Date**: 2026-12-18
**Deciders**: @brandonburrus
**Amended by**: [ADR-0191](0191-a-theme-file-colors-the-app-too.md)
**Amends**: [ADR-0011](0011-config-shape-and-trust.md) (the dedicated-files section) and the Two Fill Rule in [DESIGN](../DESIGN.md)

## Context

Servo's colours were one fixed role table in the SDK palette
([ADR-0010](0010-publishable-crates.md) moved it there). A second, paper table was
derived from it and chosen by `SERVO_THEME=light`, read by the palette itself.
Fenced code had a separate table in the TUI, the neonchalk editor scheme, with
paper tones scaled down from it. Five things were wrong with that:

- A person could not pick a scheme. There was no high-contrast option, and no way
  to let the terminal's own 16-colour scheme decide.
- `SERVO_THEME` was a second selection path outside config. It knew one value,
  `light`, and ignored every other.
- The surface never painted its page. Every tone was chosen for a background the
  surface hoped for and could not check, because the terminal's own background
  cannot be asked for without a reply Servo cannot read.
- Code highlighting wrote exact 24-bit tones on every terminal, so a 16-colour
  terminal was sent colours it could not show.
- [ADR-0011](0011-config-shape-and-trust.md) reserved `theme` and the themes
  directory, with the selector as a file stem, but nothing read either. The
  roadmap slices are `S75` (built-in palettes), `S353` (`/theme`), and `S76` (user
  theme files).

## Decision

### Five built-in themes, each a complete table

A theme is twelve role tones, fourteen code-group tones, and an optional page.
Five ship, and their names are reserved:

- `dark`, the default: the neonchalk scheme on `#201d26`, today's look.
- `light`: today's paper palette on `#fdf6e3`, what `SERVO_THEME=light` selected.
- `dark-high-contrast` (pure black page) and `light-high-contrast` (pure white
  page): every text role holds 7:1 against the page, the band, and the selected
  row, and faint holds 4.5:1.
- `ansi`: never asks for an exact tone. Every role and every code group goes to
  the terminal's 16 colours even on a 24-bit terminal, prose is the terminal's
  default ink, and it never paints a page, so the user's terminal scheme decides
  every hue. It is the escape hatch for a person whose terminal is already set up
  the way they want it.

The numbers, and the contrast each theme holds, are in [DESIGN](../DESIGN.md).

### The page is a thirteenth role

`Role::Page` joins the twelve toned roles, and a theme may now paint the page.
`dark`, `light`, and both high-contrast themes do; `ansi` never does; a user theme
may. This amends the Two Fill Rule. It said the system has two backgrounds, the
turn band and the selected row, and a third is a design change. It now says the
turn band and the selected row are the surface's two fills over the page, the page
is the theme's and optional, and anything beyond that is a design change.

The page is painted only on a terminal with 24-bit colour and colour on. With 16
colours no slot is a page (reversing a whole screen is not a fallback anyone
wants), with `NO_COLOR` there is no colour at all, and a written stream such as
`servo run` has no cell to fill. In each case the terminal's own background shows.
Painting the page is what makes a contrast figure true: the tones are checked
against a page the surface draws instead of one it hopes for.

### A user-only `theme` key with an environment layer

The top-level `theme` key is a string: a built-in name, or the stem of
`~/.servo/themes/<name>.json` (`$SERVO_HOME/themes/<name>.json` when `SERVO_HOME`
is set). A name matches `^[a-z0-9][a-z0-9_-]{0,63}$`, so a path can never get in.
Names are values, not config keys, so [ADR-0021](0021-underscore-config-keys-and-plugin-ids.md)
does not make `dark-high-contrast` illegal.

- **User-only.** A project `.servo.json` that sets it is refused with the standard
  user-only error. The surface draws once per process, so a project value would
  either be ignored after a `/resume` into another workspace or restyle a session
  mid-flight, and how a person's terminal looks is not a repository's decision.
- **Precedence.** Config files, then the `SERVO_THEME` environment variable, then
  `-c theme=...`. `SERVO_THEME` is now the environment layer of the `theme` key: it
  takes any theme name, an empty value counts as unset, and `SERVO_THEME=light`
  keeps working because `light` is a name rather than a special case. The palette
  no longer reads it; core does, through config, like `SERVO_MODEL`.
- **Errors.** An unknown or unloadable name is a configuration error (exit 2) with
  a hint listing the available names. Nothing falls back to a default.
- **Built-in names win.** A user file named like a built-in is ignored, and the
  theme listing says it is shadowed.
- **Apply timing.** `restart` for a running process, because the surface reads it
  once at startup. `/theme` is the live path.

### `/theme [name]` is a convenience over `/config set theme`

A TUI slash command. `servo config set theme <value>` is the CLI path, and there
is no `theme` verb, so the pair stays one command wide as the command structure
convention requires.

With a name, an unknown or unloadable theme is refused naming the available
themes and nothing changes. Otherwise it writes the user config key `theme`,
validated like any config write, and redraws live. With no argument it opens a
picker that lists the built-ins and the user themes, opens on the theme in use,
and restyles the whole screen as the cursor moves. Enter keeps and saves the
choice, and Esc puts the original theme back and writes nothing. A user theme
whose file fails to load shows its error on its row and is refused if chosen.
When `SERVO_THEME` or `-c theme=` is set, the success message says that setting
overrides the saved value at the next start. A failed config write restores the
previous theme and reports the failure.

### A user theme file extends a built-in

`$SERVO_HOME/themes/<name>.json` is JSONC, parsed by the same parser as config,
and is not a config key and not in `config.json`. There is no project-level theme
file.

```jsonc
{ "extends": "dark",                  // required: a built-in other than ansi
  "page": "#1b1b1f",                  // optional; null paints no page; absent keeps the base's
  "roles": { "accent": "#49c0b6" },   // optional: any role tone but the page
  "code":  { "keyword": "#da0caa" } } // optional: any code group
```

`extends` is required, names a built-in other than `ansi`, and does not chain
through another user theme. A tone the file does not set is the base's, including
the base's ink for the 16-colour fallback, so a theme extending `light` keeps
paper's black prose slot. Unknown keys are errors naming the file and the key, and
a colour is exactly `#rrggbb`.

### No contrast check on user themes

A user theme is the user's file and their call. Servo does not measure it, warn
about it, or refuse it. The built-in themes hold their floors in tests; a theme a
person writes holds whatever the person wrote.

### Code highlighting follows the theme

Fenced code takes its fourteen group tones from the active theme instead of a
fixed table with a luminance-derived paper variant. On a terminal without 24-bit
colour, code groups now fall back to fixed 16-colour slots, where exact tones were
written before regardless. Italic keywords are an attribute and survive every
palette, the plain one included. `servo run` colours its stream from the active
theme too, with no page, since a stream has nothing to fill.

### The SDK contract

`servo-agent-sdk` is published under MIT, so this is a breaking 0.x change.
`palette::Theme` carries the five built-ins and the builders `named`, `with_role`,
`with_code`, and `without_page`. `Palette::new(theme, truecolor, plain)` and
`Palette::for_terminal(theme)` replace `Palette::detect()`, and `paper()` is gone.
`Palette::code(Code)` paints a code group. `FrontendStart` gains `theme`.
`FrontendServices` gains `theme` (the theme in use now; the default is the default
theme), `set_theme` (the default refuses) and `pick_previewing` (the default calls
`pick`), and `SessionManager` gains `themes` and `theme` (the
defaults know only the built-ins). Core exposes `config::list_themes` and
`config::load_theme`. Every added trait method has a default, so an existing
implementation still compiles.

## Alternatives Considered

### Complete-definition theme files

- **Why rejected:** a file that lists every role breaks the day a role is added,
  and this change adds one. With `extends` and overrides, a role added later
  reaches every user theme through its base without the file changing.

### Refuse or warn on low-contrast user themes

- **Why rejected:** the theme is the user's file and their call. A gate would
  also be approximate: on a 16-colour terminal the exact tones are never drawn,
  and with no page painted there is no background to measure against.

### Keep `SERVO_THEME=light` as a special case

- **Why rejected:** it is a second selection path outside config that knows one
  value, ignores the rest, and has the palette reading the environment. Making the
  variable the environment layer of the `theme` key gives it `-c` precedence and
  one error path for free, and `SERVO_THEME=light` still works.

### Per-workspace themes

- **Why rejected:** the surface is drawn once per process and a session can move
  to another workspace, so a project value would be ignored or restyle a running
  session. A repository also should not choose how a terminal looks.

### A `servo theme` verb

- **Why rejected:** `servo config set theme` already is the CLI path, and the
  command structure convention keeps a slash convenience and its CLI pair one
  command wide rather than adding a second inventory that drifts.

## Consequences

- **Easier:** a person can choose a high-contrast theme, a light page, or the
  terminal's own scheme without editing source. Contrast figures are true because
  the page is painted. Adding a role later does not break a user theme file.
  `servo run` and the terminal surface draw from one theme.
- **Harder:** the SDK change is breaking, so the release that ships it is a 0.x
  minor bump: `Palette::detect` and `paper()` are removed, and a struct literal of
  `FrontendStart` needs `theme`. The default look changes on a terminal whose own
  background is not `#201d26`: with 24-bit colour Servo now paints its page, and a
  person who wants their terminal's background back picks `ansi`. A `SERVO_THEME`
  value that used to be ignored is now a configuration error, and the name is
  case-sensitive where the old `light` check was not. Code on a 16-colour terminal
  loses its exact tones. A user theme can be unreadable, by choice.
- **Amended:** [ADR-0011](0011-config-shape-and-trust.md) said themes live in
  `themes/<theme_name>.json` and the top-level `theme` is the file stem. `theme`
  now names a built-in or that stem, the file extends a built-in, and the key is
  user-only. Config still carries no arbitrary path, and no project layer has a
  theme file.

## Related

[ADR-0010](0010-publishable-crates.md) · [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0021](0021-underscore-config-keys-and-plugin-ids.md) · [ADR-0023](0023-config-commands-and-overrides.md) · [DESIGN](../DESIGN.md) · [Configuration](../tech/config.md) · [Surfaces](../tech/surfaces.md)
