# Servo docs design system

Status: approved by the owner on January 2, 2027, from page mocks. The docs site implements this system.

## The idea

A quiet page over contour lines.

The docs are a place to read. Text, lists, and controls lie directly on one ground, in two tones, with one teal accent. Space and hairlines separate things, not boxes. What gives the site its character is the field of contour lines behind it and Servo's own terminal, drawn as it really looks. The colors are related to the Mac app's, but the layout is a website's and does not imitate a desktop window.

1. Prose stands on the ground. There is no sheet, and no panel around the sidebar or the table of contents.
2. A surface is a fill without an outline. Only what floats or what you type into has an edge.
3. Teal is the one accent: links, the current page, focus, and the main button. Amber is for warnings. Icons have no color of their own.
4. No left border as a decoration, no gradient text, no glow, no glass, and no small dot between items.

## Palette

Both themes are in `src/styles/global.css`. A new color comes from these tokens.

| Token | Light | Dark | Role |
|---|---|---|---|
| `--page` | `#fffcf4` | `#121315` | The ground |
| `--side` | `#f8f2e4` | `#1d1f22` | Code blocks, notes, cards, the search field |
| `--menu` | `#fffcf4` | `#232529` | Menus and the search dialog |
| `--raised` | `#eee6d5` | `#2a2c30` | Inline code, tags, fields inside a menu |
| `--selected` | `#e9e0cd` | `#323438` | The selected row of a menu or of search |
| `--prose` | `#26221b` | `#e6e8ea` | Text and headings |
| `--dim` | `#655e52` | `#a2a5a9` | Secondary text and icons |
| `--rule` | `rgba(74, 55, 20, 0.12)` | `rgba(255, 255, 255, 0.08)` | Hairlines |
| `--edge` | `rgba(101, 94, 82, 0.4)` | `rgba(162, 165, 169, 0.4)` | The outline of a field or a key |
| `--hover` | `rgba(74, 55, 20, 0.05)` | `rgba(160, 163, 167, 0.09)` | The fill under the pointer |
| `--accent` | `#037d71` | `#5cb2aa` | Links, the current page, focus |
| `--button` | `#06736a` | `#1e6d66` | The main button, with `--on-button` text |
| `--warn` | `#a35200` | `#eab053` | Warnings and breaking changes |

The `--tui-*` tokens are the terminal's own `light` and `dark` themes from [`spec/DESIGN.md`](../spec/DESIGN.md). Change them only together with the terminal. The syntax colors of code blocks are in `src/tui-theme.mjs`. They follow the terminal's highlighter, with some hues shifted until they hold 4.5:1 on `--side`.

## Contour lines

`TopographyBackdrop` draws a new landscape on every load: twenty even levels over peaks and valleys that stay clear of the middle. A worker traces them, so neither drawing nor the opening blocks input. The lines are flat `--dim` strokes: 26% light and 15% dark for the minor ones, 38% and 22% for the index ones.

- The home page shows them everywhere at full strength. Two soft bands of accent light move along the lines in 24 seconds.
- Docs pages show them behind the title, where they fade out by `440px`, and in the outer margins. No line runs behind the body text. They do not move.
- They appear from under a page-colored cover that dissolves in `2200ms`.
- Only the bands move, by `transform`. Animating the paint of the lines would repaint the whole screen in every frame.
- They are hidden under `prefers-contrast: more`.

## Type

Geist sets text and controls. JetBrains Mono sets code, commands, and the terminal, because Servo's terminal marks are drawn in it. No all-caps labels and no display serif.

| Role | Size | Weight | Notes |
|---|---|---|---|
| Home title | `clamp(5.9rem, 26vw, 8.5rem)` | 680 | Tracking `-0.06em`, with a hand-set `0.0475em` gap between `r` and `v` (`.landing-title-gap`), so they don't touch |
| Page title | `2.625rem`, `2rem` on phones | 650 | Line height `3rem`, `2.375rem` on phones |
| Body | `1rem` | 400 | |
| Sidebar and controls | `0.875rem` | 400, 600 when current | |
| Table of contents | `0.8125rem` | 400, 600 when current | |
| Code | `0.875rem` | 400 | |

Sizes are in `rem`, so the whole page follows the text size a visitor sets. Check a change at `18px` too. Surfaces have a `12px` radius (`--radius`), the search dialog `16px`, and inline code `6px`.

## Layout

The page is three columns on the ground: a `232px` sidebar, an article of at most `720px`, and a `176px` table of contents. Lists and text share left edges.

- From `73.75em` down, the table of contents becomes a row under the title that opens.
- From `58.75em` down there is one column, and the sidebar moves into the menu.
- From `40em` down type and spacing tighten for a phone.

The breakpoints are in `em`, so they also follow the visitor's text size.

## Icons

Lucide outline icons at `1.75` stroke. An area, a page, and a control each have one, always in `--dim`. It turns teal when its page is current or its row or card is under the pointer. An icon has no tile and no color of its own. Pages for one command have no icon, because the command is their label.

The brand tile is `34px` with an accent fill, a soft sheen, and the outline of a macOS app icon. It is the only squircle on the site. The Servo mark, a cog with three spokes and nine teeth, is the brand mark, the site icon, and the favicon. The ring, spokes, teeth, and hub share one thickness, the teeth reach past the ring by 0.29 of its outer radius, a spoke points right, and the tile runs from `#40837a` through `#1a6a60` to `#155e58` under a `#e6ecf2` cog. The masters are in `brand/`: `servo-mark.svg` is the cog alone in `currentColor`, `servo-mark-small.svg` is its heavier drawing for the small sizes the site shows it at, `servo-icon.svg` is the tile for `96px` and up, `servo-icon-<size>.svg` are redrawn for that size and never scaled from the large one, with the slimmer cog from `48px` down and a solid hub at `16px`, and `servo-icon-square.svg` is the unrounded tile with a smaller cog. `servo-icon-filled-1000.png` is the same drawing at `1000px` with a pure white cog. `servo.icon` is the Mac desktop app's icon, an Icon Composer file that holds its own copy of that PNG. `public/favicon.svg` is a copy of `servo-icon-16.svg`. The GitHub link uses a solid brand glyph because Lucide ships no brand icons.

## Components

- **Header:** a sticky bar, `64px` tall and `56px` on phones, with a hairline under it. Its ground is 78% opaque over a blur, so the page shows through a little. The five areas are words with a teal line under the current one. At the right are the search field with its `/` key, the version, the theme, and GitHub. In one column the areas move into a menu that fills the screen, with the current area's pages below them and the version and theme at its foot.
- **Home page:** no header and no footer, only the theme and GitHub at the top right. The title, the tagline, a short paragraph, the install command, and a full-width "Get Started" button stand beside the terminal. Five cards below lead to the five areas.
- **Sidebar:** the pages of the current area, in named groups that fold. Every group is open at first, except on Reference, where only the current part is. What a visitor folds stays folded for the session. Get Started ends with "Keep Going", which leads to Guides and Customize. The menu on phones leaves that out.
- **Page head:** the way to the page (`Guides / Safety and Cost`), and "Copy page", which copies the page as Markdown. Then the title and the description.
- **Headings:** the whole title is its own link, with an icon that appears under the pointer. Ids come from `github-slugger` before Astro's own pass.
- **Page structure:** `src/lib/page-structure.ts` finds steps, tables, closing links, and the recap while the site is built, so pages carry no layout markup.
- **Notes:** a calm `--side` fill with an icon, a title, and text in `--prose`. Only a warning has an amber tint and edge.
- **Code blocks:** a `--side` fill without an outline. A file name is a small caption inside. The copy button is always visible and never covers the code. Shell and JSON wrap, and other languages scroll.
- **Tables:** hairlines between rows, with no box and no column lines. Long code terms stand above their meaning.
- **Settings:** the key, its type, and its default read as one line (`hook_timeout_s  integer, 5 by default`), and who may set it stands at the right. The meaning follows below.
- **Terminal:** `TuiMock` and its parts on tutorial pages, `TuiDemo` on the home page. They show Servo's real screen, in its `dark` theme on a dark page and its `light` theme on a light one, in a window titled "Terminal". Compare a change with a recording of Servo, and use only marks that the terminal uses. On phones the home page's terminal has smaller text, so its window stays near a square. Long tables scroll inside it. Archived editions draw their mocks with the same component, so what is newer than they are is drawn only when a page asks for it. A hidden copy of the finished demo holds its height, so the page never jumps.
- **Prompt:** an example to type, drawn as the terminal's prompt field, with a copy button that appears under the pointer and always shows on touch.
- **Video:** one short overview after the opening paragraph. It is a 4:3 poster until "Watch" is pressed, then the browser's own player with captions. Nothing plays by itself. The video follows the theme.
- **File tree:** `FileTree`, `Folder`, and `File` show a folder on a `--side` fill. Folders open and close.
- **Search:** a solid dialog with a `16px` radius. `/` or the field opens it. A result has its title, a line of text with the matches marked, and its area at the right. Results load twenty at a time. The version to search is at the foot.
- **Version menu:** the only place to pick an edition. It opens the same page in the other edition, or that edition's start when the page is not there.
- **Changelog:** one page per release. The sidebar lists the stable releases by month with their dates, and `/changelog/` shows the newest. "Before you upgrade" links to the breaking entries. An entry is a bold line with its text below, and a breaking one starts with an amber "Breaking." Old links into the single-page changelog lead to the release's own page.
- **Previous and next:** two plain links above a hairline, with no boxes.
- **Footer:** one quiet line that says who built the site.
- **Scrollbars:** thin, with a transparent track, colored only while something scrolls. Use the standard properties, never `::-webkit-scrollbar`, which takes space from the layout on macOS.

## Motion

Motion is short and settles: `160ms` and `240ms` with `--ease-out`. Nothing moves under the pointer; only color and fill change. Pages cross-fade, `180ms` out and `300ms` in. The home page's parts fade in one after another, and its title is there at once. `prefers-reduced-motion` stops all of it, and the home page's terminal then shows its finished session.

## Accessibility and speed

- Text in `--prose` holds 7:1 on every surface, and `--dim` holds 4.5:1. `--accent` and `--warn` hold 4.5:1 on `--page`, `--side`, and `--menu`, so don't set them as text on `--raised` or `--selected`.
- Focus is a `2px` accent ring. Targets on phones are at least `44px`.
- A page change moves focus to `#main` without scrolling and announces the new title. Search has combobox and listbox roles. Escape closes the menu and gives focus back to its button.
- Only the header blurs what is behind it. `prefers-reduced-transparency` and `forced-colors` make it solid.
- No client framework.

## Voice

Present tense, active voice, no em dashes, no emoji. Titles carry their own meaning without a line above them. [`PROSE.md`](PROSE.md) has the rest.
