---
type: Design System
name: Servo
description: The visual system of Servo's terminal surfaces.
colors:
  prose: "#e8e8e8"
  prose-paper: "#201d26"
  dim: "#989898"
  dim-paper: "#5f5a66"
  faint: "#757575"
  faint-paper: "#6f6a63"
  rule: "#dddddd"
  rule-paper: "#b3ab96"
  accent-cyan: "#49c0b6"
  accent-cyan-paper: "#17756c"
  user-green: "#82cb4d"
  user-green-paper: "#2f6e1c"
  queued-orange: "#ff8c00"
  queued-orange-paper: "#a84700"
  steer-blue: "#24adff"
  steer-blue-paper: "#0d5f8f"
  alert-red: "#ff5050"
  alert-red-paper: "#b3261e"
  warn-amber: "#e0b050"
  warn-amber-paper: "#7d5c0a"
  workflow: "#5d5bff"
  workflow-paper: "#1f1aa8"
  session: "#f08bb8"
  session-paper: "#a8326f"
  github-open: "#3fb950"
  github-open-paper: "#1a7f37"
  github-merged: "#a371f7"
  github-merged-paper: "#8250df"
  github-closed: "#f85149"
  github-closed-paper: "#cf222e"
  heading-green: "#70b950"
  heading-green-paper: "#446c1d"
  turn-band: "#231f29"
  turn-band-paper: "#f7f1e1"
  selected-fill: "#2f293a"
  selected-fill-paper: "#efe5cd"
  page: "#17151c"
  page-paper: "#fdf6e3"
typography:
  prose:
    fontFamily: "terminal monospace"
    fontWeight: 400
    lineHeight: 1
  prose-strong:
    fontFamily: "terminal monospace"
    fontWeight: 700
    lineHeight: 1
  metadata:
    fontFamily: "terminal monospace"
    fontWeight: 400
    lineHeight: 1
    notes: "Role::Dim"
  code-keyword:
    fontFamily: "the terminal's monospace"
    fontWeight: 400
    fontStyle: italic
    lineHeight: 1
rounded:
  composer: "corner glyphs ╭ ╮ ╰ ╯"
  code-block: "the field's glyphs at half opacity, with the language in the top border"
  table: "╭ ┬ ╮ ├ ┼ ┤ ╰ ┴ ╯ ─ │"
spacing:
  field-inset: "2 cells"
  field-rows: "2 to 5"
  block-gap: "1 row"
  status-row: "1 row"
components:
  turn:
    textColor: "{colors.prose}"
    backgroundColor: "{colors.turn-band}"
    marker: "◆ in {colors.user-green}"
  turn-file:
    text: "Image · shot.png in {colors.dim}"
    notes: "one row per file, on the page rather than the band"
  queued-turn:
    textColor: "{colors.prose}"
    backgroundColor: "{colors.turn-band}"
    marker: "◆ in {colors.queued-orange}"
  unsent-turn:
    textColor: "{colors.prose}"
    backgroundColor: "{colors.turn-band}"
    marker: "◆ and Not sent: in {colors.warn-amber}"
  failed-turn:
    textColor: "{colors.prose}"
    backgroundColor: "{colors.turn-band}"
    marker: "◆ in {colors.alert-red}"
  warning:
    marker: "▲ in {colors.warn-amber}"
    problem: "Warning: … in {colors.warn-amber}"
    hint: "✦ Hint: … in {colors.dim}"
  failure:
    marker: "▲ in {colors.alert-red}"
    problem: "Error: … in {colors.alert-red}"
    hint: "✦ Hint: … in {colors.dim}"
  resume-line:
    text: "Resume with: … in {colors.dim}"
    command: "servo session resume <id> in {colors.accent-cyan}"
  field:
    textColor: "{colors.prose}"
    borderColor: "{colors.dim}"
    notes: "{colors.queued-orange} or {colors.warn-amber} while it holds a message that waits"
    height: "2 to 5 rows"
  send-control:
    textColor: "{colors.steer-blue}"
    notes: "dim when empty, {colors.queued-orange} while a turn runs"
  completion:
    borderColor: "{colors.dim}"
    selectedBackground: "{colors.selected-fill}"
    selectedEdge: "{colors.prose}"
  command-block:
    marker: "$ in {colors.accent-cyan}"
    command: "{colors.dim}"
    status: "{colors.dim}"
  note-feedback:
    marker: "✦ in {colors.dim}"
  note-question:
    marker: "? in {colors.accent-cyan}"
  note-compaction:
    marker: "▰ in {colors.dim}"
  note-goal:
    marker: "◎ in {colors.accent-cyan}"
  outcome-ok:
    textColor: "{colors.prose}"
  outcome-failed:
    textColor: "{colors.alert-red}"
  outcome-stopped:
    textColor: "{colors.warn-amber}"
  running-mark:
    textColor: "{colors.accent-cyan}"
  status-row:
    height: "1 row"
---

# Design System: Servo

> **Scope.** This file records the visual system the terminal surfaces ship
> today. It is additive: product truth lives in [`spec/PRD.md`](PRD.md), the
> surfaces are specified in [`spec/tech/surfaces.md`](tech/surfaces.md), and
> neither is restated or overruled here. The role table and the five built-in
> themes are read from [`plugin-sdk/src/palette.rs`](../plugin-sdk/src/palette.rs) and
> [`plugin-sdk/src/theme/themes.rs`](../plugin-sdk/src/theme/themes.rs), and the drawing from
> [`plugins/tui/src/view.rs`](../plugins/tui/src/view.rs),
> [`plugins/tui/src/markdown.rs`](../plugins/tui/src/markdown.rs),
> [`plugins/tui/src/highlight.rs`](../plugins/tui/src/highlight.rs) and
> [`cli/src/sink.rs`](../cli/src/sink.rs) and
> [`cli/src/style.rs`](../cli/src/style.rs). The frontmatter tokens and the tables
> below are the `dark` and `light` themes; the other built-ins and user themes
> are described under [Themes](#themes). The theme is the user-only top-level
> `theme` key, and a user theme is `~/.servo/themes/<name>.json`
> (`$SERVO_HOME/themes/<name>.json` when set), as
> [configuration](tech/config.md#themes) specifies and
> [ADR-0033](adr/0033-themes.md) records.
>
> The Impeccable skill looks for `DESIGN.md` only at a project or repository root,
> so run it with `IMPECCABLE_CONTEXT_DIR=spec`. It then reports `NO_PRODUCT_MD`,
> which is expected: `spec/PRD.md` takes the place of a `PRODUCT.md` here.

## Overview

**Creative North Star: "The Quiet Transcript"**

Servo draws one conversation in a full-screen terminal, read from its newest row
upwards. Model prose is the document. Your own words are a turn: a green `◆` and the
words on a band that is exactly those words, so the turn reads as one block
without becoming a panel. A command is a `$` and what it was for, the
command under a `↳`, and a mark on its right edge that says how it ended. Every
block is separated from the next by a blank row at the page's own background, except
successive command blocks at the `description` level, which sit together as a list. The field you type
into, fenced code blocks and tables share one rounded grammar; the field is the
brightest of the three because it is the one thing you look at while you wait,
and a reply's frames sit a step quieter.

Colour is spent on jobs, not on decoration: seventeen roles, each named for the
thing it says. The page is the theme's: a theme that paints one draws on it, and a
theme that does not (or a terminal that cannot take it) leaves the terminal's own
background showing. Over the page the surface spends two fills, the turn band and
the row under the completion cursor.

**Key Characteristics:**

- Terminal-native: monospace, one-cell grid, no fonts, no shadows. The one image the surface draws of its own is the
  spinner's three dots.
- One role table for every surface, including `servo run`, read from the active theme.
- Hierarchy from weight, dim, indent and glyphs; there is no size scale.
- One fill for a turn and one for a selection over the page, and no third.
- Fallback is designed, not tolerated: 24-bit, then the 16 slots, then attributes.
- Three things move: the [lights around the prompt](#prompt-lights), one [spinner](#the-spinner) of three dots,
  and text that [fades](#motion) as it comes or goes. Nothing slides, bounces or blinks.

## Motion

The owner chose each of these from a mock. `tui.motion` turns all of them off, and what fades then comes or goes at once.

- **A reply fades in evenly.** What a model sends arrives in pieces of any size. Each piece is laid out at once, so no row moves
  later, and shown over the next frames, all of it within about 0.16 s. Every letter then takes 250 ms to get its color. Keys do not wait for it.
- **The newest line of a running thought stays for 1 s** before the next one takes its place, and that one fades in over 200 ms.
- **A quick command stays for 0.9 s** in the condensed transcript before it folds. Of what ran meanwhile, only the newest is shown next, and the others are
  counted. A reply, a question, or the end of the turn does not wait.
- **News on the attention line** [fades out](#the-attention-line) over 600 ms.
- **What takes a click has the turn band** while the mouse is over it, at once and with no fade. `Click Open` stands before the keys
  at the bottom right, and gives way before any of them does.
- **What was copied or jumped to lights up once**, with 34% of `ACCENT` that is gone after 450 ms. A copy lights all of the item, and
  a jump only the words that were looked for, in the place the view went to. Typing a search lights nothing.

A fade mixes a color with the page's, so a terminal without 24-bit color, or with `NO_COLOR`, shows no fades. What stays for a while stays there too.

### Prompt lights

Two lights stand on the border of the field, half a turn apart, as in the [Mac app](tech/mac-app.md). `tui.prompt_lights` is `monotone`, `rainbow`, or `none`
for a plain border with a `→` in it. The owner chose the look from a mock, and that it is a setting.

- **Nothing typed:** they stand still at the top and the bottom center, as bright as 0.42 of the way.
- **A line waits:** they drift, 3% of the way round each second, and 5.5% while keys are pressed.
- **A turn runs:** they go 24% each second, half as long, with a trail of five parts behind each: in their own cyan with `monotone`, and in teal, blue,
  violet, pink and amber with `rainbow`. Speed and brightness ease from state to state, and the lights come to rest at a center, never past it.
- **The border between them** is quieter than `DIM`: 84% of it over a dark page, 72% over a light one.
- **The send control is `❯`**, in `ACCENT` where `Enter` starts a turn, so that blue is left to steering and orange to queueing.
- **What the border says goes first.** For a `!` command and for a message that is open the border keeps its one color, and a title on it keeps its own.
- They cost no layout: only cells that are already drawn are colored. While they only drift the screen is drawn 8 times a second, and not at all
  while another window is in front. With `tui.motion` off they stand still. Without 24-bit color the border is plain.

## Colors

Seventeen roles, each resolved once per process by `Palette::for_terminal` from
the active theme, `COLORTERM` (`truecolor`/`24bit`) and a non-empty
`NO_COLOR`. The palette reads no theme name: the theme is the user-only top-level
`theme` key, and `SERVO_THEME` is only that key's environment layer, read by core
through config. Nothing behind a role's back picks a color: a new
hue is a new role, and that is a decision.

The table is the `dark` and `light` themes. The frontmatter tokens suffixed
`-paper` are `light`.

| Role | `dark` | `light` | Says |
|---|---|---|---|
| `Prose` | `#e8e8e8` | `#201d26` | the model's words, your words, the model's name |
| `Dim` | `#989898` | `#5f5a66` | a command, a state word, the spinner, a verb in a hint, the prompt field's border outside shell mode, the number of a draft pull request and of an issue closed as not planned |
| `Faint` | `#757575` | `#6f6a63` | a rule, a count, a link's target |
| `Accent` | `#49c0b6` | `#17756c` | `$`, the `●` of a settled reply, inline code, the `?` of a question, a typed leading `/` command or mid-prompt skill in the prompt and in the turn it became, a command or skill `/name` on a completion row, the `/` shortcut, and the label of a row moved off its default on the `/keybinds` screen |
| `User` | `#82cb4d` | `#2f6e1c` | the `◆` in front of your turn |
| `Queued` | `#ff8c00` | `#a84700` | the docked `◆` and the heading over it, and the field's border while a queued message is open in it |
| `Steer` | `#24adff` | `#0d5f8f` | the `→` that starts or steers a turn outside shell mode, the `Steering Messages` dock, odd headings (H1, H3, H5), a typed `@` mention of a file and a typed `#123` in the prompt until it is known how it stands, a file `@path` on a completion row and an `@` in inline code |
| `Alert` | `#ff5050` | `#b3261e` | a failure: the `▲` and `Error:` of a problem that stopped what was asked |
| `Warn` | `#e0b050` | `#7d5c0a` | a warning: the `■` of a stopped tool, a retry, the `▲` and `Warning:` of a problem the surface carried on past, the `◆` and `Not sent` of a message nobody has sent, and the field's border while one is open in it |
| `Heading` | `#70b950` | `#446c1d` | even headings in a reply (H2, H4, H6) |
| `Key` | `#7ed957` | `#33701c` | the key caps on the `/keybinds` screen and in an inline key chord |
| `Agent` | `#b58bff` | `#7d3fb5` | the name of an agent: a mention in the prompt and in the turn it became, its completion row, the note that says who got a line, the send arrow of a line for an agent, and its name on a page |
| `ClaudeCode` | `#d97757` | `#b04a28` | the same of `@claude-code`, in Claude's orange |
| `Codex` | `#7a9dff` | `#3941ff` | the same of `@codex`, in the blue of its icon |
| `Workflow` | `#5d5bff` | `#1f1aa8` | everything that is a workflow: the `❯` of a line about it, its name in the conversation, over the prompt, and on a page, and a typed `/<name>` with the names of its inputs |
| `Session` | `#f08bb8` | `#a8326f` | another session of the user's: the `&` in front of its name, and the whole name in the prompt, on its completion row, and in the turn it became |
| `GithubOpen` | `#3fb950` | `#1a7f37` | the number of an issue or a pull request that is open on GitHub: in the prompt, on its completion row, in the turn it became, and in the row under it |
| `GithubMerged` | `#a371f7` | `#8250df` | the same of a pull request that is merged, and of an issue that is closed because it is done |
| `GithubClosed` | `#f85149` | `#cf222e` | the same of a pull request that was closed and not merged |
| `Paste` | `#c3b8dc` | `#6d6287` | text held as a paste in the prompt |
| `Shell` | `#ff9d2e` | `#9e4700` | the typed leading `!` of a shell line, its border and send control, and a `!` in inline code |
| `Band` | `#231f29` | `#f7f1e1` | the fill behind a turn |
| `Selected` | `#2f293a` | `#efe5cd` | the fill under the completion cursor |
| `Page` | `#17151c` | `#fdf6e3` | the page the whole surface is drawn on, where the theme paints one |

**Contrast.** Against the page, `dark` (`#17151c`) / `light` (`#fdf6e3`): prose
14.77 / 15.39, dim 6.27 / 6.20, faint 3.93 / 4.97, accent 8.19 / 5.13, user 9.13 /
5.78, queued 7.76 / 5.46, steer 7.32 / 6.38, alert 5.61 / 6.06, warn 9.04 / 5.71,
heading 7.54 / 5.71, key 10.30 / 5.60, agent 6.98 / 5.99, Claude Code 5.80 / 5.05, Codex 6.98 / 5.77, workflow 3.80 / 10.99, session 7.83 / 5.81, paste 9.66 / 5.20,
shell 8.72 / 5.80, GitHub's open 7.12 / 4.71, merged 5.40 / 4.68, and closed 5.40 / 4.96. Faint is metadata and holds the 3:1 floor rather than the 4.5:1
text floor (3.51 / 4.75 on the band). Prose on the band is 13.19 / 14.72 and on the
selected row 11.43 / 13.25, and dim is 5.60 / 5.93 on the band and 4.86 / 5.34 on
the selected row. The tests hold each hue to 4.4:1 over the fill it is drawn on, and
faint to 3:1. GitHub's three are held to 4:1 on the selected row (the lowest are 4.18 / 4.03): they are GitHub's own values, by owner
decision, and the words at the right of the row say the same. A workflow's indigo is held to 3.7:1 on the page, 3.3:1 on the band, and 2.9:1 on the
selected row (3.39 / 10.51 and 2.94 / 9.46): the owner chose it so that nothing else can be taken for it. The band holds a lower light than the page it sits beside by design:
it is a grouping hint, so it is the page plus a step (1.12 / 1.05 against it), not a
second surface competing with the words on it.

### Themes

A theme is a complete table: 23 role tones, fourteen code-group tones (see
[Markdown](#markdown)), and a page that may be absent. Five are built in, and their
names are reserved, as is `auto`.

| Theme | Page | Prose | What it is |
|---|---|---|---|
| `dark` | `#17151c` | `#e8e8e8` | the neonchalk scheme on its own background: the tables in this file |
| `light` | `#fdf6e3` | `#201d26` | the same roles re-derived for paper, with the code tones scaled down until each clears 4.6:1 |
| `dark-high-contrast` | `#000000` | `#ffffff` | `dark`'s hues lightened until text holds 7:1 |
| `light-high-contrast` | `#ffffff` | `#000000` | `light`'s hues darkened until text holds 7:1 |
| `ansi` | none | the terminal's default ink | no exact tone: every role and code group is one of the terminal's 16 colours |

**`auto`, the default, follows the terminal.** It is `dark` on a dark background and `light` on a
light one, or two themes that the user names. The surface asks the terminal for its background
(OSC 11) at the start, when its window comes to the front, and every 5 seconds while it is there,
and draws the other theme when the answer changes. Nothing is said about it: the page is the
message. The first frame waits for no answer: until there is one, for 300 ms at most, it is drawn
with the terminal's own colors and no page. A terminal that is not known to answer, tmux and
screen are not asked and get the dark one. The report of a change that some terminals send by
themselves (mode 2031) is not used, because the reader loses the keys typed after one.

**High contrast.** In both high-contrast themes every text role holds 7:1 against
the page, the band and the selected row (the lowest is 7.30 in `dark` and 7.06 in
`light`), faint holds
4.5:1 against all three (4.73 and 4.74), and every code group holds 7:1 against the
page (7.30 and 7.32). Prose is 21.00 against the page. The fills sit a step off it:
the band `#151515` and the selected row `#2a2a2a` on black, `#f0f0f0` and
`#d9d9d9` on white. A workflow is `#b3b3ff` / `#15108a`, and a session `#ffadd2` / `#7a1048`. GitHub's hues are moved as the others are: open `#2bd853` / `#024c1a`, merged `#d3abff` / `#512598`, closed `#ffa19f` / `#86061d`.

**Code tones.** `light` clears 4.58:1 against its page
for every code group. `dark` keeps the editor scheme's hues exactly and is not held
to a floor: its lowest group is `Special` at 2.72:1.

**`ansi` is the terminal's own scheme.** It asks for a slot for every role and
code group even on a 24-bit terminal, so the user's terminal scheme decides every
hue. Its prose and `Normal` code are the terminal's default ink rather than white or
black, because it does not guess which way round the background is, and it never
paints a page. Its band is no fill (a turn is marked by its `◆` alone) and its
selected row is reversed, as on any 16-colour terminal. A theme that asks the
terminal for every hue has no contrast to promise.

**A user theme extends a built-in.** `$SERVO_HOME/themes/<name>.json` names a
built-in other than `ansi` and `auto` in `extends`, then overrides any role tone, code-group
tone, or the page, all as `#rrggbb`; a tone it does not set is the base's, including
the base's ink for the 16-colour fallback, so a theme extending `light` keeps
paper's black prose slot. A role added to the system later reaches every user theme
through its base without the file changing. There is no contrast check on a user
theme: the file is the user's and so is the call, and the built-ins' floors above
are held in tests, not promised for a theme someone wrote. A user file named like a
built-in is ignored. The file format and errors are in
[configuration](tech/config.md#themes).

### Named Rules

**The One Job Rule.** A hue names a small, fixed set of jobs and nothing else.
Green is your turn (the `$` of a `!` command among them), even headings, key caps
and the `✓` of a command that exited 0. Blue is the send
control, odd headings and mentions. Cyan is the model's `$`, a settled reply, inline code, a typed
slash command and the `/` shortcut, never a command's outcome. Orange is a queued
send and shell mode. Purple is an agent, blue
indigo a workflow, pink another session, and a gray lavender a held paste. The number of an issue or a pull request has GitHub's own green, purple, and red, which nothing else takes.

**The Two Fill Rule.** There are two fills over the page: the turn band and the
selected completion row. Only `/diff` has another, the tint of a changed line and of the words in it that differ, which
[its section](#the-diff-screen) describes. A [flash](#motion) is over before it is one. The page itself is the theme's, and optional: `dark`,
`light` and both high-contrast themes paint one, `ansi` never does, and a user
theme may. It is painted only where the terminal takes an exact tone, which is
24-bit colour with colour on. With 16 colours no slot is a page, with `NO_COLOR`
there is no colour at all, and a written stream such as `servo run` has no cell to
fill, so in each case the terminal's own background shows. A third fill over the
page is a design change. The page is laid together with the theme's `Prose` ink as
the frame's base, so text that names no colour of its own reads against it; with
no page painted, both are the terminal's.

**The Floor Rule.** With 16 colours, roles fall back to the slot they belong to
(`Prose` → `White` (`Black` for a theme made for paper, the terminal's default ink
for `ansi`), `Accent` → `Cyan`, `User` → `Green`, `Queued` → `Yellow`, `Steer` →
`LightBlue`, `Alert` → `LightRed`, `Warn` → `LightYellow`, `Heading` → `LightGreen`,
`Key` → `LightGreen`, `Agent`, `ClaudeCode`, and `Codex` → `Magenta`, `Workflow` → `Magenta`, `GithubOpen` → `Green`, `GithubMerged` → `Magenta`, `GithubClosed` → `Red`, `Paste` → `LightMagenta`, `Shell` →
`Yellow`, `Dim` → `Gray`, `Faint` → `DarkGray`). The hues keep their names on either
background, and only the ink flips. Where a slot cannot carry the job at all, a band
and a selected row become an attribute instead of a different hue, and the page
paints nothing. A code group falls back the same way, to the slot its hue family has
in the editor:

| Group | Slot | | Group | Slot |
|---|---|---|---|---|
| Keyword (italic) | `Magenta` | | Constant | `LightMagenta` |
| String | `Red` | | Regex | `Cyan` |
| Function | `LightBlue` | | Special | `Blue` |
| Variable | `LightGreen` | | PreProc | `DarkGray` |
| Comment | `Green` | | Error | `LightRed` |
| Delimiter | `Gray` | | Title | `LightGreen` |
| Type | `Cyan` | | Normal | `White`, `Black` on paper, the terminal's default on `ansi` |

The italic keyword is an attribute, so it survives every palette. `ansi` takes this
path on every terminal, and every other theme takes it when `COLORTERM` does not
say `truecolor` or `24bit`. With no colour at all, everything becomes an attribute
and the glyphs carry the meaning.

## Typography

**Display Font:** none. **Body Font:** the terminal's monospace. **Label Font:**
the same monospace, dimmed.

**Character:** the surface cannot choose a font, so the entire type scale is
`BOLD`, `DIM`, `ITALIC` and `CROSSED_OUT`, plus cell counts and blank rows.
Nothing is ever larger than one cell tall.

### Hierarchy

- **Your turn** (`PROSE` after a `◆`): the loudest thing in the transcript.
- **Reply prose** (`PROSE`): the document. Markdown emphasis passes through as
  `BOLD`, `ITALIC`, `CROSSED_OUT`, and nested inline forms compose: emphasis and
  links stack over code, inline HTML and hard breaks, including inside table
  cells.
- **A heading** (`BOLD`; `STEER` at H1/H3/H5, `HEADING` at H2/H4/H6; `UNDERLINED`
  at H1).
- **A command's description** (`PROSE`) above its command (`DIM`).
- **Metadata** (`DIM` then `FAINT`): what a command was, a duration, a state word,
  a count, a key's verb, a file's kind and name.
- **Key caps** (`PROSE`) are brighter than the verb they introduce (`DIM`):
  `Ctrl+Enter Queue` reads as a key and a job. On macOS the
  modifiers are drawn as Apple's symbols in Apple's order without `+` (`⌃` and `⌥`;
  no terminal binding carries `⌘`), so `Ctrl+O` is `⌃O`. A key held with Shift is in
  words, as `Shift+Enter` and `Ctrl+Shift+Up`, because terminal fonts draw `⇧` as a
  thin outline that looks broken beside the letters. The
  `/keybinds` screen, its messages, and the status-row hints use that form, and
  the search matches the written spelling too. `tui.key_names` asks for the symbols
  or the words on every system. Help text and what is printed after the surface has
  gone keep the words.

### Case

- **Every word the surface writes about itself starts with a capital.** The
  readout's `Thinking`, `Working`, `Executing` and `Stopping`, the send control's
  `Steer` and `Queue`, a retry's
  `Retrying in 43s, attempt 2 of 6`, a reply's `Thinking…` and `Thought for 1.5s`, a
  command's `Running` and `Stopped`, a picker's group heading, a hint's verb.
  These are the surface speaking in its own voice, and its voice is the one that
  makes a command's answer a sentence — a label that is a fragment is still the
  start of a sentence, so it starts like one. The rule is the same rule one
  order down from "what a command says is a sentence": case has to be a
  property of the speaker rather than of each label, or `thinking` and
  `Thought for 1.5s` sit on the same screen reading as different kinds of thing.
- **What was copied rather than written keeps its own case.** A model's prose, a
  command's output, a path, a branch name, a slug, the text in the field, and a
  key cap (`Ctrl+O`) are quoted, not said, so the surface does not edit them.
  `servo run`'s stream is the same surface on a different screen and takes the
  same rule.

## Layout

Rows, top to bottom, each at a fixed height except the transcript and the dock:

```
title line         1 row   the folder and the branch, the context and the cost
transcript         min 5   turns, replies, command blocks
dock               0+      unsent, steered, and queued lines, while there are any
readout            1       sticky above the field: the activity spinner and Doing
                           word, modular prompt adornments above the field, and
                           background job indicator before the turn clock (blank
                           while idle unless background jobs or an adornment draw)
completion list    0+      rows the field opens upward into
field              2-5+    rounded frame, caret, send control; a short list or a
                           question takes its place
attention line     1       who needs the person, the notice of a start; below-field
                           prompt adornments draw here
status line        1       the vim mode, the model, the effort, then the keys
```

- **One cell is clear at both edges**, and nothing is drawn in it.
- **The conversation is a column.** The rows above are at most `tui.max_width` cells wide, 120 by default, and stand in
  the middle of a wider terminal, because a line of prose longer than that is hard to follow back. `"full"` takes all there
  is. A screen that a command opens, such as `/inspect`, has the whole width less the margin, and the title, attention, and
  status lines take that width with it while it is up.
- **The rows above the field are in by one more cell on both sides**, under the field's rounded corners.
- **Prompt adornments are modular.** Plugins contribute `PromptAdornment`s
  through the SDK in four slots around the field: above-left (after the activity
  word), above-right (before the turn clock), below-left, and below-right. Within
  a slot lower `order()` draws first, ties keep registration order, and the
  total session work clock always renders last at the right edge when both show.
  The TUI's built-in `BackgroundJobs` adornment is merged before plugin
  adornments; below-field adornments are hidden while `/keybinds` opens.
- **The readout sits above the field, not in the transcript.** It is fixed chrome
  in the row between the dock and the field (above the completion list while the
  list is open), so it stays on screen whatever row the transcript is scrolled or
  frozen to. It is reserved even when idle: a row that disappears and reappears
  would move the transcript whenever a turn started or ended.
- **The transcript gives way first.** It yields rows to the dock, the readout,
  the list, the field, the title and the status; a surface without its chrome
  would not say where it is or what the keys do.
- **The field never moves for the list.** The completion list takes its rows from
  the transcript, so the line you are typing into stays where it is.
- **The field grows upward, not into the transcript.** It takes the rows a
  wrapped line needs and stops where five transcript rows are left, so a long
  prompt is written in a field you can see rather than in a two-row window, and
  the context above it never disappears entirely. Past that floor the field
  scrolls and keeps the caret's line.
- **Width is measured in display cells**, never in characters.
- **A turn's state takes no row.** The mark that says a turn is running sits on
  the turn's own first line, so a surface with no turn running draws every row it
  would draw with one, and nothing shifts when a turn ends.

## Elevation & Depth

There is no elevation: the terminal has one plane, painted by the theme when it
has a page and the terminal's own when it does not. Depth is two fills over it, the
turn band, which is the turn's own text rows (a `!` command's line among them) and
nothing else, and the selected row
in the completion list, and it is used for exactly those two jobs. The blank rows
between blocks are page and never band. Rank elsewhere comes from `DIM` (recede) and `BOLD` (advance) and
from indent, which caps at twelve cells.

## Shapes

Rounded frames belong to the field, fenced code blocks and tables: `╭ ╮ ╰ ╯`
with straight `─` and `│` edges. The field is `DIM`; a code outline is the same
characters at half the field's weight; a table grid is `FAINT`. Everything else
is a glyph.

| Glyph | Meaning |
|---|---|
| `◆` | your turn: green sent, orange queued, amber never sent, red when it did not run |
| `▲` | a warning or an error, on its first row: `Warning:` in `WARN` when the surface carried on past a problem, `Error:` in `ALERT` when what was asked did not run |
| `✦` | in `DIM`: the hint under a warning or error, labelled `Hint:` in the same column as `▲`, or a feedback message, with no label |
| `▰` | a compaction note: a neutral outcome in `DIM`, without a label or hint |
| `◎` | what became of the [goal](tech/goals.md) of the session |
| `🝔` | reserved for future agent/subagent messages, in a purple tone; not emitted yet |
| `↵` | an activation note: the harness woke itself from a background event |
| `❯` | in the workflow indigo: a line about a workflow, such as its start, a step that failed, or its end |
| `&` | in the pink of sessions: what another session of the user's asked this one, with `✓` and the time that the answer took at the right, or `✗` when there was none. The words are `DIM` |
| `│` then `└→` | in `DIM`: rows that belong to a line about a workflow, joined to its `❯`. Their words, and those beside `❯`, stand one column further right than in other blocks |
| `#` | in `DIM`, or `FAINT` on a page: before the number of a workflow step, with a space ahead of it (`Judge #2`) |
| `?` | the surface waiting on an answer |
| `$` | a command block's description line |
| `↳` | the command that was run |
| `•••` | the [spinner](#the-spinner), in `DIM`: a command is running, and the surface is at work on the readout row above the field |
| `⋯` | the spinner where a mark has one cell, as in a list |
| `●` | a reply that has settled |
| `◌` | a thought — the head row of the model's reasoning, in `DIM` |
| `━` on `─` | the turn is running — the wide sweep |
| `✓` | exited 0 |
| `✗` | failed, was signalled, or timed out |
| `■` | stopped by the session |
| `✓` / `○` | a done / open task list item, or a checked / unchecked choice — `ACCENT` / `DIM` |
| `❯` | the send control beside the [prompt lights](#prompt-lights) |
| `→` | the send control without them, and in `DIM` a command that goes on as a background job |
| `•` / `1. ` | an unordered / ordered list item |
| `│` | a quote spine, one per quote level, in `FAINT` |
| `─` | a markdown horizontal rule, 40 cells |
| `…` | content omitted or clipped |
| `▎` | in `ACCENT`, the item that the transcript cursor is on |
| `╭ ╮ ╰ ╯ ─ │ ├ ┤` | the field, the seam it opens its list on, a code outline |
| `┬ ┼ ┴ ─ │` | a table grid, with the code outline's rounded corners |

`▸` and `▌` are banned from the vocabulary, and so is `❯` for anything but a workflow, above all for a prompt: the field's own border is the
prompt mark, `◆` is the turn mark, and a streaming reply has no mark of its own.

## Components

### Transcript viewport

- **A scrolled view is frozen.** Moving up off the bottom stops following and
  snapshots the rows as the reader left them, so a fast turn or a large block
  arriving below can neither scroll nor reflow what is being read. A new width
  drops the snapshot and rebuilds, and that or a new verbosity holds the reader
  on the same message and row within it, not the same row number. The unseen
  count is kept. Returning to the bottom of the frozen snapshot — by
  scrolling down, paging down, or `Ctrl+End` — follows the live transcript again
  in the same frame.
- **What came while the person was in another window begins under a label**: `─── New since 14:02 ───`, centered, the rule in
  `FAINT` and the words in `DIM`, with the time they left. It stands over the first message, reply, or command that came. The end
  of a turn alone gets none, and neither does a terminal that does not report its focus. It goes when they send something, and
  moves when they leave again.
- **Following only moves up.** While following, the view keeps the highest top
  row the transcript has reached. A block streaming taller lifts the rows above
  it, and when it settles or folds those rows stay where they rose rather than
  dropping back down. A shrink leaves blank rows below the anchored view unless
  the transcript no longer reaches the anchor, in which case the top is clamped
  so the newest row stays visible. A new width or verbosity has reached no row
  yet, so a following view shows the newest ones. Because a live block is clamped to the lower
  half, the anchor normally leaves room for the compact result.
- **It scrolls past its end.** Scrolling down goes on until one row of the conversation is left at the top, so a person
  can start on a clear screen. New rows fill the space from there, and the view follows again once they reach the bottom.
  Sending a message keeps the space. `Ctrl+End` puts the newest row back at the bottom.
- **Writing and sending do not scroll it.** The field, the dock and what opens over them push the rows up as they grow,
  and give back only the rows that they pushed up. A message that is sent or steered gives none back: it fills the room
  under the rows once it is read. A reader who scrolled up stays scrolled up while the window grows, even when it then
  reaches the end. Only another height of the terminal puts the newest row back at the bottom.
- **A frame is shown whole.** It goes out in one write, marked as synchronized output (mode 2026), so a terminal that
  knows the marks never shows half of one. One that does not know them ignores them.
- **The question stays in view.** While the message that a person reads an answer to is above the window, its first words
  stand on the transcript's first row behind their `◆`, with how far up it is at the right: `↑ 42 rows`. More than 400 blocks
  up, or past rows whose layout was let go, only the arrow is drawn, because counting would
  lay out every row between.
- **New rows are counted, not shown.** While frozen, rows that arrive below the
  snapshot are counted on the transcript's bottom row, which holds nothing else
  then: `↓ 7 new rows, Ctrl+End to follow` in `DIM` with the arrow in `ACCENT`.
  The counter never inserts a row or moves the view; when the terminal is too
  narrow for the key hint it keeps `↓ 7 new rows`. Reaching the bottom or
  pressing `Ctrl+End` clears it. The `⋯` marker at the top of a scrolled
  transcript remains separate. It says there is something to scroll back to and
  not how much: counting it would mean laying out every row above the window.
- **The marker says what is not loaded.** It keeps its row above the first one
  loaded until that is the first message, so no row moves when older ones come.
  A reader who gets there, or asked for the first message with `Ctrl+Home`, sees
  `⋯ Loading older messages` in `DIM`. When they did not come it says
  `⋯ Older messages could not be loaded. Scroll up to try again.`, the words in
  `WARN`.
- **A live block is clamped; an expanded one is not.** While a thought, a
  command or a command's output is still arriving, its block takes at most
  `max(8, floor(terminal height / 2))` rows, including the leading `…` omission
  row that says older rows are folded. The newest rows are kept because that is
  the end that is moving. The limit is measured against the whole terminal, not
  the transcript, so growing the prompt does not reflow rows a reader is
  watching. A live thought also lays out only a bounded tail of its reasoning,
  and its heading clock moves on the row already built, so a long thought does
  not make every tick cost its whole history. Once a block settles it folds to
  its compact finished form; opened with the [transcript cursor](#transcript-cursor)
  or a click it is shown in full, with no clamp, and the viewport is what keeps it
  on screen.
- **What a person opens stays open** until they close it, however many blocks that
  is. `Esc` in an idle, empty prompt closes them all. While the view is frozen,
  opening or closing refreshes the snapshot so the change is visible without losing
  the scroll position or the unseen count.

### Transcript cursor

`Ctrl+O` moves the keyboard from the prompt into the transcript.

- **It lands on the newest item in view.** Every block is a stop but a turn's closing
  summary: a message, a reply, a thought, a command, a folded group, a member of an
  open one, a note.
- **The item it is on has `BAND` behind all of its rows**, across the full width of the
  transcript, also for an item that is indented, and `▎` in `ACCENT` in the first cell
  of each of them. The prompt field is dimmed and has no caret.
- **An opened item keeps its heading in sight.** The view moves no further than it takes
  to show the item. One taller than the view starts at the top, its heading stays on
  the first row while the rest scrolls under it, and Up and Down scroll half a page
  inside it before they go on to the next item.
- **The view holds still** while the cursor is in it. What arrives is counted, as for
  any reader who scrolled away. `Esc` goes back to the prompt with its draft, and to
  the place that was being read, or to following. It never stops a turn. A question
  that comes meanwhile waits for that.
- **The status line teaches** `Enter Open` or `Enter Close`, or `c Copy` on what does not
  open, then `Shift+Up Messages`, `/ Find`, `Esc Back`. In a search it teaches
  `n Next`, `N Previous`, `Esc End search`.
- **A search is on the attention row**, as `/ words` and `4 of 8`, which is `4 of 8 so far`
  while older messages are still being read, or `Nothing found`. What it matched is
  marked in the text. A match inside something closed opens it, and going on closes it
  again.

[The keys](tech/surfaces.md#transcript-cursor) are the `browse` context of the keymap.

### Selected text

What the mouse selects has a third of `ACCENT` laid over its ground, as what was just copied
has, and only under its words: not the margin, the mark at the left, or a frame. With 16
colors or `NO_COLOR` the colors are turned around. It stays until the next key or press.
[How it is selected](tech/surfaces.md#mouse).

### Your turn

- **Shape:** the full width — one cell of band, then `◆` and the words. The mark
  never touches the edge of the screen.
- **The band is the turn's own words**, one row per line they take and no row
  of pad: a one-line turn is one banded row and grows only when the words wrap.
  The blank rows that separate it from the blocks around it are drawn outside
  the band, so the band never reads as a panel and the page keeps its rhythm.
  Exactly one blank row sits between any two blocks, except successive command
  blocks at `description`, and the band contributes none of it.
- **A real command keeps its accent.** A `/name` the build has, at the head of a
  command's line, and each skill a line names further along, stay `ACCENT` on the
  band, as the field drew them. A name nothing answers to, a pasted word, and a
  line read back from a stored session are plain.
- **A file is a dim row under the words.** A turn that carried files draws one
  row per file, in the order they were sent, in the body's column: the kind, ` · `,
  then the file name, as `Image · shot.png` and `PDF · spec.pdf`, or a bare `Image`
  when the log kept no name. The kind is the surface speaking, so it starts with a
  capital; the name was copied rather than written, so it keeps its own case. The
  row is `DIM` and sits on the page, not the band: the band is the turn's own words,
  and a file is something the line carried rather than something its author wrote,
  so the turn gains no row of pad and no third fill. The row is metadata, so it is
  clipped with `…` and never wrapped, and a long name gives up its end rather than
  taking a second row. A name comes from a log, so it is drawn with escapes and
  control characters removed, and one with nothing left in it is a file with no
  name. A message of files alone still draws its `◆` row, with the files under it,
  so the mark never stands over nothing.
- **An image is drawn under its row where the terminal can.** It starts in the body's column, right
  under `Image · shot.png`, with no border and no caption, on at most 60 columns and 16 rows
  ([rules](tech/terminal-attachments.md#an-image-in-the-transcript)). Nothing else on the surface
  is not text. A terminal that shows none has the row alone.
- **A picture that the model shows** has the same row, with the name in `PROSE` and underlined, because a click
  opens it. Its caption is `DIM`, beside the name, or under it where the picture is drawn
  ([rules](tech/pictures.md#in-the-terminal)). The rows have no mark, as they are neither a step nor a reply.
- **A line that did not run turns red.** The `◆` takes `ALERT` and the text stays
  on the band when the line it carried failed — a `/nonesuch` this build does not
  have, a command that panicked. The turn's own block carries the outcome, set in
  the same call that prints the failure; nothing reads a neighbour to decide it,
  so a note that arrives for another reason cannot recolour a turn.
- **Queued:** a turn typed while another runs docks above the field under an
  orange `Queued Messages` heading: the two that run next behind an orange `◆`,
  on the same band, then `+ N more`. The count is real. A line entered before it
  can be sent is [held](tech/surfaces.md#held-lines) in the same dock, after the
  queued turns, and looks the same.
- **Steering:** a line steered into the running turn docks above the queue under
  a `Steering Messages` heading in the `STEER` tone — the two that are read next
  behind a `STEER` `◆`, on the same band, then `+ N more`. It leaves the dock when
  the turn commits it and is drawn in the transcript where the turn read it; a
  line its turn never read moves to the front of the queued dock when that turn ends.
- **Not sent:** a message that still waited when the session was last closed docks
  above both, as `◆ Not sent: the words` with the mark and the label in `WARN`, on
  the same band: the two oldest, then `+ N more not sent`. It has no heading, because
  a heading in this dock says what is read next and nothing reads these. The
  label comes first so that a narrow row clips the words and not the label.
- **Files the line named are a row each under the band**, `File · src/main.rs, 120
  lines`, in `DIM` and the body's column, the shape of a file the message
  carried (`Image · shot.png`): what the model was given, not the files. They
  follow the carried files. The band keeps the words as typed. A path too
  long for the row is cut in the middle so the line count survives, and one line
  reads `1 line`. A mention that could not be read is a warning under the turn,
  with `▲ Warning:` in `WARN` saying it was sent as typed and why, and a
  `✦ Hint:` in `DIM` saying how to fix the mention. An issue or a pull request is a row of the same kind, `Issue · #123 Crash on startup`
  or `PR · #45 Add retry`, after the files, and its title is cut to fit.

### Field and send control

- **Shape:** `╭───╮` / `│ text ❯ │` / `╰───╯`, border in `DIM` (or `SHELL` orange
  while a typed `!` turns the field into a shell line), with two [lights](#prompt-lights) on it, text in `PROSE`.
- **A message that waits is edited in the field**, which then says so on its top edge:
  `╭─ Editing queued message ──╮` with the border in `QUEUED`, or `Editing unsent
  message` in `WARN`, the tone the message has in the dock. ` with 2 files` follows
  when it carries some, because they are no part of the text and stay with it. The
  message is not in the dock meanwhile. A typed `!` still turns the border `SHELL`.
- **Files that came back to the field with a message** are counted on the same edge, as
  `╭─ Message with 2 files ──╮` with the border in `DIM`.
- **The border is dim on purpose** outside shell mode so the field recedes, while
  prompt text the surface handles in a special way takes a role of its own: a
  typed leading `/` command is `ACCENT` through its name, a typed mid-prompt `/`
  word that names a skill, exact or by alias, is `ACCENT` through the name, a
  typed leading `!` is `SHELL` orange, a typed `@` mention is `STEER` blue
  through the path, or `AGENT` purple when it is the whole name of an agent, and a paste is `PASTE` lavender as shown or held. A pasted
  slash, `!` or `@` is plain `PROSE`, and a mid-prompt path or unfinished slash
  word is plain `PROSE`.
- **Markdown in the field.** As a line is typed, the field draws Markdown syntax in
  the role and syntax colours a reply's Markdown uses: headings, emphasis, inline
  code, fenced code blocks, links, lists, and blockquotes. The marks themselves are
  `DIM`, and a fence with a known language has its syntax colours. The line is still
  plain text and is sent as typed, and every character keeps its cell. The role
  colours for a typed `/`, `!`, or `@` mention and for a paste keep precedence, and
  the caret and vim mode behave as they do without it. A sent message keeps the
  colours. A heading underlined with `=` or `-`, a single `~`, and code that is only
  indented stay plain, since prose has them by accident. So does a line over 64 KiB,
  and code past 400 lines of a fence has no syntax colours.
- **Doubt is a line under the word**, never a color of the word. A command or a file that Servo cannot find has a curly `ALERT` line, and a
  misspelled English word a curly `DIM` one, which is the quieter of the two. A word has none while the caret is at its end, so nothing is
  marked while it is typed. A terminal that is not known to draw curly lines has straight ones. `Ctrl+S`, taught on the status line while a
  word is marked, or a click on the word opens the field's list with the word in its top edge: at most five corrections in `PROSE`, then
  `Add to my words` in `DIM`.
- **The `❯` reports what Enter will do**: `DIM` on a field with neither text nor
  files, `ACCENT` when the line will start a turn (a `→` in `STEER` blue without the [lights](#prompt-lights)), and `SHELL` orange on a shell line. While a turn
  is running the word for what the line will do sits before it in `DIM`: `Steer` with a `STEER` blue arrow when the
  line joins the running turn, `Queue` with a `QUEUED` orange arrow when it waits
  behind it, as `tui.submit_while_running` says. `Ctrl+Enter` and `Enter` both
  submit. On a terminal that reports a bare modifier key, holding Ctrl or Option
  turns the word and the arrow to the other mode, `Queue` in `QUEUED` orange where
  `Enter` steers, and letting go turns them back; the shell line has no word
  because it only runs between turns. A terminal that does not report it gets the
  arrow in `Enter`'s tone with no word: it could not follow the key, and a word is
  a claim about one key of two. Over a message that waits both keys do the same, so
  every terminal shows the word: `Queue` while a turn runs, and `Drop` in `WARN` once
  the text is gone.
- **The caret is the real terminal cursor**, inside the frame, clear of the `→`,
  and it stays in the field while a turn runs. Its shape is the terminal's own. With
  [vim editing](tech/vim-editing.md#showing-the-mode) on it is a steady block in NORMAL
  and a steady bar in INSERT, and the status line starts with `NORMAL` in `ACCENT` or `INSERT` in `USER`.
- **A paste too large to read in the field is one lavender word.** It stands as
  `[Pasted 42 lines]` (`[Pasted 1001 characters]` when its lines are short) in
  `PASTE`, so it reads as a stand-in rather than as typed text. The caret crosses it
  and a delete removes it as one character, and the words it stands for go to the
  model whole.
- **Spoken words arrive in the field.** While a [recording](tech/voice.md#using-it) runs, `● Recording` stands in `ALERT` at the
  right end of the field's top edge, where the words appear. Words that may still change are `DIM`, and settled ones are typed
  text. `Finishing the last words` in `DIM` takes its place once the microphone is off, and `Hold to record` in `WARN` says for
  two seconds why a short press recorded nothing.
- **An empty field asks something.** The words in `FAINT` change with the time of day and the weekend in a new conversation, and
  are shorter between turns. They stay the same while a person looks at them.
- **A line that starts with a typed `!` runs rather than sends.** The prompt
  field's border and send control turn `SHELL` orange, the status line says
  `Enter Run`, and the line becomes a command block (see Command block). A pasted
  `!` is the model's and keeps the ordinary hints. When a held paste is part of
  the command, the first `Enter` brings the line back with the paste written out
  in full and a `WARN` note, and the second runs it: a command is the one place
  where what runs must be what was read.
- **Keys:** `Enter` steer or queue, as `tui.submit_while_running` says (steer by
  default) · `Ctrl+Enter` or `Alt+Enter` the other · `Shift+Enter` newline, or a `\` right before `Enter` ·
  `Alt`, or `Ctrl`, with the arrows, and `Alt+B` and `Alt+F`, a word · `Ctrl+/` undo ·
  `Ctrl+K` delete to the end of the line · `Ctrl+Z` the shell, until `fg` ·
  `Ctrl+E` the line in `$VISUAL` or `$EDITOR`, between turns · `Alt+Up` and
  `Alt+Down` the first and the last message that waits · `Ctrl+X` drop them all ·
  `Ctrl+C` stop, and a draft that it clears is in the history.
  `Alt+Enter` is the alternate submit on a terminal that cannot
  send `Ctrl+Enter`, which it delivers as a plain Enter or a bare newline.
  With nothing running, every one of them starts a turn. The newline has no
  other key; `Ctrl+J` answers nothing, and neither does a modified Enter
  nothing is bound to (`Ctrl+Shift+Enter`). These are the defaults of the `prompt`
  context, which `keybinds.json` can move (only `Esc` and `Ctrl+C` stay), and the
  send control reads the whole chord held with Enter against the keymap, so it shows the
  alternate only when that chord is one the alternate submit is bound to.
  What the status line advertises is the `control_hints` component's business, not
  this one's; the field only answers the keys.

### Completion list

- **It shows eight rows**, or as many as `tui.max_completions` says, up to 32, and scrolls with the pick. With 0 there is
  no list. On a short terminal the transcript gives way to it down to one row.
- **It is part of the field.** The field's own top edge becomes the seam
  (`├───┤`), so the list reads as the field opening upward.
- **The name carries the tone**: top and bottom edges and both side bars are
  the field's border tone, the whole `/name` of a command or skill row is
  `ACCENT`, the whole `@path` of a file row is `STEER`, and the `@name` of an agent row is `AGENT`. The typed part of a
  name is `BOLD` in that role, and a summary is `DIM`.
- **The selection is asymmetric on purpose**: the picked row takes the selected
  fill and a bright left edge, and its right edge stays plain like every other
  row. The left edge marks the row; the right edge stays quiet.
- **It is a reading of the line, not a copy of it.** Whether the list is up is
  decided by the text in the field whenever it is drawn or read, so a line that
  arrives without a keystroke — pasted, cleared by a picker, rewritten by a
  completion — cannot leave a list standing over a different line or absent
  from one that should have it. What is kept is where the pick sits, against the
  edit it was made on, so a new line opens at its own top.
- **A box with nothing in it takes no keys.** A line that names nothing draws
  one dim row saying so, and Up/Down go on walking the history while it is
  there. The row says what happened (`no command matches`, `no skill matches`,
  `no file matches`, or `reading the workspace` while the first read of the files
  runs) with `enter sends it as text` against the right edge. A command that nothing matches
  says `did you mean /help?` there when a name is near. For an issue it is `no issue or PR matches`,
  `Fetching from GitHub... •••` in `DIM` with the spinner, by owner decision, or why GitHub did not answer, with `enter sends it as typed`.
- **Its top edge names where the rows come from.** `╭─ Commands and skills ─╮`
  over command and skill names after a leading `/`, `╭─ Skills ─╮` over skills
  after a later `/` that begins a word, and `╭─ Files ─╮` or `╭─ Agents and files ─╮` over names after a typed
  `@`, and `╭─ Issues and PRs ─╮` over what a typed `#` can name, and `╭─ Sessions ─╮` over the other sessions after a typed `&`, in `DIM`; the seam below carries no name. A box too narrow for its name
  draws the plain edge, because a name that does not fit is worth less than an
  edge that is the box's own width.
- **A file row is `@path`.** The whole path is `STEER`, with the typed part
  `BOLD` wherever it falls in the path, a long path is cut from its middle
  (`@src/…/main.rs`) because a path is known by where it starts and the file it
  ends in, a directory ends in `/`, and there is no summary column. **A skill row
  is `/name`.** A later `/` that begins a word opens `Skills` instead of the
  command list, its rows are only skills, taking one replaces just that word
  with `/<name>` and a space when one does not follow, and a typed mid-prompt
  `/name` that matches a skill, exact or by alias, is drawn `ACCENT` in the
  field.
- **An agent row is `@name`.** Agents stand above the files. At the right is the description, or `running · agent 3` while one of that name
  works.
- **An issue row is `#123: Crash on startup`**, by owner decision with only the number in color, and the title in `PROSE`. The color is
  GitHub's for how it stands: `GITHUB_OPEN`, `DIM` for a draft and for an issue closed as not planned, `GITHUB_MERGED` for a merged pull request and an
  issue that is done, and `GITHUB_CLOSED`. The typed digits are `BOLD`. At the right is `issue`, `PR`, `draft PR`, `merged PR`,
  `closed issue`, or `closed PR`, so nothing is said by color alone. A long title is cut before the kind is. Open ones come first, and taking one leaves `#123` and a space. In a
  project without a GitHub repository, or one that is not trusted, no list opens and a `#` is drawn as any character.
- **A session row is `&"Rate limiter"`** in `SESSION`, or `&01K3TA` where the title does not name one session alone, with the typed part `BOLD`. At the
  right is `working · 01K3TA`, with the project in front of it once the list goes over all projects. A long title is cut before that is.
  The last row is `Look in all projects` in `DIM`, with how many more there are, and taking it widens the list and leaves the line as it is.
  Without another session no list opens. A name is `SESSION` in the field, and in the sent turn when the model was told of it.
- **An argument row is what the command offers.** From the space after a
  command's name, the list is headed `╭─ Arguments ─╮` and each row shows the
  command's label or value in `ACCENT`, the typed words `BOLD` where they occur,
  and its detail at the right. A label takes up to two thirds of the row.
  `Enter` runs the line as typed until a row has been moved to,
  because what was typed may be what was meant, so no row is drawn as selected
  before that and the first `Down` or `Tab` selects the first one. The list is gone when the command
  offers nothing.
- **It stays while a longer name starts with what is typed.** `@echo` keeps the list when there is an `echo2`, with
  `echo` first and picked, because the name that is whole may not be the one meant. With nothing longer it closes. The list of issues stays for a
  number that is whole, by owner decision: a number is most often typed to its end, and `Enter` confirms it rather than sending. One that GitHub has not
  answered for yet is a row as it was typed, with `Fetching from GitHub... •••` at the right.
- **`Tab` moves and `Enter` takes**, as in an editor, by owner decision. `Tab` and `Shift+Tab` go round as `Down` and `Up` do. With
  one row there is nowhere to go, so `Tab` puts it in the line.
- **What `Enter` does depends on what comes next.** An agent, a skill, a file, and an issue are words of a message that goes on: the name
  goes into the line with a space, the list closes, and the next `Enter` sends. A command runs, also with an argument that was picked. One
  that needs an argument (its usage starts with `<`, as `/rename <name>`) goes into the line with a space instead.

### The reply's state mark and its thought

- **The turn's state lives on the turn.** No state row is inserted between
  transcript blocks; the surface's own activity sits in the fixed readout row
  above the field, not as part of the transcript.
- **One column, down the whole exchange.** The reply opens with the
  [spinner](#the-spinner), its middle dot on the column the turn's `◆` occupies, and the
  reply's first line of body follows it after one cell — `● 1 2 3` — so the mark
  and the words are one line, not a mark with a gap under it. The body's wrap
  width keeps the same inset, so the column never costs the prose a cell it
  would have had.
- **No words, no mark.** A reply that said nothing draws no mark and no row of
  its own: the mark exists to precede something, so a lone ring on a blank row
  would read as a reply that failed to draw. A turn that only ran commands keeps
  its command blocks and the gutter beside them stays empty. The check is on the
  reply's text, not on whether a turn happened, and the block takes no blank row
  either — the rule that a block owns one row above itself only applies to a
  block that drew something.
- **It settles in place.** When the turn ends the three dots become one `●` (BLACK
  CIRCLE, U+25CF) where the middle one was, in `ACCENT`, the same
  tone as the `$` and the branch glyph. Work is quiet, and what it came to has the color. It is the *same block* as the turn's `◆` — one solid shape of one
  size — so the gutter's marks read as two ends of the same conversation rather
  than a big mark for you and a small one for the model. A hollow mark would read
  as an outline of the turn's mark, which is a state the reply is not in.
- **The thought sits above the body**, as one `DIM` italic line behind its own
  `◌` (DOTTED CIRCLE, U+25CC) in `DIM`, in the column the turn's `◆` and the
  reply's `●` occupy. A thought is a block the way a turn and a reply are, so it
  takes a mark of its own: an outline where the turn and the reply are solid, the
  model working towards an answer rather than having one. The line itself only
  says what the turn can already know. While a window is open it is one row:
  `Thinking…` and then the start of the thought's newest line, as much of it as the row holds. A thought is written in
  paragraphs whose first words say what it is about, so the row changes with each and does not scroll. With
  `tui.thinking_verbosity` set to `block` the newest rows of the thought stand under it, as described below, the heading is
  `Thinking…`, and the clock runs against the row's right end, because a thought
  that has not stopped cannot yet say what it will have cost: `Thought for 1.5s`
  over rows that are still arriving gave a finished answer to a question nobody
  had stopped asking. The first thing the model sends that is not a thought — the
  answer's first word, or the first fragment of a call — closes the window,
  because from that point the model is no longer thinking and a clock still
  counting would bill the answer to the thought. From there the heading settles
  to `Thought for 1.5s`, the window it measured, with the clock stopped where it
  was, so the two forms never read as one state (`S396`, `S430`).
  **Neither form counts tokens.** `Thought for 1.5s, 420 tokens` gave two measures of one thing, and the second is only of use
  beside the rest of the bill, which `/inspect` and `/cost` show.
  **A turn may think more than once.** The model thinks, answers, and thinks
  again over the answer it just gave; each stretch of reasoning is its own
  window, so the second stretch reopens the live form and restarts its clock
  rather than inheriting the number the first one closed with. The row reports
  the window it is in, which for a replay of the turn is the first one — the
  live surface is the only place the later stretches are visible, and that is
  the surface the reader is watching. What decides the form is the window, not
  how much reasoning there is, because the two states can hold the same number:
  a reply that has already said something and is thinking again is live, and a
  row that read its state out of the reasoning alone reported a finished thought
  over the next one arriving. What the model thought is drawn under the heading
  while the window is open — laid out as markdown with the reply's shapes and
  modifiers, but in the thought's own `DIM` italic and without the reply's role
  colours or syntax highlighting, in the body's column, newest rows kept, clamped
  to the live height cap and cut marked with `…` — and folds to the
  heading alone as soon as the window closes, so the transcript keeps the record
  of a turn and not the working it took. The heading can be opened: that
  brings the whole finished thought back under it, and closing it folds it away
  again.
  A stream that carries no reasoning draws nothing there, so the line is never a
  slot implying words that did not arrive.
  A settled thought under a hundred milliseconds is not drawn at all, and one
  blank row separates it from the body so the two never read as one paragraph.
  A heading that is still running takes no blank row: the heading and the rows
  beneath it are one thing that has not finished arriving.
- **It is the turn's state, not a command's.** A command block keeps its own
  spinner and its own clock, because a command's time is the command's and a
  turn's time is the readout's.

- **A finished turn closes with one row**: `✓ Completed in 2m 14s` with the mark in `USER`, `■ Stopped after 21s`, or
  `✗ Failed after 8s` with the mark in `ALERT`, the words in `DIM`. Its cost in `DIM` and the lines it changed, `+18` in
  `USER` and `−4` in `ALERT`, follow three spaces apart, each left out when it is not known. When a router such as
  Copilot Fusion was asked, `Fusion used Opus 5.6 and GPT-5.5` in `DIM` comes last: each model once, in the order they were
  first used, and with four or more the first two and `2 more`. Two blank rows follow it, one more than between other blocks, so a
  conversation reads as its exchanges.

### Tips

- **An empty conversation has one tip**, on the row where the first reply will start: `⟡ Tip:` in `DIM` and the tip in `DIM`,
  with what a person can type in its own tone, as it is drawn elsewhere: a key in `PROSE`, a slash command or a shell command
  in `ACCENT`, `@` in `STEER`, the `@name` of an agent in `AGENT`, `#` in `GITHUB_OPEN`, and `!` in `SHELL`. It is there from the first frame, while the project still loads, and the
  first message takes it away.
- **They go from first steps to advanced ones**, `/help` first, and after the last to any of them. Each is shown once. One about something
  that the person has used, or that this Servo does not have, is passed over.
- `tui.tips` turns them off.

### The mark

- **An empty conversation has the Servo mark behind it**, in braille dots, in the middle of the transcript above the tip. The
  first message takes it away with the tip.
- **It has a little depth and it moves.** It sways about its upright axis, there and back in 16 seconds, which shows the depth
  on one edge and then the other, and turns in its own plane once a minute. A pose holds for three ticks, about ten a second.
- **It stays behind what is said.** The face is the page with 40% of `FAINT` in it, and the depth the page with 20%, on every
  other dot. With 16 colours both are `FAINT`, and with no colour there is no mark.
- **It is as tall as there is room for**, 24 rows at most and twice as many columns, and leaves the tip's row and one above it
  clear. With room for fewer than 12 rows it is not drawn: smaller than that it is a smear.
- **`tui.logo` holds it `still` or turns it `off`**, and `moving` is the default. Still, it keeps the pose that it starts in,
  swayed to one side so that its depth shows.

### Warnings and failures

- One problem that several items have is one warning, which names or counts them. Items with
  different problems keep a warning each, so that none is hidden.
- **The run's vocabulary, in the transcript.** A warning or error starts with one
  `▲` in the mark column and `Warning:` or `Error:` beside it, in `WARN` or
  `ALERT`. Directly below it, `✦` and `Hint:` start in the same two columns, in
  `DIM`, followed by the specific next step. A hint is required: every warning and
  error arrives from the producer that knows the remedy with its own hint, never a
  generic fallback.
- **The problem outranks the fix.** The hint steps back in `DIM` rather than
  matching the warning or error: what happened is the news, what to do about it is
  the aside. One reading of `Warning:`, `Error:`, and `Hint:` across the
  transcript and the aside, so a person learns the shape once.
- **One triangle, two tones.** `▲` (U+25B2) in `WARN` amber is a problem the
  surface carried on past; `▲` in `ALERT` red is what stopped what was asked. The
  label and the tone say which kind it is, and both kinds use the same mark.
- **One mark, then the body column.** The words wrap at the width less the gutter; the mark
  and label appear once on the first row. Wrapped rows and every hint row continue
  in the body column without repeating `▲`, `✦`, or a label.
- **A legacy warning without a hint is a feedback message.** A replayed
  `session.warning` written before hints were stored has no honest remedy to show,
  so it draws as a `✦` note with its original message rather than as a `Warning:`
  block missing its hint.
- **Each mark holds one cell in the default width mode.** `▲` is East Asian
  Ambiguous, so a terminal that widens ambiguous characters draws it two cells
  wide and shifts that row's words one column right; the words stay wrapped to the
  body's width, so only the mark's own row moves.

### Notes

The mark names the kind of note; the tone says how much it matters. Neither is
inferred from the words, and the kinds never trade places.

| Mark | Kind | Tone | What it says |
|---|---|---|---|
| `✦` | feedback message | `DIM` | The harness talking: what a slash command did or why it did nothing, a session started, a leftover command stopped, what a [hook](tech/plugin-system.md#hooks) told the model or that it kept the turn going, or a legacy warning with no stored hint. Agents that started or ended have none: the command that started one is in the transcript, and its answer has [a block of its own](#what-an-agent-answered). No label. True, and not news. |
| `↵` | activation note | `ACCENT` mark, `DIM` italic text | The harness woke itself from a background event, as `Servo continued after N background job(s) finished`, `Servo continued after N agent(s) finished`, when the time of a wake is up, `Servo continued with N background job(s) still running`, or, when a job printed what a wake waited for, `Servo continued after background job N printed what it waited for`. It is a developer message, not a user turn; the mark takes the primary cyan `ACCENT` tone and the caption stays `DIM` italic. |
| `?` | question | `ACCENT` | The surface is asking — a picker or a trust prompt — and will not go on without an answer. |
| `▰` | compaction note | `DIM` | A compaction that is running, or an outcome that needs no action: what was compacted, that it was cancelled, or that there was nothing to do. No label and no hint. |
| `◎` | goal note | the mark and the words up to what follows them (`Goal met`), in `ACCENT` for set, changed, and goes on, `WARN` for not met, needs input, and paused, `USER` for met, `DIM` for ended and replaced; the rest `PROSE` for changed, not met, and needs input, and `DIM` for the others | What became of the [goal](tech/goals.md). Every one starts with `Goal`, by owner decision, so that it reads without the mark. |
| `▲` | warning | `▲ Warning:` in `WARN`; `✦ Hint:` in `DIM` | Something to look twice at, where the surface carried on: a command it could not confirm stopped, events it could not keep up with, a session whose hooks did not close, a compaction that failed. |

- **Amber is earned.** `WARN` is for the reader to look twice at and for nothing
  else — information the surface carried on past is `DIM`, not amber. A feedback
  message or a compaction outcome that was amber would make the tone a decoration, and the one
  time it matters would read as another one.
- **A feedback message has one mark.** `✦` sits on the first row only, and
  wrapped rows continue in the body column.
- **A command's short answer is a feedback message; its report is output.** A
  line or two saying what happened goes through `notice` with the `feedback` kind.
  A table, a listing, a help page, or a report of several parts is printed as the
  reply's Markdown is.
- **A note is not a failure.** What stopped what was asked is an `▲ Error:` block
  with a `✦ Hint:`, not a note. A question takes the accent because an unanswered
  one is the most actionable thing on the surface — the turn is blocked on it — so
  it cannot be the quietest thing on screen.
- **A compaction note has one mark and no label.** `▰` (U+25B0) in `DIM` sits on
  the first row only; the message wraps in the body column and continuation rows
  align there without repeating `▰`. One compaction is one line: `Compaction is
  running...` becomes the outcome in place, and a failure takes it away and shows a
  warning. An automatic compaction's outcome is logged and replayable; the running
  line never is. Neither is sent to the model.
- **`🝔` is reserved for agent/subagent messages.** The purple mark is recorded for
  that future surface and emitted by nothing today; an [agent mention](tech/agent-mentions.md#in-the-prompt-field) takes the same purple; no note kind or protocol value
  carries it yet.

### What an agent was told

A line that went to an agent is your turn as any other, with the mention in `AGENT`. The note under it, in `DIM`, says who has it, with the
agent's label in `AGENT`: `✦ Started agent 3 (reviewer)` or `✦ Told agent 3 (reviewer)`.

### What an agent answered

- **It is a command block with no command in it**, because to the reader an agent is work
  that was started and came back. The `$` row says `reviewer agent completed` in `PROSE`,
  with the mark and the time it took against the right edge as a command has them, and the
  words are under it in `DIM`, where output sits. An agent without a name of its own is
  `Agent 3 completed`. The owner's `◆` and this session's `●` stay off it: each would claim
  the words for someone who did not say them.
- **The row says how it ended.** `completed` with `✓`, `failed` with `✗` and its words in
  the alert tone, and `was stopped`, `was stopped by a limit`, or `was cut off when Servo
  exited` with `■`. Where the log does not say, as in a copy of a conversation, it is
  `answered`, with no mark.
- **It folds as output does.** One clipped row with `(+ N lines)` against the right edge.
  Opened, it is laid out as markdown in `DIM` with the role colours stripped, as a
  thought is. In condensed mode a completed one also folds into the
  [Transcript Rollup](#transcript-verbosity), and any other stays.
- **One block for each agent**, in the order the message names them.
- **`🝔` stays unused here.** A block needs no second mark.

### The line that names what to type

- **The thing you type is `ACCENT`.** Any line that names a command to run next
  marks that command, and only that command, in `ACCENT`: the parting
  `Resume with: servo session resume <id>` is the shape, and a second line of the
  same kind reads the same way. The words around it stay as they were — this is a
  sentence with something to type in it, not a highlighted block.
- **The id is part of the command.** It sits inside the same span, not dimmer and
  not wrapped: the whole of what a reader has to copy is one run of text.
- **One decision, two writers.** The run draws it from `cli/src/style.rs` and the
  surface from `plugins/tui/src/notice.rs`, each through a single function, so no
  site spells the line itself. Both take the same colour decision the failure
  lines take — a pipe, `NO_COLOR`, `dumb`, or a test binary gets no escape — and
  both paint from the theme's roles: `Error:` in `ALERT`, `Hint:` in `DIM`, the
  command in `ACCENT`. The command line uses the configured theme once a run or
  the surface has read it; before that, and in every other verb, it uses `ansi`,
  the terminal's own 16 colours.
- **Inline values are cyan on stdout, and feedback is plain.** Help, reports,
  prompts, and values a command prints on stdout mark a value the reader
  identifies or copies — a secret name, a command, a flag, a config key, an
  example — with backticks, and the command line renders each span in `ACCENT`
  without the ticks; a stream that takes no color gets the words with the ticks
  dropped, never the markup. Warnings, `Error:` and `Hint:` lines are feedback,
  not prose markup: the ticks are dropped and every word keeps the line's own
  tone, with no cyan spans. JSON or event output is never rewritten.

### Picker

- **A box over the transcript**: the field's rounded, dim border language at a
  smaller size, the question on its top edge (`╭ Resume which session? ─────╮`),
  cleared underneath so nothing shows through.
- **It takes the place of the prompt field**, at the field's width, because it has the keyboard and the conversation above
  stays readable. A picker that filters what is typed stands above the field instead. A box is
  the surface stopping to ask something, not the first block of the conversation:
  pinned to the top of the transcript it reads as output that arrived, and a
  reader who had scrolled away would find the question above where they were
  looking. Every box the surface floats — `/resume`, `/model`, and whatever a
  plugin asks with — is centred by the same measurement.
- **The question is on the top edge and the keys are on the status line**, as for the field. They are read from the keymap, so a
  key moved in `keybinds.json` is the key named, and a part whose action has no key is left out.
- **A destructive step is confirmed here, never by typing a word.** The first
  row keeps (`Keep`, then what keeping means), so the `Enter` that opened the box
  cannot go ahead, and the row below says what will be lost.
- **One line per row.** The label at the left, the row's detail beside it in
  `FAINT`, and the trailing column against the right edge in `DIM` — `/resume`
  puts the session id there. Nothing doubles the height of a row.
- **The detail is a date and a model, once.** Today reads as a time (`14:02`),
  this year as a date (`Feb 26`), older with its year (`Feb 26 2024`). When a row
  has no room for a date and a few cells of model, the detail is dropped rather
  than cut down to a dangling separator.
- **The trailing column gives up its cells before the label does**, capped at a
  third of the row and middle-truncated keeping both ends, because a cut id still
  reads as an id. A column wider than that is a column of ids with nothing beside
  it.
- **One width, computed once.** The top seam, both side bars, the bottom seam,
  the footer and every row's fill come from the same measurement, so the band
  spans exactly the inner width and there is never a bar at the box's edge with
  the rows stopping short of it. The box is re-measured on every frame, so a
  resize while it is open repaints at the new width.
- **The selection is the completion list's**, from the same code: the active
  theme's `Selected` fill (`#2f293a` on `dark`) and a bright left edge, plain right
  edge, one row and not two.
- **A choice that can be seen is previewed.** A command may ask for a picker that
  opens on a given row and shows the effect of the row under the cursor each time
  it moves (`FrontendServices::pick_previewing`). `/theme` is the one that does:
  the whole screen is restyled as the cursor moves, `Enter` keeps the theme, and
  `Esc` puts the original back. What the preview changed is the command's to undo.
- **It never takes the screen.** At most ten rows, and a longer list puts its
  window on the bottom edge as `1–10 of 24` in `FAINT`. It never covers the
  status line.
- **Keys:** `j`/`k`, Down/Up, `Enter`/Space, Esc (and `Ctrl+C`), and the
  [scroll keys](tech/surfaces.md#scroll-keys). Nothing else.
  The wheel moves the cursor a row a notch and stops at the ends, where the keys
  wrap.
  These are the `picker` context's defaults and the only context where a plain
  letter can be bound, because a box has nothing to type into; a modifier held
  with a bound key is ignored, so `Ctrl+J` moves like `j`.
- **It scrolls** rather than growing past the terminal, and the field's caret is
  not drawn while it is up.
- **A row with no title of its own reads `untitled session`.** That is the store
  saying the session has no first message yet, not a label the surface invents.
- `/sessions` with words that fit several titles is this box, while the whole list
  is [a screen](tech/sessions-screen.md). A command hands over rows and waits, the
  surface draws and moves it. It offers every checkout of the repository, and a row from another
  checkout starts its detail with that checkout's folder name.

### Aside sidebar

- **An answer that is not part of the conversation.** `/btw` and any command that
  calls `FrontendServices::aside` open one: a panel with a rounded dim border over the
  right of the transcript, cleared underneath, holding text instead of rows. Nothing is
  added to the transcript, and closing it leaves the rows that were there.
- **From 130 columns it stands beside the conversation.** It takes two fifths of the
  terminal, from 50 to 80 columns, and all its rows inside the margin. The conversation and
  the lines around it keep their own limit in what is left, move over, and wrap again, so
  nothing is hidden. The two are centered together. Closing it puts everything back.
- **The line that asked is not echoed.** `/btw` leaves no `◆` line behind it. Up recalls
  the line.
- **On a narrower terminal it lies over the conversation.** It goes from the title line down to the prompt
  field, over the dock and the activity row, and is half the width of the conversation but at least 50
  columns. Below 60 columns it takes them all.
- **One size, from the terminal alone.** It does not resize when the answer lands.
- **The conversation keeps drawing.** The transcript is still live. The prompt field stays in view with its draft, and
  without its caret.
- **What it is, then what was asked.** `Side question` in bold `PROSE` (`Answer` for any
  other command) with the age in `FAINT` against the right edge (`just now`, `12s ago`,
  `4m ago`), over a `FAINT` rule. These two rows stay while the rest scrolls, and are left
  out when the panel has fewer than seven rows. Under them is the whole question in
  `STEER`, a blank row, and what came of it.
- **Three states.** Pending shows the spinner of the readout and `Thinking`, and no
  age; answered shows the reply rendered as markdown the way a reply is; failed shows the
  failure in the run's vocabulary (`▲ Error:` in `ALERT`, wrapped at the body column, then
  `✦ Hint:` in `DIM`). An answer longer than the panel scrolls, and the window shows on the
  bottom edge as `1–10 of 24` in `FAINT`, the picker's mark.
- **The status line teaches its keys, not the field's**, built from the keymap:
  `Ctrl+C Stop  Esc Close` while pending, `c Copy  p Put in prompt  Esc Close` once
  answered, with `↑↓ Scroll` first when the answer overflows, and `r Ask again  Esc Close`
  after a failure.
- **Keys:** these are the defaults of the `aside` context's actions, and they move
  like any binding, except the first two. `Esc` closes and `Ctrl+C` stops a question that
  is out, or closes an answer. `c` copies the answer as markdown, `p` adds it to the draft
  in the prompt, a blank row apart, and closes, and `r` asks again after a failure.
  Up/Down and `j`/`k` scroll a row; PgUp/PgDn and `Space` a page; Home/End the ends. The
  [scroll keys](tech/surfaces.md#scroll-keys) scroll it too. `Enter` does nothing, and
  nothing else reaches the field or the turn running behind it.
- **It is modal, except to a question that holds a command.** A sandbox rerun or a
  permission question that arrives while it is up is answered first, and the panel is
  still there after.
- **The wheel scrolls the answer** while there is more of it than the panel shows,
  and the transcript behind when the whole answer is in view.
- **Closing a side question does not stop it**
  ([ADR-0100](adr/0100-a-side-question-outlives-its-sidebar.md)). The attention line then says
  `/btw is still thinking` in `DIM`, and once it lands `/btw has your answer` in `STEER` or
  `/btw could not answer` in `WARN`, until `/btw` with nothing after it opens it again.
- **What was done is said on the attention line until the next key**, or until it [fades](#the-attention-line), in `DIM`: `Copied the
  answer`, `The answer is in your prompt. Nothing was sent`, `Stopped the side question`.

### Owner question box

When a hosting command asks the owner a question through `ask-user`, the box takes
the prompt field's place in the same rounded frame and dim border as the field.
Its title is `Question` unless the model supplied one with `-t`; the sanitized
title sits in the prose tone on the top edge when the width fits it, otherwise the
top edge is a plain border. It is a distinct surface from the approval box: it
never carries the `?` mark, the disclaimer, the approval choices, the send arrow,
or a tone that reads as consent. While the box is visible, the activity line
directly above it shows a spinner and dim `Waiting for your answer` in place of
the turn's ordinary status, unless an OS keychain wait takes the row with
`Waiting for you to unlock the keychain`.

[Several questions in one box, a recommended choice, previews, and a question that waits](tech/questions.md) add to the box:

- **The row of titles** has one mark for each question in `ACCENT`: `✓` answered, `●` in view, `○` still to come. The title in view is bold and the others are `DIM`.
- **The summary** is titled `Your answers`. `Not answered` is in the alert tone, so that nobody sends it by mistake.
- **`recommended`** stands `DIM` behind its choice, and gives way first when the row is too narrow.
- **A preview** has the label `Preview` in `DIM`, and stands beside the choices from 100 columns on and below them in a narrower terminal.
- **A question that waits** is one row above the prompt field, `Naming waits for your answer  Ctrl+Y Answer`.

- **The question shares the box with its answer or choices.** The question is
  drawn in the prose tone after terminal instructions are stripped and is wrapped
  to the inner width. One of the model's is [Markdown](#markdown), diagrams included. When the
  box cannot show all of it, it scrolls over a dim `Lines 1-8 of 20, PageUp/PageDown to scroll`,
  and the sentence that asks, when it ends the question, stays in view below that line.
  It keeps at least one row, and the answer or choice list gets at least half
  the body rows when space allows, so the thing being answered is never hidden
  behind the question. A blank row separates question and answer when the box has
  at least three rows and both have content.
- **A free-form question is a multiline editor.** It is the prompt's editor: a
  caret, held text, and its editing keys, wrapped in the same inner width. When
  empty it shows `Type an answer.` in the dim tone, or `Type a non-blank answer.`
  in the alert tone after a refused blank submit. The box shows as many draft rows
  as fit and scrolls around the caret.
- **A choice question lists one-line choices and optional context.** A single-select
  question [marks the current row](#questions-and-lists) and submits it on `Enter`. A
  multi-select question starts each row with the mark of a [task list item](#markdown)
  (`✓ ` in the accent tone or `○ ` dim), toggles the current row with `Space`, and
  submits every checked choice in offered order on `Enter`. The words of a choice are
  in the prose tone. `j`/`k` and the arrow keys move the choice. Choices are clamped to
  their row and scroll around the current one. A multi-select submit with nothing checked
  stays in the box with the alert `Select at least one choice.` when there is room.
- **Choices can stand in groups.** A dim heading stands above each group, and a blank row sets it apart from the choices
  before it and from those after it that have none. The headings take no cursor and scroll with the choices.
- **What is said of the current choice** stands below the choices, dim, after a blank row when there is room. It takes as many
  rows as the longest one needs, so the box keeps its height as the selection moves, and it stays in view while the choices
  scroll.
- **Choices can start checked** in a multi-select question, as the ones do that a [critic](tech/critic.md) found and the model
  agrees with.
- **A choice question offers an optional context field.** Below the choices and
  alert, separated by a blank row, when the body can hold them, that row, and a
  context row, it shows no label and a dim placeholder
  `Tab to add additional context.` while unfocused and empty; it yields before
  any choice or alert on a small box. `Tab`/`Shift+Tab` toggles
  focus between the choices and context. Focused context places the caret, shows
  `Type additional context.` while empty, and accepts the prompt's editing keys,
  paste, wrapping, scrolling, and `Shift+Enter` newline. Editing keys do nothing
  while the choices are focused. `Enter` submits from either focus, carrying any
  non-blank context with the chosen choices.
- **A secret is typed in a masked field.** The box of a plugin's question for a [key](tech/web-search.md#key) shows `32 characters`
  in place of the text, and `Paste it here` in the dim tone while it is empty. The field is one line: a line break in a paste
  becomes a space, and `Shift+Enter` does nothing.
- **A question from an agent** has the `Agent:` row of the [permission box](#permission-box) above it, with a blank row between.
  `Ctrl+C` then stops the agent's command and not the turn.
- **What there is to know before answering stands under the question**, after a blank row: facts with their names `DIM` in a column
  of their own and those that deserve a second look in `WARN`, notes in `DIM`, and rows as a [widget](#widget-lines) draws them. A
  question whose title says all of it, such as `Turn on staging?`, does not repeat it inside the box.
- **An answer that did not do is asked for again.** Why stands on a line of its own below the question, in the alert tone, and the
  field is empty.
- **The status line carries the keys.** A plugin's question can have its own words for the keys that answer and refuse, such as
  `Enter Check` and `Esc Back`. Otherwise free-form teaches `Enter Submit`,
  `Shift+Enter Newline`, and `Esc Decline`; single-select choices teach
  `↑↓ Move`, `Enter Choose`, `Tab Context`, and `Esc Decline`; multi-select
  choices teach `↑↓ Move`, `Space Toggle`, `Enter Submit`, `Tab Context`, and
  `Esc Decline`; focused context teaches `Enter Submit`, `Shift+Enter Newline`,
  `Tab Choices`, and `Esc Decline`. The key caps come from the live keymap and
  an action with no key is left out. The prompt's movable alternate submit still
  submits. `Esc` declines, a refused blank answer stays in the box, and `Ctrl+C`
  interrupts the turn and cancels the question.
- **The timers step aside.** While the question box is visible, every duration
  timer is hidden — the turn's readout clock, live thoughts, running commands, the
  folded-group `Thought for`, and settled tool summaries — and they return when
  the box closes; the cached frame is invalidated when that visibility changes.
  A settled thought line reads `Thought` meanwhile and keeps its reasoning token
  count, which is not a clock.
- **It never looks like approval.** An approval or startup box takes precedence
  and hides the question without discarding its draft, chosen rows, or context,
  restoring it when the higher box closes. Replaying a resumed log never opens the box for a
  question that was already resolved or cancelled.

The wheel over the box moves it: to the next or previous choice, or to the next
or previous line of a written answer, stopping at the ends. Anywhere above the box
it still scrolls the transcript, which is what a person reads to answer. The
approval box takes the wheel the same way, to scroll a command too long to show,
and never to move the choice: a scroll nobody meant must not change what `Enter`
grants. Over the trust question it does nothing, for the same reason. The two
choices of the question before leaving, which grants nothing, move under it as
under the arrows, without wrapping.

### Plan review

A [plan](tech/plans.md#the-review) that waits for the owner takes the whole screen. The same screen shows one that is worked on.

- **The tabs are on top**: the plan, its tasks, and each file. The one in view is in `ACCENT`, with a `DIM` note such as the number of tasks.
- **Tasks have their marks**: `○` `✓` `…` `✗` `–`. A line of characters joins a task to the next, a bent one to those below it, and a frame holds tasks that can be done in any order. The words of one that is done are `DIM` and struck through. Reasons are `DIM` below the task, and numbers aren't shown.
- **The title is said once.** It is on the first row, in bold, so the text begins with what follows its heading. The number of tasks is on their tab, so no row over the tasks repeats it. A title too long for the first row keeps the heading.
- **A line in the transcript about a task** begins with `Task:` in the color of its mark.
- **A dim line** divides the tasks from the text, which has the look of a [reply](#markdown).
- **The notes box** is always at the bottom, with the frame of the prompt field. `Enter` turns it into the answers, with the notes below them. No answer is marked while there are notes.
- **What waits** is one row above the prompt field, `A plan waits for your answer  Ctrl+Y Review`.
- **Over the prompt field** stands `Planning` in `ACCENT`, `Plan: Needs you` in `WARN`, or `Plan: 4 of 7, 1 failed`, with the failed ones in the alert tone.

### Questions and lists

Every box that asks something or lists something has the same look, whichever part of Servo draws it:

- **The current row has the `Selected` fill and a bright left edge**, and nothing else: no pointer, no
  other color, no indent. Without exact colors, and with `NO_COLOR`, the row is reversed. `ACCENT` in a
  row is only the `✓` of something checked.
- **The title is in the top edge**, `╭─ Title ─╮`, in `PROSE` for a question.
- **The status line names the keys in one order**: `↑↓ Move`, `Space Toggle`, `Enter`, `Tab`, and `Esc`
  last. `↑↓` is shown for a list where `j` and `k` move too. `Esc` on a question is `Decline`, except
  where it only closes something.
- **A search that finds nothing says `Nothing matches`.**
- **The arrows go round at the ends and the wheel stops there.** The question before leaving does not go
  round.

### Trust question

Asked before the first session of a project that is not trusted. The box takes the prompt field's
place, in the same rounded frame, with the question in its top edge:

```
╭─ Trust this project? ────────────────────────╮
│ Project /Users/ada/src/servo is not trusted. │
│ Press ↑ or ↓ to choose, then Enter           │
│ Trust                                        │
│ Decline and quit                             │
╰──────────────────────────────────────────────╯
```

- **Nothing is marked when it opens.** Both choices are in `PROSE`, so neither looks like the answer
  that is expected. A choice that an arrow marked is [the current row](#questions-and-lists).
- **The detail is `DIM` and the question `PROSE`.** A question too long for the edge is asked above
  the choices, and the edge is plain. What the config sets comes first in the detail. On
  a short terminal the detail gives up rows from its end, marked with `…`, before anything else goes. When none of it is left, the title starts with `… `.
- **The status line teaches** `↑↓ Move`, `Enter Choose`, and `Esc Decline`. While nothing is
  marked it leaves out `Enter Choose`, because there is nothing to choose yet, and the box says
  `Press ↑ or ↓ to choose, then Enter`.
- **There is no caret.** What is typed goes to the prompt, which is back with it after the answer.

Its words are in [configuration](tech/config.md#trust-messages), and its keys in
[surfaces](tech/surfaces.md#trust-question).

### Permission box

When a line needs permission before it runs, the box takes the prompt field's place in the
same frame as a sandbox rerun, titled `Run this command?`, or `Run this command again?` when
the line already ran once and was stopped at a guarded file.

- **It shows the line, not a description of it.** `Command:` is followed by the whole line with
  the part that raised the question underlined. Under it is one row for each command or file, with
  the entry and its file, or the mode, that asked. The model's own description is never shown. A
  call that names a folder to run in shows it on a `Folder:` row under the line.
- **A command in a [named shell](tech/named-shells.md)** has a `Shell:` row above `Folder:`, which is
  always there. When earlier commands in that shell changed variables, a `DIM` row names them,
  because one of them can change what the line does.
- **A question from an agent** has an `Agent:` row above the line, with the agent's number in `ACCENT`
  and its name, and always shows the folder, as the one any link leads to. While one waits, the status line says
  `1 agent needs permission` in `WARN` and teaches `Ctrl+Y Answer`. The box never opens over a draft
  ([when it opens](tech/permissions.md#questions-from-agents)).
- **What cannot be seen is written out.** Control characters, unusual spaces, and zero-width
  characters show as escapes, such as `\u{1b}`, so a line cannot hide or imitate anything.
- **`No` comes first and is selected.** `Once`, `This session`, and `Always` follow, each only when
  it can settle the question. Until the end of the text has been on screen, `No` is the only
  answer, and `Enter` does nothing for the first 500 ms, so a key meant for the field cannot
  approve. A key typed [before the box was on screen](tech/surfaces.md#keys-typed-before-a-box)
  does nothing but refuse, the 500 ms are counted from there, and a
  [held line](tech/surfaces.md#held-lines) waits while the box is up.
- **`Tab` from the answers takes a reason** for the model, on one line. `Esc` answers `No` from
  anywhere, and the status line calls it `Esc Decline`.
- **`This session` and `Always` ask for a glob for each command.** Each starts as a suggestion and
  is edited in place, and the row under it says whether it still covers the command. `Always` also
  shows the entry it will add. An invalid glob cannot be accepted. One that no longer covers the
  command can, with the warning on screen.
- **A [workflow that the model starts](tech/workflows.md#when-the-model-starts-one)** has the same box
  under `Start <Name> workflow?`, with the name in bold `WORKFLOW`. Quiet labels stand at the left:
  `Description`, `Inputs`, `Steps`, `Limits`, and `Updates`, with a blank row between them. A warning is
  in `WARN` under the description. The names of the inputs are in `WORKFLOW`, their `=` is `DIM`, and a
  file is an `@path` in `STEER`. The steps are a diagram: an agent's name is in `STEER`, a command's in
  `ACCENT`, and a question's in `WARN`. A label stands over its part where the box is narrow.
  The answers are `Start`, which is selected, `Start, and always allow Servo to run this workflow`, and
  `Cancel`. They are there before all of the box has been on screen, no glob is asked for, and
  the status line says `Esc Cancel`.
- **Several wait their turn**, oldest first, and the top edge counts them (`1 of 3`). A sandbox
  rerun and the question before leaving come before them, and an owner question after. Whatever is
  behind keeps what was typed into it.
- **The wheel over the box scrolls the line** and what raised the question when they do not fit,
  as in the approval box, and never moves the choice.
- **An answer leaves one quiet line** in the transcript, such as
  `Allowed for this session: git push`. A refused line reads as the reason the model was given.

### Question before leaving

- **It has the field's place**, in the same rounded frame, drawn as the
  [trust question](#trust-question) is: `Still running: 1 turn, 2 agents, 1 job` in `PROSE`,
  a blank row, then `Detach   keep working, come back with servo session resume`,
  `Stop     end everything and quit`, and `Cancel`. The title is `Leave Servo?`.
  `Detach` is chosen when it opens. The question names only what there is, singular
  at one. A `!` command is `1 command`.
- **The status line teaches** `↑↓ Move`, `Enter Choose`, `Esc Cancel`, from the picker's
  keys. `Esc` and `Ctrl+C` both cancel, so a second `Ctrl+C` is never a yes. Any other key
  is dropped, and so is a paste.
- **Nothing unseen is confirmed.** An arrow counts only when it was
  [typed with the box on screen](tech/surfaces.md#keys-typed-before-a-box), and `Detach` and
  `Stop` can be taken only once the box has been there for 500 ms. `Enter` takes only a choice the last frame showed, and
  a held Enter's repeats take nothing. Some terminals report a repeat as a new press, so
  both also want half a second without an `Enter` before the one that takes it. A short
  terminal gives up the blank row first.
- **The counts are live**, and once nothing is left the surface leaves: the person
  already asked to, and there is nothing to ask about.
- **An approval request goes over it** and gives the place back; a permission question and an
  owner question wait under it.

### Force-stop question

- **A three-row rounded box in the place of the field**, with `╭ Stop background jobs? ─╮` in the picker's
  dim border language and the title in `PROSE`. Nothing is drawn when the band is
  shorter than three rows or narrower than twelve cells.
- **The body says** `1 background job still running` or `N background jobs still running` in `PROSE`, with `DIM` side borders.
- **It is modal and consumes every key.** `Enter` (`force_stop.confirm`, fixed)
  force-stops every running background job. `Esc` and `Ctrl+C` (`force_stop.cancel`,
  fixed) close the question without stopping anything. Any other key closes it
  without an action and does not reach the field, and a paste is dropped. `Ctrl+C`
  cancels only the question and does not interrupt or exit, and the field's caret is
  not drawn while the question is up.
- **It opens on `Esc` while the session is idle and background jobs run.** It closes
  on its own when the running count reaches zero. A failure while stopping is
  reported in the transcript as `could not force-stop background jobs: <error>`. The
  status line teaches `Enter Force-stop` and `Esc Cancel`.

### Keybinds screen

- **One rounded box over the whole band between the title line and the status line**,
  `╭ Keybinds ─╮`, in the picker's dim border language with the title in `PROSE`.
  Unlike a picker it is not centred and does not float: it covers the transcript
  and the field, because it is a screen of its own and not a question asked over
  the conversation. It is exactly the band it is given, so a short terminal gives
  up list rows and the message line and the bottom edge stay where they are; a
  terminal too small for the box draws none.
- **No field caret.** The box's own caret sits on the search line during a search,
  and there is none in the list or while it waits for a key or an answer.
- **The search line comes first**, with a blank row above and below it in a box of 14
  rows or more. It says `/ to search` in `FAINT` until a search begins, then
  `Key, action, or context` in `FAINT` until something is typed, then what is typed in
  `PROSE`. Once something is typed, `N of 57` (the rows matching, of all of them) is
  held against the right edge in `FAINT`. A search nothing matches is one `FAINT` row,
  `Nothing matches`.
- **The actions are grouped by where they work**, each group under its name in `DIM`
  (`Prompt`, `Transcript`, `Transcript cursor`, `Completion list`, `Picker`, `Approval question`,
  `Answer sidebar`, `Owner question`, `Force-stop question`, `Agents`, `Diff`,
  `Sessions`), with a blank row
  between two groups in a box of 14 rows or more. The rows are in the order of the
  table, never the order the code branches, and a group that a search leaves empty has
  no heading. Three cells, left to right: the keys, the label, and `Fixed` against the
  right edge on an action that cannot move. The keys are
  spelled as a chord is read (`Ctrl+Shift+Up`), several joined with `, `: each key
  cap in `KEY` green with the `+` in `PROSE`, and `no key` in `FAINT` when the
  action has none. The label is `PROSE`, or `ACCENT` on a row
  whose keys differ from the defaults, and `Fixed` is `FAINT`. The keys column is as wide as its widest cell over every
  row, not the rows on screen, so it does not move as the list scrolls; on a
  narrow terminal the columns give way for the label, which keeps at least ten cells:
  `Fixed` goes first, and only then are the keys cut with `…`, so
  a row never leaves the box.
- **The selection is the completion list's and the picker's**, from the same code
  (`list::row`): `#2f293a` fill and a bright left edge, plain right edge, so a choice
  looks like the same kind of object wherever the surface offers one.
- **One message line under the list** says what the screen is waiting for or what
  just happened. What it awaits (`Press the new key for New line, replacing
  Shift+Enter`, `Ctrl+B already runs Page up. Move it here? (Page up keeps PageUp)`)
  is `PROSE`, and a key refused while it waits rides ahead of the prompt in the same
  tone, since the wait goes on. A refusal made while browsing (`Interrupt is fixed
  and cannot be changed`) is `WARN`, and what a change did (`Browse the
  conversation is now Ctrl+T`) is `DIM`. The line is blank otherwise, and it is always there, so
  nothing under the list moves when it fills.
- **The bottom edge names the window** in `FAINT` when the list is longer than the
  box, as a picker's does (the first row on screen, the picker's range dash, the last,
  then `of` and the total: rows 1 to 17 of 57), and is bare otherwise.
- **The status line teaches the screen's own keys**, not the field's: `Enter Rebind`,
  `Ctrl+R Reset`, `Esc Close`, which is `Esc Back` in a search; `Esc Cancel` while it waits for a key; `Enter Move`
  and `Esc Keep` while it asks about a conflict.
- **Keys:** the list has the keyboard when the screen opens, as in the sessions screen.
  Up and Down, or `k` and `j`, move and wrap, PageUp and PageDown move by a box, Home and
  End jump to the ends, Enter starts a rebind, Ctrl+R resets the row, `/` begins a search,
  and Esc or Ctrl+C closes. In a search every plain character is text and the other keys do
  the same, except that Esc or Ctrl+C goes back to the whole list, on the row that was
  found. These are the screen's own keys and cannot be moved from the file. The wheel moves the
  cursor a row a notch while the screen is browsing.
- **`ACCENT` here means a person's own.** It marks the label of a row whose keys
  are not the defaults and nothing else on the screen; every key cap stays `KEY`.
- `/keybinds` is this screen. The surface draws and moves it itself, as it does a
  picker, and the session's output waits until it closes.

### Agents screen

- **The `/keybinds` box over the same band**, `╭ Agents ─╮`. It lists every agent of the
  tree, each under the one that started it, two cells further in per level. A session
  with none is one `FAINT` row, `No agent has been started in this session`.
- **A table with `FAINT` headings**, from the page's column code: `Agent` (id and label),
  `State`, `Time`, `Requests`, `Cost` once any is known, and `Now`. `Now` is `read-only` or
  `read-only (not enforced)`, the branch, and what the agent is doing or why it ended,
  joined with ` · `. On a narrow terminal cost, then requests, then time are left out
  before `Now` has less than 24 cells.
- **The line under the list** is all of what the chosen row had no room for, with the
  task; or the question `Stop agent 1 (reviewer) and the 2 agents below it?` in `PROSE`;
  or what just happened, in `DIM`, or in `WARN` when it was refused.
- **It keeps itself current**: rows change under the cursor, which stays on its agent. A
  row's clock is whole seconds, and an unchanged list draws no frame.
- **Enter opens one agent's conversation**: the transcript, activity row, and field of
  this surface in one box, `╭ Agent 1 (reviewer)  running · 1m 20s · 12 requests ─╮`, with
  the field as its foot (`├──┤` is the seam). The row above the field says what a message
  would meet (`A message puts it back to work`) and what one did (`Delivered: agent 1
  reads it before its next request`, `Not sent: ` and the reason in `WARN`, with the
  words put back in the field).
- **Keys** are the `agents` context in the list and the field's and transcript's own in a
  conversation. The status line teaches `↑↓ Move`, `Enter Open`, `x Stop`, `Esc Close`;
  `Enter Stop`, `Esc Keep`; and `Ctrl+O Browse`, `Enter Send`, `Esc Back`.
  The wheel moves the cursor a row a notch, stopping at the ends, and scrolls a
  conversation; it does nothing while the screen asks about its row.
- **It steps aside** for an approval request, a permission question, or an owner question and comes
  back as it was.
  The session behind it goes on being read.

### The diff screen

- **The `/keybinds` box over the same band**, `╭ Diff · 3 files · +5 -2 ─╮`, with `still running` in
  `ACCENT` after the totals while the last turn runs. What the screen has to say, such as
  `Files changed since you opened this  Ctrl+R shows them`, is the first row.
- **An open file puts the [path](#a-page-to-look-through) on the edge**: `╭ Diff › Last turn › shop/totals.py › change 1 of 1 ─╮`.
  An agent's own copy is one more part. The list has no path, for the tab in use names the view.
- **The views on one row**, the open one in `PROSE` and the others `DIM`, and under them one `DIM`
  sentence with what is compared.
- **The files by folder**, each folder a `FAINT` heading with a blank row before it. A row is the
  status letter (`A`, `M`, `D`, `R`), the name, and the counts at the right. `A` is `USER`, `D` is `ALERT`,
  and the others `DIM`. The row under the cursor has the selected fill.
- **The file beside the list** from 110 columns up, behind a `FAINT` rule. It begins with the file's path, which
  an open file has on the edge instead, and its counts, then `Changed by` in `FAINT` with the command's description in `ACCENT` and the time.
- **A line** has its number in `FAINT`, its sign, and its code. A removed line has the old number,
  and an added one the new. Added and kept lines have syntax colors, and removed ones are `DIM`, so
  what is there now reads first.
- **The tint** fills an added line with 15% of `USER` over the page and a removed one with 15% of
  `ALERT`. Prose on it still reads at 7:1 in every built-in theme. It is drawn only with exact tones,
  and not with `tui.diff_tint: false`. The line under the cursor of an open file has the selected fill
  in place of it.
- **The words that make the difference** in a line that replaced another have 34% in place of 15%, and
  those of a removed line are `PROSE`. Where there is no tint they are bold and underlined.
- **A comment is under its last line**, from where the code starts: `You` in `STEER`, `on 3 lines` in
  `FAINT` when it is about several, and its words in `PROSE`. A row in `WARN` says when it may be out of
  date. While it is written its row is the field, with `Your comment` in `FAINT` when empty.
  Selected lines all have the selected fill.
- **Comments not sent are counted** in `STEER`: `2 comments` before a file's counts, and
  `2 comments not sent` at the right end of the top edge.
- **The status line teaches** `Enter Open`, `Tab View`, `/ Find`, `i Why it changed`, `Esc Close` in the
  list, and `[ ] Change`, `← → File`, `e Editor`, `Space Select`, `c Comment`, `Esc Back to files` in a
  file. `s Send 2` is before the last while there are comments. While one is written it is
  `Enter Save`, `Esc Cancel`.
- **It steps aside for nothing but the question before leaving.** A question that waits behind it is one row
  in `WARN` on top, `? Servo asks: <what>  Close this screen to answer`.

### The cost screen

- **The frame of the diff screen**, `╭ Cost · $1.84 of $5.00 · still running ─╮`. The amount is `DIM`, and `WARN`
  when it is `Unknown` or from 80% of the limit. The path on the edge, the row for a question that
  waits, and the views on one row are the same.
- **The list** begins with `≡ Whole session` in `ACCENT`, set apart by a blank row. An agent is `◇` in `PASTE`,
  two cells further in than the one that started it, the session itself `●` in `ACCENT`, and a message
  `◆` in `USER`. The amount is at the right in `DIM`, or `Unknown` in `WARN`. A long name is cut at its end.
- **The details beside the list** from 110 columns up, behind a `FAINT` rule. The name and the amount are
  bold, and each heading is bold in `PROSE` with a blank row before it.
- **A limit** is a bar of at most 40 cells in `ACCENT` over a `FAINT` track, its percent rounded down, and under it
  `$1.84 of $5.00` in `DIM`. From 80% the bar and the percent are `WARN`.
- **What it went on** is a bar for each part against the largest, with no track: output in `USER`, cache reads in
  `ACCENT`, cache writes in `WARN`, and new input in `STEER`, each with its amount.
- **The status line teaches** `Enter Steps in /inspect`, `Tab View`, `Esc Close`. In a narrow terminal it is
  `Enter Details` first, and `Esc Back to list` over the details.

### The usage screen

- **The frame of the cost screen**, `╭ Usage · $27.90 ─╮`, with the scopes in place of the views. The amount is `WARN` when
  a price is missing, as `Unknown` or `At least $27.90`. Under the scopes a `DIM` row says what is counted, and at its right
  the period or the number of messages. Inside a model or a day the edge names it, `╭ Usage › All sessions › Sonnet 5 · $24.50 ─╮`, and the scopes are gone.
- **The table** has the width of the screen. The names of its columns are `FAINT`, figures `DIM`, and the cost `PROSE`, or
  `WARN` with `Unknown` or a `+`. `≡ Total` is first in `ACCENT`, set apart by a blank row. Under 62 columns the
  tokens and the share from the cache are left out, and under 96 `From cache` is `Cached`.
- **A day** reads `Sun Dec 27`, with its year when that is not this one, then a bar of at most 40 cells in `ACCENT` against
  the most expensive day, its requests, and its cost.
- **Notes** follow the table: a price or a log that is missing in `WARN`, and the rest in `DIM`. The last row
  brings them into view.
- **The status line teaches** what `Enter` does to the row, `← → Period`, `Tab Scope`, and `Esc Close`, which is `Esc Back`
  inside a row and `Esc Stop` while logs are read.

### Page

A page is what a command shows when the conversation has no room for it: a prompt
to read, or a table of more rows than a choice can hold. It is the picker's box
at the size of the band, so the two read as one kind of object.

- **It fills everything between the title and the status line.** The title line and
  the status line stay, because they say where the surface is and what the keys do;
  the transcript, the dock, the activity row and the field are underneath and come
  back as they were. The field's caret is not drawn while a page is up. A band too
  small for its edges and a line between them (under 12 columns or 5 rows) draws
  nothing rather than a box with no inside.
- **The frame is the picker's**, from the same code: the rounded dim border, the
  title on the top edge with the keys beside it, and the rows on the bottom edge
  (`12–34 of 120` in `FAINT`) only while there is more than the page shows. The rows
  a short body leaves are rows of the box, never the transcript showing through.
- **The keys are on the top edge and teach what the next key does.** A table:
  `↑↓ move   Enter open   Esc close`; text: `↑↓ scroll   PgUp/PgDn page   Esc
  close`; an opened detail: the same with `Esc back`. At 60 columns the keys give way
  before the title does. The status line names the same three, with `Esc` as `Back`
  in a detail and `Close` everywhere else.
- **Keys:** `j`/`k` and Down/Up move a row or scroll a line; `PgUp`/`PgDn` and
  `Ctrl+F`/`Ctrl+B` move a page less one line of overlap; `Home` and `End` go to the
  ends; `Enter` and Space open a row that has a detail; `Esc` leaves a detail, then
  closes; `Ctrl+C` closes from anywhere. One row at a time wraps in a table, so
  holding the key does not dead-end; a page and the ends stop where the table does.
  Nothing else is a key. The wheel moves a table a row a notch, stopping at its
  ends, and scrolls text and an opened detail two lines a notch.
- **A table has headings and rows.** The headings are `FAINT` on a row that does not
  scroll. Every row is one line, the chosen one marked as the picker's is. A column
  is as wide as its widest cell; when the row does not fit, the last column gives up
  cells first (down to twelve), then the widest of the others one cell at a time
  (down to four), and only then the last again. A cut cell ends in `…`. A row with
  fewer cells than headings leaves the rest blank, and an extra cell is not drawn.
- **A detail is text, and the heading says whose.** Opening a row replaces the
  table with the row's detail, and the top edge reads `<title> › <first cell>`.
  An eager detail is already in hand; a lazy one is built only when its row is
  opened and held while it stays open, then dropped on back or close. The opened
  row is empty until its text is there, which `Esc` does not wait for. `Esc`
  returns to the table with the cursor on the row it left.
- **Text is drawn exactly as given.** It is wrapped to the page, at the last space
  that fits or at the edge when a token has none, and never cut; blank lines stay;
  a tab is four spaces. A line is measured as the renderer measures it, a symbol with
  its variation selector as one piece, so a line never runs past the edge. It is not Markdown, because what a record says is what the
  reader is there for. A page rewraps when the terminal resizes, and a scroll that
  was valid at the old width is pulled back inside the new text.
- **A character a terminal would act on, or that draws as nothing, is spelled, not
  sent.** An escape and the other control characters, the bidirectional marks and
  overrides, zero-width and word-joining characters, tag characters, the byte-order mark,
  soft hyphens, and the line and paragraph separators are drawn as `\u{1b}` where they
  stand, in cells, headings and details alike, so a record that came from a model or a
  command can neither move the cursor, reorder what is being read, nor hide text from
  the reader. The zero-width joiner is the one exception: an emoji sequence is made
  with it.
- **A page of parts says which part is being read.** Text about the thing read is
  `DIM`, so the thing itself is the only text in the page's own ink. A rule is one
  `FAINT` `─` line across the box. A named part carries its marker, such as
  `[core.base]`, in `DIM` at the right edge of its first row. A first row that
  leaves no two cells before the marker gives the marker a row of its own above
  it. While the view starts inside a named part, below its marker, the first row
  of the box holds the marker alone and the text starts under it, so a long part
  is still named and no text is ever covered.
- **It never reaches the model or the log.** A page is looked at and left.

#### A page to look through

`/inspect` and `/changelog` are a list with what is behind the chosen row beside it. It is the
page's box and its rules hold here, with these of its own:

- **A title is said once.** The top edge has it, and no row of the box repeats it. What is
  behind a row is headed by its name only beside the list, where the edge does not have it. The
  row under the cursor is not in the path, for the list marks it.
- **The path is on the top edge**, from the first thing a person goes into:
  `╭ Inspect › Fix the build › Run tests › Records ─╮`, in `DIM` with the last part in `PROSE`.
  A message and a step give way when it does not fit, down to 12 cells. What a person went
  into is never cut. Each part is a way back.
- **The views are on the first line**, each with its count, the one in use bold and
  underlined. A search stands at the end of that line in the steer tone, and what it found
  is reversed in the `WARN` tone.
- **A search goes to the next row that says it**, and leaving one goes back to the row that
  holds what it was on.
- **The top edge has the totals** of the level a person is at. The facts before a problem
  give way first.
- **110 columns hold both.** The list has five twelfths of the width, or half under
  headings, and ` │ ` stands between them. A narrower page has the list alone, and `Enter`
  puts what is behind the row in its place, as it does on a wide page.
- **A message is bold with a blank row before it**, and its steps are two cells in. An
  agent's name is in `AGENT`, which no other words on the page have.
- **Rows that stand in groups have a heading each**, in `DIM`, which the cursor passes over. In
  `/agents` and `/jobs` those are `Running`, `Ended` and, for agents, `You can start` and `External Agents`. The agents of a workflow stand
  under a row with its name, which is not in a color of its own. An agent at work is a `◆` in the paste tone (`◇` while it waits), and a command at work a green `●`, so the two never read alike.
- **A question over the page starts on the answer that changes nothing.**
- **A step the model is no longer sent is `DIM`**, with a `FAINT` `┊` in the two cells before
  it, so that the steps one summary replaced read as one stretch. Its mark and how it came
  out keep their tone. A compaction or a drop is `▰` in the steer tone,
  refused thinking is `▰` in the `WARN` tone, and a compaction that failed is `▲`.
- **A turn that ended early says so at its end,** in a row of its own: `■` for one that was
  stopped and `✗` for one that failed. What Servo added to a message is `FAINT` at the end of
  its row (`+ skill`), and never in the words of the person.
- **The status line has the keys**, since the top edge has the totals. When they do not all
  fit, `Enter`, `Tab`, `/` and `Esc` stay the longest.
- **A heading in the details is never in the ink of what it heads.** It is bold in the steer
  tone, and a `FAINT` `─` rule goes from its end to the edge, so it stays a heading without
  colour. What a row is called and the type of a record have the same form, with their time
  after the rule. Where the edge has the name, the time stands there without a rule. A heading that tells how something came out keeps the tone of that.
- **Details read from the top down:** headings, fields with their names in one `FAINT`
  column, a bar for a share of time, and a link in the accent.
- **Markdown in the details is drawn as a reply is**, so inline code is in the accent.
- **A record is laid out by field:** its type as a heading, its time and `seq` at the right, names
  in `FAINT`, numbers in the accent, hashes in `FAINT`, and text of several lines behind a
  `│`.
- **What is behind a row is asked for, not waited for.** It is empty until it is there, and
  every key works meanwhile.
- **A label names a group of rows.** It is no stop for the cursor, is not counted, and goes when
  no row under it is shown.
- **A page with one view has the line of views only while something is looked for.** An empty
  one says why in the command's words, or `There is nothing here`.

- **A changed file on a page** is a row of its own: `+`, `~`, or `✗`, the path, what becomes of it in
  `DIM`, and then its counts, added in `USER` and removed in `ALERT`, each in a column of its own. A
  path that does not fit is cut in its middle. The totals stand beside the heading over them.
- **Changed lines on a page are drawn as in [`/diff`](#the-diff-screen)**, with the same numbers, code
  colours, and tint. In `/undo`, `-` is what goes away and `+` is what comes back.

##### Acting on a page

- **The status row teaches the actions of the row and of the page**, four at most, after moving and
  `Enter`. `Ctrl+K More` lists all of them with their keys, when some are not taught.
- **`?` lists the keys of a full page** in a box over its middle: `ACCENT` keys, what they do in
  `PROSE`, and the way back last, which stays on a short screen. The next key or click puts it away.
- **`Enter` does the row's own action.** Where the details have no room beside the list, the first
  press opens them and the next one acts, so nothing is changed unread.
- **A choice about one row is a small list** under that row, or over it at the foot of the screen.
- **A question is a box over the page.** One step of several has the whole page, with the path to
  it on the top edge, and `Esc` goes back one step.
- **What was typed before a question was drawn answers nothing.**
- **An answer that is refused stays in the field**, with the reason in the `ALERT` tone under it until
  the next key.
- **While the command is at work the page can still be read**, and takes no other action. After
  200 ms an answered question goes, and the status row has the spinner and
  what is being done, from the action's own label: `••• Turning off` for `Turn off`, or `Working`
  where the label has no such verb. The row that is being changed has `⋯` in place of its
  mark, if it has one. Both are gone when the command says what came of it.

### Help screen

- **`/help` alone is a screen** in the `/keybinds` box over the same band, `╭ Help ─╮`.
  It lists and explains; it runs nothing.
- **The top edge says where the person is** once they go into a topic: `╭ Help › Files and git ─╮`, and
  `/worktree` after it where a command has the whole box,
  with ` › ` in `FAINT`, the last part in `PROSE`, and the ones before it in `DIM`.
- **Topics beside their commands.** The topics have 24 cells on the left: Sessions,
  Conversation, Model, Files and git, Background work, Permissions, Setup, and Other for a
  command that names none. After a blank row come what the person set up: Agents, then any
  other kind of command, then Skills. A topic whose commands are all missing is left out.
  The commands of the chosen topic are to the right of ` │ ` in `FAINT`, each a name and its
  summary on one line, cut with `…`.
- **What a topic is about is at the foot of the pane**, a sentence or two in `DIM` under a
  `FAINT` rule. Conversation adds `@` in `STEER`, `#` in `GITHUB_OPEN`, `&` in `SESSION`, `!` in `SHELL` and `/` in `ACCENT`, each
  with what it does. It gives way when fewer than four rows of the list would be left.
- **Enter goes into a topic**: its commands on the left, and all that is known of the chosen
  one on the right. That is its name in bold and its arguments in `DIM`, its summary, its other
  names, its details, and a table of its subcommands. An agent has its facts (model, access,
  commands, limits, skills, file) and its instructions instead. The names of commands and
  skills are `ACCENT` and those of agents `PASTE`. Headings are bold in `STEER` with a
  `FAINT` rule to the edge. Prose stops at 78 cells.
- **Enter on a command closes the screen and writes it in the field**, with a space after it
  when it takes arguments. A line that was there already stays, after it. Nothing is
  sent. An agent writes `/agents start --agent <name> `.
- **`/` searches everything**: commands, subcommands, other names, agents, skills, and the three
  signs. What is typed follows a `/` in `STEER` on the first row. A name that starts with it comes
  first, then a name or another name that has it, then a summary, then the rest of the help. What
  matched is reversed in `WARN`, in the list and in the help beside it. The bottom edge counts
  them (`4 found`) in `FAINT`.
- **Below 110 columns one list has the whole width.** The topics have the names of their commands
  beside them in `DIM`, and Enter on a command shows its help in place of the list; Enter
  there writes it.
- **The chosen row is the picker's**: the `Selected` fill, and a bright left edge. The bottom edge
  names the rows on screen (`1–20 of 34`) when the help is longer than its pane.
- **Keys** are written, not read from the keymap, as on the `/keybinds` screen. Up, Down, `j`,
  `k`, Home and End move; PageUp, PageDown and the transcript's scrolling keys scroll the
  help; Right and Left go in and back; Esc goes back one step and then closes; Ctrl+C closes. The
  wheel scrolls the help when it is over it, and otherwise moves the cursor.

### What a command prints of itself

- **`/help` takes a name or a path** and then prints. `/help sessions` answers for that command
  alone: the spelling it is typed by as a heading, its summary, then what the arguments do
  and what it refuses, and the other spellings it answers to. Those sentences are written as one
  short lead and then a bullet for each fact, never as a paragraph. A path reaches a subcommand
  directly, with or without its slashes (`/help jobs list`, `/help /jobs list`), and each word
  resolves through the command before it, aliases included under that parent. An unknown
  subcommand is reported under its parent path and points at `/help <parent>`; a name nothing
  answers to is reported as a name this build does not have.
- **Subcommands are a table with no header.** A command with subcommands lists them under
  **Subcommands** after its own details: one row each, with the parent path in its
  spelling (`/jobs list`). The name takes the accent and the arguments after it the dim tone, so
  the column reads as one clean list of what to type.
- **One row is one line.** A description that does not fit the terminal gives up its end, ending
  in `…`, before the row wraps. An alias is named at the end of the summary, backticked, and is
  kept until it would leave the description less than a dozen cells. A hint over
  thirty cells is shown as `[cmd]`.
- **The columns are the reply table's grid and fall back with it.** The `╭ ┬ ╮` / `│` /
  `╰ ┴ ╯` frame and its `─` rules are `FAINT`. Each column starts as wide as the widest cell in
  it, and any room left over goes to the last column. The widest give way when the table is too wide
  for the surface, so a cell wraps rather than running past the edge, and the row goes on
  under the cell it broke in.
- **A skill's own help is its metadata and files.** `/help <skill>` heads with
  the skill's spelling and description once, then its scope, path, full argument
  hint, and who may invoke it, and then its reference files (`./…`, the files a
  load would name, bounded and sorted). It does not repeat the description as
  detail.
- **What a command says is a sentence.** Everything a slash command prints is
  capitalised and ends without a full stop — *Model is currently set to
  `provider/model`* — because it is a line of the conversation, not a log line.
  The same applies to what a command says on the way out (`Error:`, `Hint:`,
  `Resume with:`) in both surfaces.

### Command block

- **Every mark shares one column.** `$` and `↳` sit in the cell the turn's `◆`,
  the reply's `●` and the thought's `◌` sit in, and their bodies start in the
  cell after it, so no block on the surface hangs off the left edge and the
  transcript has one edge rather than one per block type. The mark column is one
  constant and every block derives its inset from it, so a fifth block type
  cannot drift. The `$`, the turn's `◆`, the reply's `●` and the thought's `◌`
  are the same role in one column, so a reader learns the mark's tone once; `↳`
  stays `DIM` because it is a continuation of the `$` line rather than a mark of
  its own.
- **Description:** `$` in `ACCENT`, the description in `PROSE`, wrapping under
  the body column with the `$` on its first row only.
- **A [named shell](tech/named-shells.md)** is `[py]` in `PROSE` between the `↳` and the command, on
  its first row only. A command that started clean has none. `servo run` prints the same.
- **Status on the right edge:** one row if it fits beside a one-row description,
  otherwise its own row. `✓ 1.4s` with the `✓` in the mark's green and the
  duration in `DIM`; `✗ (exit 101)` with the `✗` in `ALERT` and the code in
  parentheses; `■ stopped` in `DIM`; `→ Job 3 · 2m` all in `DIM` for one that
  became a [background job](tech/long-commands.md), with how long it ran until then.
- **Running:** the spinner and, against the row's right end, what the
  call has cost so far, both in `DIM` — `••• 1.4s`, the same field and the same column a
  settled call reports, so a command's row reads one number before and after the
  answer comes. What works is quiet, and the mark takes a color when it is settled.
- **Composing:** the call as the model is still writing it — the same
  spinner, its description, and nothing else: no clock, no command
  row, no output row. **The description is the model's own sentence from the
  first fragment that carries it**, because the row's job is to say what is
  being done and the call has already said it. Until that fragment lands a `bash`
  call says `Writing bash command...` in dim italic as a placeholder, so it
  reads as something still being filled in rather than as what the command does;
  another tool keeps the generic `Writing a command`. The tool's name is still
  never the real description of the row: once the model's sentence arrives it
  replaces the placeholder in prose. The row is on screen for the whole wait,
  which is the longest silence in a turn, so a mark that stood still in it was
  the surface saying nothing was happening; and it takes no clock because the
  model is writing the call rather than running it. The started call takes over
  the row it was written on, so a command appears where the reader was already
  looking rather than a gap resolving somewhere else. A call that has not arrived
  is not a command that failed to run, and the words it arrived with may still
  change.
- **Command:** `↳` and the command in `DIM`. A finished command is one clipped
  row with the remaining logical lines counted in a dim suffix, `(+ N lines)`,
  right-aligned at the row's end; the count is reserved before the text is clipped
  so it never falls off the edge, and a one-line command carries no suffix. While a call is still composing or
  running, its newest rows are kept inside the live cap with a `…` omission row.
  Nothing wraps, so a flag never moves to a row where it reads as a different
  command; an opened block shows every command line. A line that comes down and turns
  away is the same gesture the title line's `⤷` makes, one step in: the branch is
  the line the session came from, the command is a step down from it, and `↳`
  does not point at the words the way `→` does.
- **Output:** starts in the body's column — the column every mark's words start
  in, `$` and `↳` included — so what a command printed and what a command is
  read as one block with one left edge. A finished command shows the first
  logical line of output, clipped, with the rest counted by `(+ N lines)` in
  `DIM`, right-aligned at the row's end; a single-line output has no suffix and
  empty output draws no row. **A failed command's output takes a dim `ALERT`
  red**, so the output itself carries the failure even when the command said
  nothing. While output streams, its newest rows are kept inside the live cap with a `…`
  omission row. An opened block has it in full, wrapped, with no cap. **A command's
  own colours are drawn as colours.** Output is written for a terminal and arrives with the sequences that
  colour it, and the surface is the terminal they were written for: `\x1b[32;1m`
  is the green bold it asks for, spent on the words it wraps rather than drawn as
  the six glyphs of its own spelling. What the command left uncoloured keeps
  `DIM` — or the dim `ALERT` red of a failure — so the colour is the command's
  emphasis inside the surface's quiet, and
  a program that colours nothing is drawn exactly as it was before. One colour is
  not kept: over a painted page, a foreground under 1.5:1 against it, on text with
  no background of its own (black on a dark page, white on paper), takes the
  block's ink, because the program chose it for another background. The model is
  shown the words and none of the sequences. **The capture is never named on the surface.**
  The block keeps the path so an expanded one can read the file back, and draws
  the output rather than a row saying where it went: a path in the middle of a
  row is chrome that spends the summary's cells, and it names the file rather
  than being it. Opening the block is the shorter way
  to the same output.
- **A command the person ran with `!`** is something they said, so its line is
  drawn as their turn is: `$` in `USER` green, however the command ended, and the
  turn band over the rows the command takes, the status beside it included. What it
  printed, and a status that needs a row of its own, sit on the page. It is the
  same block otherwise, with the command as its description in `PROSE`, no `↳` row
  because it would say the same thing twice, and the output shown from the start at
  every level, as an expanded block shows it. It is never folded into a condensed
  group, and it keeps a blank row above and below at every level. Running and
  settled marks are the model's: the spinner with its clock, then `✓`, `✗` or `■`.
- **Level:** `tui.bash_verbosity` = `description`, `command` (default) or `output`;
  `--bash-verbosity LEVEL` overrides it. A failure always shows its output, because the
  output is the failure. At `description`, successive commands the model ran sit directly
  against one another with no blank row between them: with the command hidden
  they are a list of the model's labels, and the page keeps its blank rows around
  turns, replies, notes, and the calls' neighbours at other levels.

### Transcript verbosity

- **Level:** `tui.transcript_verbosity` = `full` or `condensed` (default). The
  TUI reads it from the workspace config; `servo run` is unchanged, and an
  unreadable value is an error naming both modes. `full` draws every block as
  described above. Condensed keeps the reader on the work rather than every step:
  a long turn of thinking and commands should read as a short account
  of what was done, while the answer and anything the reader has to act on stay in full.
- **What groups:** contiguous pure-thinking replies (reasoning with no prose),
  commands that are composing, running, or finished, failed ones included, and the answers
  of agents that completed fold into one unit. Model prose, notes, slash output,
  user turns, refused and stopped commands, and agents that ended any other way stay visible and split groups. A command that
  failed is a step the model reads and goes on from, so the Transcript Rollup counts it like any other, and opening the group
  shows its `✗` and its output.
- **A call that never ran** draws nothing at any level, such as one with arguments that make no sense or a
  command called as a tool: what is wrong with it is for the model, which corrects its call. `/inspect` lists it as a problem.
- **The current action stays normal.** While a turn is in flight, a group at the
  tail of the turn keeps its newest active member rendered as it always is; when
  the next action arrives, the previous one rolls into the Transcript Rollup. An
  agent's answer that has just arrived stays the same way. A closed or idle turn, and every group from a prior turn, folds whole. A settled
  trailing pure-thinking member also folds into the Transcript Rollup immediately
  rather than waiting for the next action. When prose answers a group after a
  closed thought, that thought folds into the preceding group's Transcript Rollup
  and the prose does not repeat its `Thought for` row unless the group is
  expanded.
- **A group with one command says what it did**: `Find where the config is read` rather than `Ran 1 command`, and after a thought
  `Thought for 4.2s, then: Find where the config is read`. The rest of this rule is for groups with more.
- **Transcript Rollup:** a folded group draws its summary row as the Transcript
  Rollup at the group's head in the thought heading's `DIM` italic style behind
  `◌`, with no clock, naming only the Transcript Rollup components there are:
  `Thought for <total>`, `ran <N> commands`, `read <N> web pages`, `started <N> background jobs`,
  `asked <N> questions`, `loaded <N> skills`, `called <N> MCP tools`,
  `started <N> agents`, and `<N> agents completed`, each component singular at one.
  Memories follow the skills, as `loaded <N> memories`, `saved <N> memories`, and the other words of
  [memory](tech/memory.md#in-the-transcript); a lone one says what the memory holds.
  A question with keys of its own, such as those that [set web search up](tech/web-search.md), is a step of its command and is not counted.
  Two components join with `and` (`Thought for 1.5s and ran 2 commands`) and more
  run on as a list (`Thought for 10.0s, ran 4 commands, started 2 background
  jobs, asked 2 questions, loaded 2 skills`); the first word is a capital when
  thinking is not the first component. The thought component's total is the sum
  of recorded thought windows at or above the thought floor, and the row
  has no token count. Commands
  counts failures, and settled successes that did not load a skill, ask a question, start a
  background job or an agent, or call an MCP tool, background jobs counts successful
  `job start` invocations attached to those successes, agents started counts
  successful `agent start` invocations the same way, agents completed counts the
  answers in the group, questions counts the
  `question.requested` events attached to those successes, skills counts the ones
  loaded, by slash command or by the model's `skill <name>`, and MCP tools counts
  the successful tool calls of `mcp-<server>` commands attached to those
  successes; when no component is drawable no row is drawn. A failed or unclosed
  `job start` is not counted as a job, and listing a server's tools, `--grep`, and
  `--help` call no tool. Web pages counts the successful `fetch <address>` calls the same way. A call that only started
  jobs or agents, called tools, or read pages is not also counted as a command. Grouping never crosses a visible block, so the transcript
  keeps its ordering.
- **Opening a group** shows its Transcript Rollup followed by every member in normal layout,
  its commands at `tui.bash_verbosity`. Each member is an item of its own, which the
  [cursor](#transcript-cursor) goes to and which opens in full. A lone running command is
  not a folded group and does not open as one.
- **Frozen views:** opening or closing a group refreshes a frozen snapshot
  while preserving the reader's scroll position and unseen count; the unseen
  count is the sum of the members' arrival rows, so folding does not lose rows
  the reader has not seen.

### The title line and the status line

[Title line and status line](tech/title-and-status-rows.md) owns what they show, the values and their tones, and what gives way
on a narrow terminal. By default:

```
 ~/servo ⤷ servo-parser                                          24% context  $1.84
 INSERT  Opus 5.6  High                            Shift+Enter Newline  Ctrl+O Browse
```

- **The folder and the branch are one piece**, with one cell between them, because they answer one question. The `⤷` is the
  line's one saturated cell: the tone of a command's `$` and a reply's `●`, for the thing the session is attached to.
- **Figures are at the edge**, cost last, so the one a person looks for most is always in the same place.
- **A figure warns by its tone** and with no words: `WARN` from 80% of the context, and from 80% of a cost limit.
- **The model is called by its name**, `Opus 5.6`, and by its provider too only when two usable models read the same:
  `Anthropic / Opus 5.6` with the ` / ` in `DIM`. Before a session is open there is none, because a wrong name is worse than none.
- **No state word joins them.** What the surface is doing is on the readout, where the work is.

### The tab

The terminal's tab says how the session stands to somebody who looks at another one: a mark, the
session's title and its folder, as `● Fix the rounding · shop`.

- **The marks:** `●` while Servo works, `?` when it waits for the user, `✓` when a turn ended that
  the user has not seen, and none when it is idle or was looked at.
- **The terminal's own progress bar** (OSC 9;4) runs without an amount while Servo works and turns
  to its paused color while Servo waits for the user. It is sent only to terminals known to draw it:
  Ghostty, kitty, iTerm2 and Windows Terminal. Others can take the sequence for a notification.
- **The tab is given back** when Servo leaves or opens an editor.
- `tui.tab_status` turns both off.

### The attention line

One row between the field and the status line, blank as a rule, for what needs the person and is not in this conversation:

- `1 agent needs permission`, `1 agent needs you` when one asks something else, or `2 sessions need you` in `WARN`, with the key that answers and `Answer` after it.
- What [automations](tech/automations.md#commands) ran since the last start, in `DIM` with what did not finish in `WARN`, until a line is sent.
- The notice of a start, and that a backup model answers in place of the main one.
- The adornments that a plugin puts below the field.

**No dot joins what these lines say**, nor what the status line, the lines that wait above the field, and a list of keys
say. A hint is a short sentence that names its command in `ACCENT`, as in `2 memories to approve, review them with /memory`.
Keys stand apart by a wider gap.

**What is only news fades out** once it was there long enough to read: the notice, the automations, the backup model, and what was just done. That
is 80 ms for each character, 3 s at least and 8 s at most, while the terminal is in front where it says so. What waits for the person
stays until it is dealt with: an agent or a session that asks, a reviewer that does not answer, and the answer of a side question.

What the person has to act on comes first. It stands under a screen too, without the adornments.

### Widget lines

What a [widget](tech/widgets.md) shows is Servo's to draw, and never looks like something that Servo says.

- **A line is a band** in `BAND`, inside the margin, 1 to 4 rows high, in one of five places: above the title line, below it, above the field, below it, and below the status line. The name of the widget stands at the right end of its first row in `DIM`, and what does not fit before it ends in `…`.
- **An entry** follows the model and effort on the status line. It goes before anything else there when the line is too narrow.
- **Text is `PROSE`**, or one of the eight colors of the [templates](tech/title-and-status-rows.md#templates). A bar is `█` in its color and `░` in `FAINT`, a mark that turns is the spinner, in `DIM` if it names no color, and a button is underlined in `STEER`. A slash command that Servo has is `ACCENT`, as where it is typed.
- **While Servo asks something**, all of it is `DIM` and nothing in it can be pressed.
- **The conversation keeps 5 rows.** Lines that were turned on last go first when the terminal is too low, and none stands over a page or another screen.

### The spinner

- **Three dots, each a little after the one before it, in `DIM`**, by owner decision: the Mac app's. One round takes 1.1 s,
  in a frame for each 33 ms tick. Every spinner on the surface goes by one clock, so they move together.
- **In kitty and Ghostty they are an image.** Each dot rises and brightens from 45% of its color to all of it. They are
  centered on the mark's cell and reach into the blanks on both sides, so no text moves. With a blank on one side only
  they stand a little closer together in two cells.
- **Any other terminal gets three `•`**, as do tmux, screen, Zellij, `NO_COLOR`, and a palette without 24-bit color. They
  brighten from 35% and never move. They take three cells, so the gutter before every block is four cells wide there and
  three elsewhere, and the other marks stand under the middle dot. `servo run` draws them in every terminal. Without
  24-bit color a dot is dim or not.
- **A mark with one cell of its own**, as in the lists of `/sessions` and of a command's page, is a `⋯` there that
  brightens. So is a mark in kitty or Ghostty that has no blank beside it.

### The readout

- **The readout is a sticky row directly above the field.** What the surface is
  doing sits in its own fixed row above the completion list and field, at
  `DIM` for the spinner and the word: `Working`, `Thinking`,
  `Writing`, `Preparing`, `Executing`, `Compacting`, `Stopping`, with `Retrying in 43s, attempt 2 of 6: <reason>` in
  `WARN`, where the reason is the first thing a narrow row cuts. The word names
  what the model is doing rather than who is waiting, and no two things share one: `Working` while
  nothing has come back yet, `Thinking` while it reasons, `Writing` while it writes its reply,
  `Preparing` while it writes a command, `Executing` while the command is out.
  Against the row's right end, at `DIM`, the turn's own measured duration
  (`4m 12s`): one number for the turn rather than one per phase, because a turn
  that spent four minutes across six commands was four minutes long however it
  was spent, and it is the one thing on the surface that moves while a model
  that is thinking emits nothing at all. The clock lives on this row and not
  beside the model on the status line, because the row that says what is happening
  is the row that should say how long it has been happening, and a number in the
  corner of the surface is a number nobody reads. Both sides end in a column, so
  the word and its clock are one reading rather than two facts in two places.
  While an owner question box is visible and no approval or startup box covers it,
  the clock and the other duration timers are suppressed — live thoughts, running
  commands, and folded summaries keep their words without a time — and return when
  the box closes.
  When an operation blocks on the OS keychain waiting for the person to unlock it,
  the row shows the spinner and `DIM` `Waiting for you to unlock the keychain` in place
  of the turn's ordinary status and ahead of `Waiting for your answer` when an
  owner question is also open. The duration timers stay suppressed, the spinner
  turns even on an idle surface, and the row returns to the ordinary status when
  the keychain answers.
  A wait of the surface's own takes the same row while the session is idle, so
  nothing that takes a moment looks like nothing happening: `Checking project trust`
  and then `Starting a new session` or `Opening the session` when `servo` starts, what a
  command does in its own words (`Opening Session Inspector`, `Switching to fix-login`),
  `Preparing the session` before a first prompt is sent, and `Closing <title>` after a
  switch, each once it has lasted 200 ms, so a
  command that answers at once never flashes the row, and neither does a small
  project. A plugin's word, such as
  `Creating a worktree`, is shown over it, and a list or a page on screen hides
  it, because then the person is what the surface is waiting on.
  **The words of a wait** begin with a verb that fits, name the thing, and never name the command:
  every command has to bring its own (`SlashCommand::activity`), so there is no `Running /name` to
  fall back on. `Running` is for programs. When it is the person's turn the line begins with
  `Waiting for you`. There are no dots at the end, because the spinner says that it goes on.
  **The spinner is the point.** A word is a label that happens to be there; a
  word that is also turning is a surface at work, and it is the only thing that
  tells a person watching a turn which has produced nothing yet that nothing is
  wrong. It is there while there is something to say and gone when there is not —
  the row stays reserved but blank while idle, because `ready` was a row of chrome
  spent saying nothing and removing the row would move the transcript whenever a
  turn started — and it remains fixed above the field whatever row the reader has
  scrolled to, because a transcript scrolled away from a live reply looks exactly
  like a surface doing nothing. While any background job runs, the built-in
  `BackgroundJobs` adornment shows the spinner and
  `Background Jobs: N`, the words in `DIM` and the count in `ACCENT`, in the above-right slot before the turn clock. `Agents: N`
  comes before it for the agents queued or working, with a `FAINT` slash between the
  two (`Agents: 2 / Background Jobs: 1`). A wake for a time adds `Wake: 10m`. A [goal](tech/goals.md) that is open stands before all of them, as
  `Goal: Working` in `ACCENT`, `Goal: Waiting` in `DIM`, or `Goal: Needs input` and `Goal: Paused` in `WARN`, with the word `Goal:` in `DIM`. What
  turns for the jobs then stands before the goal. The total session work clock stays visually
  last at the right edge, and the row
  stays visible with its spinner turning even while the session is idle. On a
  narrow terminal the turn clock sheds first, then whole right-edge adornments
  from the front, then trailing left-row pieces while more than one remains, and
  the last left piece clips rather than vanishing. The word
  stays as coarse as the stream: it
  carries deltas and command outcomes, so anything finer would be invented. It
  sits above the completion list and field with no blank row between them: the
  readout is already a row of air, and a second one pushed the surface's own
  answer away from the place it is typed.
- **The keys on the status line are chosen by focus.** Up to four
  key-and-verb pairs, each a bright key cap and a dim verb. They are read from what the surface is currently
  answering: a picker or a menu open teaches the keys that move and close it
  (`↑↓ Move`, `Enter Run` or `Enter Select`, `Esc Close`); a bare field teaches the ones that
  are not obvious (`Shift+Enter Newline`, or `\ Enter Newline` on a terminal that cannot send it, and `Ctrl+O Browse`) and adds `Ctrl+Enter`
  (`Alt+Enter`, or `Option+Enter` on a Mac, on a terminal that cannot send it) with
  the verb `Enter` does not
  (`Queue` or `Steer`) only while a turn runs,
  because that is the only time it changes anything. A line that starts with a typed `!`
  teaches `Enter Run` and `Shift+Enter Newline` instead while no turn runs, since
  `Enter` then runs a command rather than sending a turn. While a message waits, the
  key that opens it (`Alt+Down Edit`, or `Alt+Up Edit` when one was never sent) stands in
  place of the newline, because nobody finds it otherwise. An open message teaches
  `Shift+Enter Newline`, `Enter` with what it does (`Queue`, `Send`, `Run`, or `Drop`),
  and `Esc Cancel`, or `Esc Keep` once the text is gone. Every cap is read from the
  keymap, not written here: those strings are exactly what the defaults draw, a key
  moved in `keybinds.json` is the one taught, and a hint whose action has no key is
  left out. `Ctrl+C Stop` is
  deliberately not among them: a hint is for a key you
  would not find, and a stop key is one you reach for in a hurry, not read. The
  set is a function of focus, not of a keystroke, so a hint can never describe a
  surface that is no longer on screen. The `/keybinds` screen is a focus of its own
  and teaches its own keys (`Enter Rebind`, `Ctrl+R Reset`, `Esc Close`; `Esc Cancel`
  while it waits for a key; `Enter Move` and `Esc Keep` while it asks about a
  conflict), which are written rather than read from the keymap because they are not
  bindings.
  The help screen does the same: `↑↓ Move`, `Enter Open`, `/ Search`, `Esc Close`, with
  `Enter Write in prompt` where it does that.
### Markdown

- **Thoughts use the same layout** — headings, lists, quotes, tables, rules and
  fenced code outlines — with every role colour and syntax hue stripped: the whole
  block stays in the thought's `DIM` italic, headings and emphasis keep their
  weight and other modifiers, bullets and quote spines keep their marks, and
  inline code loses its accent along with its backticks.
- **Headings:** no `#` markers. `BOLD`, alternating `STEER` (H1, H3, H5) and
  `HEADING` (H2, H4, H6), with H1 `UNDERLINED`; a blank row between blocks.
- **Lists:** `• ` or `N. ` in `DIM`, two cells per level. A task item uses `✓` in
  `ACCENT` when done and `○` in `DIM` when open.
- **Quotes:** one `│` spine per quote level in `FAINT`, with prose in `ITALIC`;
  code, metadata and headings inside a quote keep their own attributes. When
  the margin cannot hold the quote's furniture, the furniture gives way before
  the prose does.
- **Alerts:** a quote that begins with GitHub's `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`,
  `[!WARNING]`, or `[!CAUTION]` has that word as its first row, in `BOLD` and without
  the brackets. Word and spine are in `STEER`, `HEADING`, `AGENT`, `WARN`, and `ALERT`
  in that order, and the prose stands upright. Any other word in brackets is text.
- **Tables:** a rounded Unicode grid — `╭ ┬ ╮`, `│`, `├ ┼ ┤`, `╰ ┴ ╯` and `─` in
  `FAINT` — with a bold header row and a mid rule beneath it; an entirely empty
  header row is not drawn. Columns are as wide as their widest cell, and any room
  left in the width the table is given goes to the last column so the table fills
  it, up to a right margin matching the body's left inset; then the widest give
  way and cells wrap so the table stays inside the terminal, and a cell's
  alignment is kept within its column. When even the narrowest grid will
  not fit, the rules are dropped and columns are separated by spaces; when
  those do not fit either, cells stack, one per row, with a blank row between
  table rows.
- **Diffs:** a `diff` or `patch` fence is coloured a line at a time, foreground
  only, and no word on a line is read as code. An added line takes the `Variable`
  group's green and a removed one the `Error` group's red. File headers (`diff`,
  `index`, and `---`/`+++` before the first hunk) take `PreProc`, a `@@` hunk line
  `Type`, and a context line `Normal`.
- **Inline code:** `ACCENT`, except a trailing bracketed placeholder after a
  space — `` `/sessions [title | cmd]` `` — which takes `DIM`: the name is what you
  type and the placeholder is what it takes, so only the name wears the accent and
  the arguments stop competing with it. Code that merely contains a bracket
  (`` `arr[0]` ``) is still whole. **Links and images:** a link's text is
  underlined and its target follows as ` (url)` in `DIM` when the url is not the
  text; an image shows its alt text and its target the same way, with no `[image]`
  marker. An `http`, `https`, or `mailto` target is also written as an OSC 8 link
  around the text and the address, over every row they wrap to, so a terminal that
  takes one opens it on a click. A bare `http` or `https` address in prose is a link
  to itself, in any inline style, without the punctuation of the sentence around it;
  one in code stays code. Any other scheme is drawn and never linked, so a
  reply cannot put a `file:` or an application's own link behind words of its
  choosing. Bytes outside printable ASCII are percent-encoded in the escape, and
  there is no setting to turn linking off.
- **Footnotes:** a reference is its label in brackets, `[1]`, in `DIM`, and a
  definition is that label in the margin with its text hanging beside it, where
  the reply put it. Definitions that follow one another have no blank row between
  them. A reference with no definition stays as written.
- **Diagrams:** a closed `mermaid` fence is drawn as a diagram in box characters,
  at the block's indent and with no outline around it. A node's border is `Dim` like
  the lines, and its name takes the tone of its kind: a step (a plain box, a state, a participant, a class)
  `Steer`, a decision `Warn`, a start or an end `Heading`, a database `Accent`, and
  any other shape `Agent`. Lines and their heads are `Dim`, frames `Faint` with a
  bold `Dim` title, and text beside a line `Prose`. A Gantt bar is `Faint` when
  done, `Accent` under way, and `Alert` when critical. Plain boxes have square
  corners. Every other shape, every line that turns, and every frame has round
  ones, and no border has a slant or a bracket, which do not meet the lines beside
  them. Things that only a tone tells apart, such as slices and series, take
  `Steer`, `Heading`, `Warn`, `Agent`, `Accent`, and `Shell` in that order, and an
  XY chart's first line `Shell`. Bars of one tone that touch are each a little darker
  than the one above, down to 68% and back, where the terminal takes exact tones. A bar
  goes on behind a line that crosses it. Beside the lines and in the titles of frames,
  words that say something by themselves have a tone: good news such as `valid` and a
  2xx answer `Heading`, bad news such as `denied` and a 5xx `Alert`, `retry` and a 4xx
  `Warn`, and HTTP and SQL verbs in capitals by what they do. Names inside of nodes
  keep theirs. The members of a class and the attributes of an entity have the tones of
  code: a type, a name, a method, and a key each take their `Code` group. So do the
  names of a requirement's fields, and what a class is, such as `«interface»`, is `Dim`. Where a kind's picture does not survive in cells it
  has a form of its own: a pie is one bar cut into slices over a legend, a Sankey
  diagram lists each source with a bar for every flow out of it, a radar chart has a
  row for each axis with a mark for each curve, and a journey's score is five dots.
  A mindmap that is too wide becomes an indented tree, a kanban board stacks its
  columns, an XY chart lies down, a treemap becomes a list with bars, and a packet
  puts fewer bits in a row.
  When a text beside a line finds no room, each such text over four columns is a
  number on its line, `(1)`, and the texts are listed after a blank row, in `Prose`
  and with their numbers right-aligned. A line with no room for its number is named
  there by its ends: `(3) running → running: next step starts`. The title of a
  sequence diagram's frame is listed the same way when it would be cut.
  A diagram stays the source, outlined as any fenced code is, while the fence is still
  open and whenever the drawing would say less than the source: it does not
  parse, is of a kind not drawn, does not fit the width, or would drop or cut a
  label that is not listed. A node's `click` address is not linked.
- **Rules:** `─` × 40 in `FAINT`.
- **Fenced code:** a rounded outline in the field's characters at half its
  weight (`DIM` plus the dim attribute), spanning the available width. The
  language sits at the right end of the top border in `DIM`, interrupting the
  rule rather than sitting inside it, and is clipped or dropped when it does not
  fit. Blank source lines keep an outlined row; an empty block is just its
  outline, and a terminal narrower than five cells falls back to plain wrapped
  code. The body uses the author's editor scheme (neonchalk) as nvim's tree-sitter
  captures paint it: `plugins/tui/src/highlight.rs` reads the scopes syntect's
  grammars produce (`two-face` supplies the extra grammars, including TypeScript
  and TSX) and classifies each token by meaning rather than by a syntect theme's
  scope order, adding the few contextual rules the stack does not carry
  (constructors after `new`, imported versus type names, decorators, embedded
  expressions and template/regex delimiters). Each of the fourteen resulting
  `Code` groups is painted in the active theme's tone for it
  (`Palette::code`), from the tables in `plugin-sdk/src/theme/themes.rs`. These are
  the `dark` theme's:

| Group | Colour | | Group | Colour |
|---|---|---|---|---|
| Keyword (italic) | `#da0caa` | | Constant | `#7264ce` |
| String | `#e8212f` | | Regex | `#49c0b6` |
| Function | `#02a7ff` | | Special | `#364ded` |
| Variable | `#82cb4d` | | PreProc | `#757575` |
| Comment | `#41b645` | | Error | `#ff5050` |
| Delimiter | `#dddddd` | | Title | `#70b950` |
| Type | `#49c0b6` | | Normal | `#e8e8e8` |

The captures put regex bodies on cyan and spend the scheme's violet `#364ded`
on TypeScript's optional `?` and template-interpolation delimiters, so those
are the groups' colours here rather than the scheme's own `Regex`/`Special`
names. Italic keyword survives as a terminal attribute in every palette. `dark`
keeps the scheme's hues exactly. In `light` each hue's luminance is scaled down
until it clears 4.6:1 against the page, so a block is the same scheme on either
background, and the high-contrast tables move the hues until 7:1 holds; those
tables are in `themes.rs` and are not repeated here. On a terminal with fewer than
24-bit colours a group goes to its slot instead, as the Floor Rule lists, and in
`ansi` it always does.

### `servo run` stream

- **On a terminal it is the transcript**, drawn by the same code: `$` and `↳`, a
  status on the right edge, `◌ Thought for 4s`, and `●` before a reply with its headings,
  lists, tables, links, and highlighted code. There is one blank row between blocks, except
  between commands that show only their description. The width is the terminal's, at most
  `tui.max_width`, and the whole of it starts at the left edge.
- **What differs, since nothing can be opened later:** work is never folded, every command
  stays listed, and a failed one shows the last 10 lines it printed under
  `… 21 more lines above`. The task is not repeated, because it is on the line the
  person typed.
- **What goes on is at the bottom:** a spinner, what the turn is doing, and its clock, under
  the command or reply that is still growing. Those rows are taken back and drawn again, never
  more of them than the window has, and none is left when the run ends. What is over is written
  once and belongs to the terminal's history.
- **The last line** is the turn's own: `✓ Completed in 3s   $0.01`, `✗ Failed after 3s`, or
  `■ Stopped after 3s`.
- **What the command line says** has the labels of the transcript, `▲ Error:`,
  `▲ Warning:`, and `✦ Hint:`, and lines that go on with one hang under it.
- **`--quiet`** keeps the commands and the reply, and drops output, thoughts, notes, the row
  at the bottom, and the last line.
- **Per stream, not per process:** stdout has the reply and stderr the rest. Each is
  drawn only when that stream is a terminal, `TERM` is not `dumb`, and the build has the
  terminal frontend. A redirected reply is the model's own Markdown.
- **A redirected stderr is a log:** `$ ` and the description, `> ` and the command, indented
  output, and a `!` line for a failure, with no escape sequence, no spinner, and no last line.
- **Colour:** the same roles, from the same active theme. A stream has no cell to
  fill, so it never paints the page or the band, and prose is the terminal's own ink. A
  warning, error, or hint is plain prose: backticks are dropped and the whole message keeps its
  line's tone, never inline accent. With `NO_COLOR` the shape is the same without color. The
  parting `Resume with: servo session resume <id>` keeps its words plain and puts the
  command, id included, in `ACCENT`.

## Do's and Don'ts

### Do

- **Do** read a colour through the palette: `Palette::style(role)` for a role and
  `Palette::code_style(group)` for a code group. A call site that picks a `Color`
  is a bug even when the color is right, and so is one that reads a theme name.
- **Do** carry meaning in a glyph as well as a hue, so 16 colours and no colour
  both read correctly.
- **Do** keep the blank rows between blocks outside every fill: page above, page
  below. A band that swallows them turns the transcript into a stack of panels.
- **Do** keep the model's prose and your own words at `PROSE`; the mark and the
  band are what make a turn a turn.
- **Do** leave exactly one blank row above and below every block, from the one
  helper that draws them, so the transcript can be skimmed rather than read. No
  block adds a row of its own: the band a turn sits on is its words, so a turn
  is separated by the same row as a reply or a command. Consecutive command
  blocks at `description` are the one exception and sit together as a list.
- **Do** measure in display cells, and wrap what must be finished reading while
  clipping only metadata, with `…`.

### Don't

- **Don't** add a third fill, a border around a block, or a panel.
- **Don't** reuse a role for a second job; add a role instead, or leave it alone.
- **Don't** use `▸` or `▌`, `❯` for anything but a workflow, or any box drawing outside the field and the line that joins rows about a workflow.
- **Don't** colour a word. Hue on this surface belongs to marks — the turn's
  `◆`, the settled `●`, a command's `$`, the title line's `⤷` — and to
  states; never to the branch name, a state word, or a command's own text.
- **Don't** emit an escape sequence on a stream that is not a terminal, or write
  one from a call site instead of the stream's renderer — the `Ink` of
  `cli/src/style.rs`, for command-line prose and the run stream's event blocks
  alike.
- **Don't** hand-edit a `.snap` file; snapshots land through `cargo insta`.
