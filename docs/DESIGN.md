# Servo docs design system

Status: locked. The docs site implements this system.

## The idea

Quiet glass over cool daylight.

The docs keep their cool blue-grey ground, dark ink, and teal accent. Glassmorphism is one material used to show depth: the header, sidebar, footer, search dialog, and floating cards sit as frosted panes above the page, while the words rest on the calmest, strongest pane.

Three rules keep it minimal and elegant:

1. Prose sits on the strongest pane. Reading surfaces are nearly opaque and only ever blur a low-contrast ambient wash. Long-form text never floats over color, imagery, or motion.
2. Depth comes from blur, hairline edges, and soft shadows. Corners are squircles (`corner-shape: squircle`) over rounded radii so every pane, control, and pill carries the same soft superellipse, with a graceful round fallback where unsupported. No hard offset shadows, no square corners, no neon glow, no gradient text, no glass applied to every box.
3. Teal is the only interactive accent. Green, amber, blue, and red keep their state meanings. Every glass value derives from the tokens already in use.

## Palette (kept)

The hue palette stays. The dark accent sits one step deeper so it reads as teal on dark glass instead of pale mint, and it still clears 4.5:1 on every dark surface. Glass tints, borders, and shadows derive from these values with alpha and `color-mix`.

| Token | Light | Dark | Role |
|---|---|---|---|
| `--page` | `#e9edf3` | `#151a22` | Ground behind everything |
| `--surface` | `#edf1f6` | `#1a202a` | Quiet panel surface |
| `--surface-strong` | `#f3f6fa` | `#1e2530` | Reading pane and glass base |
| `--band` | `#e5e9f0` | `#1c222c` | Code wells and inset bands |
| `--selected` | `#dce8e7` | `#1f3436` | Selected rows and active areas |
| `--prose` | `#1c2430` | `#e7ecf3` | Body text and headings |
| `--dim` | `#566173` | `#a3adbc` | Secondary text |
| `--faint` | `#6c7788` | `#929cab` | Metadata and quiet labels |
| `--accent` | `#0e746b` | `#31b6a7` | Links, actions, focus, active markers |
| `--accent-soft` | `#cfe6e2` | `#1e3d3d` | Accent washes and hover fills |
| `--on-accent` | `#f3fbf9` | `#0c1a1a` | Text on accent fills |
| `--rule` | `#d3dae4` | `#2a333f` | Hairlines and dividers |
| `--rule-strong` | `#b3bfce` | `#3d4959` | Stronger edges |
| `--user` | `#2a6e35` | `#7fd08a` | Success and user state |
| `--queued` | `#9a5a09` | `#f0a35e` | Queued and pending state |
| `--steer` | `#14628f` | `#6fc6f5` | Informational and steering state |
| `--alert` | `#b33a32` | `#ff7b72` | Errors and destructive actions |
| `--warn` | `#7f5a08` | `#e3ba62` | Warnings |

Code scopes alias `--surface`, `--band`, `--selected`, `--rule`, and `--dim` as `--code-bg`, `--code-band`, `--code-selected`, `--code-border`, and `--code-dim`, so code wells and TUI mocks share the cool docs surfaces. Callouts use dedicated opaque `--callout-*-bg`, `--callout-*-glyph`, `--callout-*-border`, and `--callout-*-ink` tokens per semantic variant.

## Glass material

One material, three strengths. Blur radius stays under 28px.

| Layer | Blur | Background | Used on |
|---|---|---|---|
| Chrome glass | `20px`, saturate `1.35` | `color-mix(in srgb, var(--surface-strong) 72%, transparent)` | Sticky header, sidebar rail, footer band |
| Reading glass | `16px`, saturate `1.25` | `color-mix(in srgb, var(--surface-strong) 90%, transparent)` | Article sheet, standalone pages |
| Floating glass | `28px`, saturate `1.4` | `color-mix(in srgb, var(--surface-strong) 82%, transparent)` | Search dialog, mobile nav sheet, version popover |

Edges and light:

- Hairline border: `1px solid color-mix(in srgb, #ffffff 55%, var(--rule))` in light mode, `color-mix(in srgb, #ffffff 12%, var(--rule))` in dark mode.
- Top edge highlight: `inset 0 1px 0 rgba(255, 255, 255, 0.7)` in light mode, `rgba(255, 255, 255, 0.07)` in dark mode.
- Soft shadow, light: `0 1px 2px rgba(28, 36, 48, 0.05), 0 18px 40px -20px rgba(28, 36, 48, 0.28)`.
- Soft shadow, dark: `0 1px 0 rgba(255, 255, 255, 0.03), 0 22px 48px -24px rgba(0, 0, 0, 0.7)`.
- Ambient wash: two large radial fields on the fixed page ground, cool blue from `--steer` at 7% light or 10% dark anchored top-left and teal from `--accent` at 9% light or 13% dark anchored bottom-right, following the same blue-to-teal diagonal as the contour stroke gradient. The duotone wash stays on by default and stops under reduced motion.
- Topography backdrop: the landing cover layers a contour field over the wash, a blue-to-teal stroke gradient on the same `--steer` and `--accent` tokens that runs from top-left to bottom-right in step with the wash. Minor contours hold 13% light or 8.5% dark stroke opacity and index contours 21% light or 13% dark. A radial mask quiets the field behind the hero and lets it settle toward the edges. The wash and contour field share one composite layer and drift together on a single 48 second loop so they stay registered, stop under reduced motion, and the field is hidden under `prefers-contrast: more`. It appears only on the cover.
- Fallback: when `backdrop-filter` is unsupported or the visitor asks for reduced transparency or more contrast, glass surfaces become solid `--surface` with the same border and shadow. Text contrast never depends on the blur.

## Layering

1. Ground: `--page` plus the duotone ambient wash, with the topography backdrop on the cover.
2. Reading plane: article sheet and standalone pages at reading glass strength, `22px` radius, soft shadow.
3. Chrome: sticky header at chrome glass strength, hairline bottom border, deeper shadow once the page scrolls. The sidebar sits on a glass rail. The footer is a quiet glass band with a hairline top border, not a dark bar.
4. Floating: search dialog over a blurred scrim, mobile nav sheet, version popover, copy feedback tooltip.

## Radii and spacing

| Token | Value | Used on |
|---|---|---|
| `--radius-sm` | `10px` | small controls, icon tiles |
| `--radius` | `14px` | buttons, inputs, code blocks, callouts |
| `--radius-lg` | `22px` | article sheet, cards, dialogs |
| `--radius-pill` | `999px` | status chips only |

Every rounded element also sets `corner-shape: squircle` on the base universal rule, so cards, sheets, controls, icon tiles, callouts, code frames, pills, and copy controls share superellipse corners. Browsers without `corner-shape` fall back to the matching `border-radius`. Spacing follows a 4px scale. Section gap is `4rem` to `6rem`; card padding is `1.25rem` to `1.75rem`. Buttons stay at `12px` radius, with the code copy control the one `9px` exception, so the page does not turn into a field of pill shapes.

## Typography

Geist sets headings, body, and controls. Geist Mono sets code, commands, literal output, and small metadata. No display serif, no all-caps eyebrows, no gradient text.

| Role | Face | Size | Weight | Notes |
|---|---|---|---|---|
| Landing title | Geist | `clamp(2.75rem, 2rem + 3vw, 4.25rem)` | 650 | line-height 1.05, tracking `-0.03em` |
| Article title | Geist | `clamp(2rem, 1.6rem + 1.5vw, 2.75rem)` | 650 | line-height 1.1, tracking `-0.03em` |
| Section heading | Geist | `clamp(1.5rem, 1.2rem + 1vw, 2rem)` | 620 | line-height 1.2 |
| Body | Geist | `1rem` | 400 | line-height 1.65, measure `69ch` |
| UI and buttons | Geist | `0.92rem` | 560 | no uppercase labels |
| Code and metadata | Geist Mono | `0.85rem` | 400 to 500 | literal strings only |

## Motion

The feel is float and settle. Elements rise a short distance, decelerate, and stop. Nothing bounces or snaps.

- Tokens: `--dur-fast: 160ms`, `--dur: 240ms`, `--dur-slow: 520ms`, `--ease-out: cubic-bezier(0.16, 1, 0.3, 1)`.
- Entrance: `14px` rise plus fade, staggered `70ms` across cards and list rows.
- Hover: area cards lift `3px`; index cards shift `3px` right on a soft selected well. Controls brighten their glass edge. No hard offsets.
- Header: glass opacity and shadow tighten after `12px` of scroll.
- Dialog: scrim fades, panel scales from `0.97` to `1`.
- Ambient motion: the wash and cover topography share one fixed layer and drift together on a 48 second loop with a slight translate and scale, paused under `prefers-reduced-motion`.
- Reduced motion: every transform and drift is disabled; state changes remain as instant color and opacity shifts.

## Iconography

Lucide outline icons at `1.75` stroke and sizes `14`, `15`, `17`, `16`, `18`, `20`, and `24`. Every control, docs area, sidebar page, and index card has its own icon. Icon tiles are `38px` squares at `12px` radius, filled with a glass or `--accent-soft` tint and a teal icon; the brand tile is `34px` filled `--accent` with `--on-accent` ink. The Lucide `cog` mark is the brand mark, the site icon, and the favicon. The GitHub link uses a solid brand glyph because Lucide ships no brand icons. No emoji icons, no mixed icon sets, no filled and outline styles in the same row.

## Components

- Header: sticky chrome glass, `68px` tall, tightening shadow and opacity after `12px` of scroll. Left is the filled accent cog tile and wordmark. The three docs sections, Docs, Guides, and Reference, sit in one flat row. Search and GitHub sit on the right. No product tab switcher.
- Landing cover: no site header. An oversized Servo title and short tagline center in the viewport with the install command in a glass command bar with an icon-only copy control and a primary button to the docs below it. Three glass cards for Docs, Guides, and Reference anchor the bottom of the cover over the topography backdrop. The cover holds at least the large viewport height (`100lvh`, with `100svh` fallback), so the footer starts below the fold and asks for a scroll. No version-pinned framing on the cover.
- Docs shell: three columns, `15.5rem` sidebar, fluid article, `13rem` table of contents. The sidebar is a section-scoped running index, grouped under Getting Started, Concepts, and Architecture for Docs, with a Lucide icon per page, the current page in `--selected`, and a teal icon marker. The article sheet uses reading glass. Section index pages hide both the sidebar and the table of contents because the directory rows repeat them; the article sheet becomes a single centered column capped at `980px`, opens with the article title scale and a short description over a hairline rule, then lays each group out as a band: a left heading column with group label and one-line purpose, and a stacked list of directory rows to the right. Bands separate with hairlines instead of nested panels. Rows span the column, split by hairlines, with a `38px` tinted icon tile at the top left, title, and a single-line description clipped with an ellipsis, settling into a soft selected well on hover. Below `760px` of available width the heading stacks above the list. Guides and Reference render as a single full-width stacked list. Article metadata is a quiet mono line after the content. The table of contents is quiet, with an accent marker on the active heading.
- Code blocks: rendered by Expressive Code as cool code wells with a `14px` radius, squircle corners, a `1px` `--code-border` hairline, and horizontal scrolling inside the block. Shell languages (`bash`, `sh`, `zsh`, `console`, `shell`, `fish`, `nu`, `powershell`, and other shell dialects) drop the title bar entirely. Other languages carry a title bar naming the filename when one is given, otherwise `Rust`, `JSON`, `JSONC`, `TOML`, or `Text`; no default `Terminal` title appears. The copy control is a squared `9px` button in the top-right of the code band, using `--code-band` fill, the `--code-border` hairline, `--code-selected` on hover or focus, and an `--accent` border and icon on hover or focus, with an `8px` success tooltip in `--accent`. Light and dark code surfaces use the cool docs surfaces (`#edf1f6` and `#1a202a`) with cool bands (`#e5e9f0` and `#1c222c`) and borders (`#d3dae4` and `#2a333f`), never the TUI paper grounds. Syntax colors reproduce the terminal highlighter's neonchalk palette and text-aware rules: keywords italic magenta, strings red, functions blue, variables green, types teal, constants violet, delimiters ink, with light hues contrast-adjusted for the cool ground.
- Callouts: note, tip, warning, and archived variants use opaque semantic fills, glyph tiles, hairline borders, and icon inks from the `--callout-*` token set. They stay solid inside prose, with no translucent color-mix patches layered over the card, and do not blur.
- TUI mock: `TuiMock`, `TuiTurn`, `TuiReply`, and `TuiCommand` reproduce the Servo terminal surface inside guides without implying a live session. The screen uses `--code-bg` with a title row for working directory, accent `⤷` branch, and usage, then the transcript slot. User turns are full-width `◆` bands, assistant replies are `●` rows, and commands show `$` descriptions with status, duration, and `↳` detail and output rows. A queue dock shows `Queued Messages` with at most the first two queued turns and `+ N more`; a busy readout carries the spinner. The prompt field switches among a dim idle arrow, a `--steer` send arrow, and a `--queued` arrow after the dim `queue` word. The status row pairs the model name and preview glyph with `Shift+Enter newline`, `Ctrl+O expand`, and, while busy, `Ctrl+Enter queue`. Mock captions explain the interaction, not the component. The mock uses only the TUI's real glyph vocabulary (`◆`, `●`, `$`, `↳`, `→`, `◜`, `…`) and stops the caret and spinner under reduced motion.
- Search dialog: scrim with `8px` blur and `rgba(21, 26, 34, 0.45)`, floating glass panel at `28px` blur, hairline border, result rows with `--accent-soft` hover.
- Version switcher: sits in the footer, defaults to the latest release, and maps the current path into the chosen edition. Its popover uses floating glass.
- Footer: quiet glass band anchored to the bottom of the viewport on short docs pages and set below the fold after the full-height cover, with a 3×2 doc link grid on the left, and the version switcher plus theme toggle on the right.
- Versions, changelog, 404: standalone glass sheets on the ambient ground.

## Layout and voice

The top nav is docs-first and flat across the three docs sections: Docs, Guides, and Reference, each with its section icon. Nesting stays low: the Docs section groups pages by Getting Started, Concepts, and Architecture, while Guides and Reference stay flat. Headings carry their own meaning, so there are no eyebrows or kicker labels anywhere. Copy is humanized: present tense, active voice, no em dashes, no emoji, no version-pinned welcome framing. The version switcher is the only place a release number appears by default.

## Accessibility and performance

- Body text holds at least 7:1 contrast on the composited reading pane. Secondary text holds 4.5:1. Accent text holds 4.5:1 on the page, glass, and band surfaces; full `--accent-soft` fills carry prose, icons, or a lighter tint behind accent text rather than accent text directly.
- Focus rings are `2px` `--accent` with a `3px` offset. Mobile targets are at least `44px`.
- At most four blurred layers render in one viewport: header, sidebar, one sheet, and a dialog when open. Rows inside lists do not each get their own blur.
- `prefers-reduced-motion` stops drift and reveals. `prefers-contrast: more` and `prefers-reduced-transparency: reduce` drop blur and raise opacity to solid.
- Glass never wraps a scrolling container's content in a filtered ancestor that would break sticky positioning. Ambient motion uses `transform` only.
- No client framework. Existing script hooks and behavior stay as they are.

## Do and do not

| Do | Do not |
|---|---|
| Use blur to separate floating layers from the ground | Blur paragraphs, tables, or code inside prose |
| Keep one teal accent and let state colors mean state | Add purple, neon, or decorative gradients |
| Hold hairline edges and soft layered shadows | Bring back hard offset shadows or square corners |
| Give cards and controls room to breathe | Wrap every row and box in glass |
| Let icons carry navigation and action meaning | Add eyebrows, kickers, or all-caps section labels |
| Stop motion for visitors who ask for less | Bounce, wobble, or keep ambient motion on |
