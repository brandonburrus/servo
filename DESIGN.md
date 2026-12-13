---
name: Servo
description: The visual system of Servo's terminal surfaces.
colors:
  accent-cyan: "#00cdcd"
  success-green: "#00cd00"
  failure-red: "#cd0000"
  warning-yellow: "#cdcd00"
  meta-dim: "#7f7f7f"
typography:
  transcript:
    fontFamily: "terminal monospace"
    fontWeight: 400
    lineHeight: 1
  transcript-strong:
    fontFamily: "terminal monospace"
    fontWeight: 700
    lineHeight: 1
  transcript-meta:
    fontFamily: "terminal monospace"
    fontWeight: 400
    lineHeight: 1
  status:
    fontFamily: "terminal monospace"
    fontWeight: 400
    lineHeight: 1
rounded:
  none: "0"
spacing:
  gutter: "2 cells"
  block-gap: "1 cell"
  status-row: "1 cell"
components:
  prompt:
    textColor: "{colors.accent-cyan}"
    padding: "0 0 0 2 cells"
    height: "1-4 rows"
  user-block:
    textColor: "terminal foreground"
    typography: "{typography.transcript-strong}"
  reply-block:
    textColor: "terminal foreground"
    typography: "{typography.transcript}"
  tool-finished:
    textColor: "{colors.success-green}"
    typography: "{typography.transcript-strong}"
  tool-failed:
    textColor: "{colors.failure-red}"
    typography: "{typography.transcript-strong}"
  note:
    textColor: "{colors.warning-yellow}"
    typography: "{typography.transcript}"
  status-line:
    textColor: "{colors.meta-dim}"
    typography: "{typography.status}"
    height: "1 row"
---

# Design System: Servo

> **Scope.** This file records the visual system the terminal surfaces ship
> *today*, as evidence. A redesign of the TUI is in progress and none of it is
> committed yet; when a direction is chosen this file is revised and the section
> names below stay stable. Product truth lives in [`spec/PRD.md`](spec/PRD.md);
> this file does not restate it.

## Overview

**Creative North Star: "The Quiet Transcript"**

Servo draws one conversation in a full-screen terminal. The transcript takes
every row the prompt and one status line do not need, and it is read from its
newest line upwards, so a long reply shows its end rather than its start.
Nothing is boxed, alternating, or floating: there is no background, no border,
and no rule between blocks. Separation is an empty row and a two-cell gutter,
and the whole row is the terminal's own background color.

The result behaves like a printout that happens to update. Model prose is the
document; command work is set off by a leading glyph and a bold description.
Color is a signal, never a surface: cyan marks the prompt, the user's own
words, a heading, a bullet, and a running command; green and red mark only how a
command ended. Everything secondary is dimmed rather than greyed, because the
terminal's own foreground is the only text color the system trusts on both a
light and a dark background.

**Key Characteristics:**

- Terminal-native: inherits the user's foreground, background, and font.
- One accent hue; state colors reserved for command outcome.
- Hierarchy comes from weight, dim, indent, and glyphs, never from size.
- Zero chrome: no borders, no panels, no fills, no shadows.
- Density is high and quiet; whitespace is the only separator.
- Motion is limited to one 60 ms redraw tick and a caret that is always present.

## Colors

A single accent plus three semantic states, all named ANSI colors so a terminal
theme can remap them. The system never paints a background.

### Primary

- **Terminal Cyan** (`Accent`, `Color::Cyan`, #00cdcd): the operator's voice.
  Drawn on the prompt marker `›`, the user block marker, markdown headings and
  bullets, a running command's mark, and the streaming caret `▌`.
  8.43:1 on a near-black background, 1.98:1 on white.

### Secondary (status)

- **Terminal Green** (`Ok`, `Color::Green`, #00cd00): a command that exited 0.
  7.73:1 on near-black, 2.16:1 on white.
- **Terminal Red** (`Failed`, `Color::Red`, #cd0000): a command that exited
  non-zero, was signalled, or timed out. 2.85:1 on near-black, 5.84:1 on white.
- **Terminal Yellow** (`Stopped` and notes, `Color::Yellow`, #cdcd00): a command
  the session stopped, and every `Block::Note` the session or the manager
  printed. 9.79:1 on near-black, 1.70:1 on white.

### Neutral

- **Terminal Foreground** (reply prose, user text, tool descriptions, prompt
  input text): inherited. The system sets no foreground for body text.
- **Dim** (`Modifier::DIM`, measured as #7f7f7f): separators ` · `, token
  counts, the queue count, the session id, tool summaries, the `$ ` command
  preview, and every secondary explainer.
- **Terminal Background** (`Color::Reset` everywhere): no widget sets a
  background. Selection and focus are the terminal's own.

### Named Rules

**The One Accent Rule.** Cyan is the only hue that carries identity: prompt,
operator text, headings, and running state. Green, red, and yellow are outcome
colors and never decorate.

**The No Fill Rule.** No block, row, or word ever gets a background color. The
terminal's background is the only surface.

## Typography

**Display Font:** none. **Body Font:** the terminal's monospace. **Label Font:**
the same monospace, dimmed.

**Character:** one face, four weights of emphasis. The surface cannot choose a
font, so the system treats `BOLD`, `DIM`, `ITALIC`, and `CROSSED_OUT` as the
entire type scale, and gets its rhythm from cell counts and blank rows.

### Hierarchy

- **Operator** (`BOLD`, full width): the prompt marker `›` and every line of
  what the person typed. It is the loudest thing on screen, above the model.
- **Command** (`BOLD` description, `DIM` summary): `✓ bash <description>` on
  one row, with `exit 0 · 1.4s · 17b` beside it or on the next row.
- **Prose** (regular, terminal width minus the two-cell gutter): model text.
  Markdown emphasis passes through as `BOLD`, `ITALIC`, `CROSSED_OUT`.
- **Metadata** (`DIM`): counts, durations, byte sizes, paths, session id, and
  the word that says what the surface is waiting for.
- **Headings** (`BOLD`, `UNDERLINED` at H1, cyan): markdown headings only.

There is no size scale. A heading is louder than body text by weight and color,
never by height, because every row is exactly one cell tall.

## Layout

Three bands, top to bottom: transcript (`Min(3)`), prompt (`1`–`4` rows), status
(`1` row). The transcript is a list of blocks, scrolled by row, not by block, and
pinned to its newest row unless the reader paged up. One blank row separates
blocks; the transcript gutter is two cells, so every line starts at column 3.

- **Prompt:** `PROMPT_ROWS = 4`; it grows with wrapped lines and then scrolls.
  Marker `› ` on the first row, two spaces on any other.
- **Queue:** a line typed during a turn is kept and sent later; the status line
  counts it.
- **Tool block:** the mark and the words `bash <description>` take a seven-cell
  prefix (`✓ bash `). The description wraps; the summary shares the last row
  only when it still fits, otherwise it takes its own rows.
- **Long output:** a collapsed command shows the last four lines plus
  `… N lines not shown, ctrl-o`; expanded, nothing is clipped and the
  transcript's own viewport scrolls.
- **Wide characters:** every width decision is a display-cell measurement, not
  a character count.

## Elevation & Depth

There is none. Depth is not conveyed by shadow, tint, or layering: the terminal
has one plane. Rank is expressed by `DIM` (recede) and `BOLD` (advance), and by
indent: quotes step in two cells per level, nested list items two cells per
depth, fenced code four cells, capped at twelve.

## Shapes

Rectangles only, with no corners to round: a terminal cell is the whole shape
vocabulary. Form is carried by glyphs instead:

| Glyph | Meaning |
|---|---|
| `›` | prompt marker; user block; a command still running |
| `✓` | command exited 0 |
| `✗` | command failed, was signalled, or timed out |
| `■` | command stopped by the session |
| `•` | unordered list item |
| `▌` | caret at the end of a streaming reply |
| `·` | a note line; also the separator between status fields |
| `…` | content omitted or clipped |
| `─` | markdown horizontal rule (40 cells) |
| `│` | markdown table cell boundary (` │ `) |
| `$ ` | the command line inside an expanded block |
| `- ` | tool block opener in `servo run` |
| `> ` | tool output line in `servo run` |
| `! ` | tool failure line in `servo run` |

Ordered list markers are `1. `, `2. `; nested indentation is two cells per
level for both lists and quotes.

## Components

### Prompt

- **Shape:** one to four rows, two-cell left gutter.
- **Marker:** `› ` in cyan on the first row.
- **Cursor:** the real terminal cursor, positioned by display cell; it is never
  drawn as a glyph, and it stays in the prompt while a turn runs.

### Reply block

- **Shape:** full width minus the gutter; no frame.
- **Streaming:** a cyan `▌` on the last row while text arrives, removed when the
  reply completes.
- **Ending:** one blank row.

### Tool block

- **Header:** `✓ bash <description>` — mark and `bash` in the outcome color,
  description `BOLD`. A running block has no exit, duration, or bytes yet.
- **Summary:** `exit N · <duration> · <bytes>b · <path>` joined with ` · `,
  `DIM`; the path appears only when the block holds a preview.
- **Preview:** the last four output lines, two-cell indent, unhighlighted.
- **Collapsed elision:** `… N lines not shown, ctrl-o` in `DIM`.
- **Expanded:** the command line under `$ ` in `DIM`, wrapped; output wrapped
  rather than clipped.
- **Ending:** one blank row.

### Note

- **Shape:** `· ` prefix, wrapped to the row, yellow, one blank row after.
- Used for session warnings, a reaped command's account, and model errors.

### Status line

- **Order, read left to right:** model (cyan), state, token counts, queue count,
  session id, separated by ` · ` and drawn dim overall.
- **State words:** `ready`, `waiting for the model`, `writing`, `running
  <command>`, `retrying, attempt N`, `stopping`.
- **Degradation:** the row serves the session id and the state first; the counts
  and the queue drop before the model, and the model before the state. A model
  is clipped to at least 8 cells before the counts go. The id is drawn whole or
  not at all, never as a prefix; the resume line printed after exit always
  carries it in full.

### Markdown

- **Headings:** cyan, `BOLD`; H1 also `UNDERLINED`; blank row before and after.
- **Lists:** `• ` or `N. ` in cyan, two cells per nesting level, hard break per
  item.
- **Quotes:** two cells of indent per level, no bar glyph.
- **Tables:** cells joined with ` │ ` in `DIM`; the header row is not
  underlined.
- **Inline code:** yellow, `DIM`.
- **Links:** text, then ` (url)` in `DIM` when the url is not the text.
- **Rules:** `─` × 40 in `DIM`.
- **Fenced code:** syntax-highlighted by `syntect` with `base16-ocean.dark`;
  only the foreground of each scope is applied, so the block inherits the
  terminal's background. An unknown language falls back to plain text, and a
  highlight error prints the block uncolored. Syntax and theme load once per
  process, and only if a fenced block appears.

### `servo run` stream

- **Shape:** no frames, no glyph columns, no color. A tool block is an opening
  `- <description>`, one `$: <command>` per command line, one `> <output>` per
  output line, and on failure one `! exit N`, `! signal N`, `! timed out`, or
  `! interrupted`. A block is preceded by a blank line.
- **Progress:** `retry N after <kind> in <ms>ms`; `warning: …` for a warning or
  a reaped command; `interrupted` when a turn was interrupted.
- **Answer:** the last assistant message on stdout, written after queued
  progress, so it never lands inside a block.
- **Errors:** `error: <message>` and one `  hint: <fix>` line, on stderr.
- **Quiet:** `--quiet` removes every progress line; the answer, errors, and
  hints remain.
- **Redirected output:** currently identical to a terminal. There is no tty
  detection and no ANSI sequence is emitted anywhere in `cli/`.

## Do's and Don'ts

### Do

- **Do** inherit the terminal's background and body foreground. The only colors
  the system sets are the accent, three outcomes, and dim.
- **Do** keep one blank row between blocks and a two-cell gutter; the blank row
  is the separator, never a rule or border.
- **Do** carry state in a glyph as well as a color, so a monochrome terminal
  still reads correctly.
- **Do** measure widths in display cells, and wrap rather than clip when the text
  is something a person must finish reading (notes, descriptions, expanded
  output).
- **Do** clip only metadata, and end it with `…`.
- **Do** keep the prompt's caret as the real cursor and hold it in the prompt
  while a turn runs.
- **Do** treat `spec/PRD.md` as the source for product language; this file holds
  only the visual system.

### Don't

- **Don't** set a background color on any widget, row, or span.
- **Don't** add a border, box, panel, or alternating row fill. The transcript is
  one plane.
- **Don't** use green, red, or yellow as decoration; they mean an outcome.
- **Don't** introduce a second accent hue or a size-based type scale.
- **Don't** print ANSI from `servo run` while it is not drawing to a terminal,
  and do not add color there before tty detection exists.
- **Don't** hand-edit a `.snap` file; snapshot changes land through `cargo insta`.
- **Don't** trust an ANSI hue to survive a light terminal: the incumbent accent
  is 8.43:1 on near-black and 1.98:1 on white, and green is 7.73:1 against
  2.16:1. Any direction must resolve this, not restate it.
