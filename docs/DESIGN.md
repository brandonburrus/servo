# Servo docs design system

Status: locked. The docs site implements this system.

## The idea

Quiet glass over cool daylight.

The docs keep their cool blue-grey ground, dark ink, and teal accent. Glassmorphism is one material used to show depth: the header, sidebar, footer, search dialog, install bar, and floating cards sit as frosted panes above the page, while the words rest on the calmest, strongest pane. The home page omits the header and footer entirely; its install bar, cards, and backdrop carry the depth.

Three rules keep it minimal and elegant:

1. Prose sits on the strongest pane. Reading surfaces are nearly opaque, and long-form text never floats over color, imagery, or motion.
2. Depth comes from blur, hairline edges, and soft shadows. Corners are squircles (`corner-shape: squircle`) over rounded radii so every pane, control, and pill carries the same soft superellipse, with a graceful round fallback where unsupported. No hard offset shadows, no square corners, no neon glow, no gradient text, no glass applied to every box.
3. Teal is the only interactive accent. Green, amber, blue, and red keep their state meanings. Every glass value derives from the tokens already in use.

## Palette (kept)

The hue palette stays. The dark accent sits one step deeper so it reads as teal on dark glass instead of pale mint, and it still clears 4.5:1 on every dark surface. Glass tints, borders, and shadows derive from these values with alpha and `color-mix`.

| Token | Light | Dark | Role |
|---|---|---|---|
| `--page` | `#d7dee9` | `#141a23` | Ground behind everything; dark docs, standalone, and 404 pages use `#0f141c` so the reading sheet or open composition separates from the backdrop |
| `--surface` | `#edf1f6` | `#1a202a` | Quiet panel surface |
| `--surface-strong` | `#f3f6fa` | `#1e2530` | Reading pane and glass base |
| `--band` | `#e5e9f0` | `#1c222c` | Code wells and inset bands |
| `--selected` | `#dce8e7` | `#1f3436` | Selected rows and active areas |
| `--prose` | `#1c2430` | `#e7ecf3` | Body text and headings |
| `--dim` | `#566173` | `#a3adbc` | Secondary text |
| `--faint` | `#6c7788` | `#929cab` | Metadata and quiet labels |
| `--accent` | `#0e746b` | `#31b6a7` | Links, actions, focus, active markers |
| `--accent-soft` | `#cfe6e2` | `#1e3d3d` | Accent washes and selected states |
| `--hover-bg` | `color-mix(accent-soft 62%, transparent)` | `color-mix(accent-soft 62%, transparent)` | Shared hover fill across controls, rows, and cards; the header search trigger keeps its neutral surface wash |
| `--hover-border` | `color-mix(accent 46%, rule)` | `color-mix(accent 46%, rule)` | Shared hover outline on bordered controls and cards |
| `--on-accent` | `#f3fbf9` | `#0c1a1a` | Text on accent fills |
| `--rule` | `#d3dae4` | `#2a333f` | Hairlines and dividers |
| `--rule-strong` | `#b3bfce` | `#3d4959` | Stronger edges |
| `--user` | `#2a6e35` | `#7fd08a` | Success and user state |
| `--queued` | `#9a5a09` | `#f0a35e` | Queued and pending state |
| `--steer` | `#14628f` | `#6fc6f5` | Informational and steering state |
| `--alert` | `#b33a32` | `#ff7b72` | Errors and destructive actions |
| `--warn` | `#7f5a08` | `#e3ba62` | Warnings |

Code scopes alias `--surface`, `--band`, `--selected`, `--rule`, and `--dim` as `--code-bg`, `--code-band`, `--code-selected`, `--code-border`, and `--code-dim`, so code wells and TUI mocks share the cool docs surfaces. Callouts use dedicated opaque `--callout-*-bg`, `--callout-*-border`, and `--callout-*-ink` tokens per semantic variant.

## Glass material

One material, three CSS strengths plus a refracted liquid-glass treatment on the chrome, install bar, and landing cards. CSS blur radius stays under 28px.

| Layer | Blur | Background | Used on |
|---|---|---|---|
| Chrome glass | `20px`, saturate `1.35` | `color-mix(in srgb, var(--surface-strong) 72%, transparent)` | Sidebar rail, area cards, and the CSS fallback for the header |
| Reading glass | `16px`, saturate `1.25` | `color-mix(in srgb, var(--surface-strong) 90%, transparent)` | Article sheet, standalone pages, inline table of contents |
| Footer band | `18px`, saturate `1.3` | `color-mix(in srgb, var(--surface-strong) 62%, transparent)` | CSS fallback for the footer |
| Floating glass | `24px` to `28px`, saturate `1.4` | `color-mix(in srgb, var(--surface-strong) 82% to 94%, transparent)` | Mobile nav sheet, version menus, and the CSS fallback for the search dialog |

Liquid glass: when WebGL is available, the header, footer, search dialog, landing area cards, and install bar render their glass with a local WebGL shader. The header and footer also keep a `backdrop-filter: blur(6px) saturate(1.15)` beneath the shader at `0.3` canvas opacity, so scrolled content blurs through the band while the shader still supplies the lens, tint, rim, and shadow; the remaining targets use the shader alone instead of `backdrop-filter`. A hidden ground canvas in `src/scripts/liquid-glass.ts` paints the page color, grain, and topography at 1:1, a two-pass separable blur downsamples it to a low-resolution texture, and each surface draws its own panel through one shared WebGL context and copies the result into a per-element 2D `<canvas class="liquid-canvas">`. The shader evaluates a single rounded-rect SDF: one anti-aliased edge, a subtle refracted sample with edge-normal displacement, a small chroma split, saturation and brightness adjustment, a `--surface-strong` tint mix, a top hairline and rim highlight, and one soft outer shadow. There is no inner stroke, inner glow, rim stroke, or second CSS overlay; every panel paints exactly one edge and one shadow.

- Per-kind tuning (light / dark): header and footer use `radius: 0` with the landing-card material — `tint: 0.3 / 0.55`, `blurMix: 0.42`, `refraction: 13`, `chroma: 1`, `lens: 20`, an inset shadow (`26px` inset, `38px` spread, `16px` down) at `0.18 / 0.14`, and `highlight: 0.42 / 0.11` — without the hover tint or accent ring. Landing cards use `radius: 18`, the same material, `tint: 0.3 / 0.55` deepening to `0.42 / 0.64` on hover, and an accent ring on hover. The install bar uses `radius: 14`, `tint: 0.36 / 0.6`, `blurMix: 0.45`, `refraction: 11`, `chroma: 1`, `lens: 14`, an inset shadow (`18px` inset, `26px` spread, `10px` down) at `0.12 / 0.12`, and `highlight: 0.42 / 0.11`. The search dialog uses `radius: 22`, `tint: 0.78 / 0.86`, `refraction: 12`, `lens: 18`, an inset shadow (`18px` inset, `32px` spread, `14px` down) at `0.22 / 0.18`, and `highlight: 0.4 / 0.08`. Every shadow is drawn from a rounded box shrunk by its inset and shifted down, tinted by the RGB of `--glass-shadow` (cool slate in light, black in dark), and squared into an alpha falloff, so the shadow reads soft below the panel instead of forming a hard halo around its top and sides; each look's reach stays inside the 32px shadow padding.
- Surface contract: while liquid glass is active, `html.has-liquid-glass` clears the CSS background, border, shadow, and backdrop filter on every glass target (the header and footer then reinstate the `6px` backdrop blur under their shader canvas at `0.3` opacity) and overrides `corner-shape` to `round` so the CSS squircle never fights the shader's rounded rect. `.liquid-canvas` sits at `z-index: -1` in the target's stacking context, offset by `SHADOW_PAD` (32px) on the top and sides so the shadow and lens have room; the footer canvas omits the bottom pad and shifts its panel through `u_localOffset` so the glass reaches the viewport edge. `.liquid-root` clips horizontal overflow so the shadow padding never adds page overflow or clips version menus and the mobile sheet. The search dialog keeps `overflow: visible` so its shadow is not cut off; the install wrapper is `inline-flex` and inherits horizontal clipping so the shadow padding never widens the page. The cards wrapper widens and offsets itself by the landing page's `--landing-pad-x` and restores that padding on its content, so the first and last cards' shadows render inside the clip instead of being cut at the card ends; on narrow screens the wrapper spans the viewport and the page edge clips any remaining off-screen shadow.
- Lifecycle: `.liquid-root` wraps the header, footer, install bar, landing cards, and search dialog; targets are direct children selected by class. The ground repaints on theme change, resize, font load, route swap, and search-dialog open/animation end; panels redraw on scroll for the fixed header, docked footer, cards, and install bar. The shader samples the ground at each panel's viewport position so the refraction matches the backdrop behind it. It redraws only dirty frames and has no time-based animation. Boot starts as soon as the topography backdrop is ready, attaches canvases, and gates the landing entrance on `html.has-entrance-ready` so the first visible frame already uses shader glass; during the card and install-row entrance it repaints the moving panels each animation frame and settles once the animations finish. Client-side navigations dispose on `astro:before-swap` and re-boot on `astro:after-swap`. It skips itself on pages without any glass targets or when WebGL is unavailable, leaving the CSS fallback visible and marking the entrance ready.
- Home page: the landing cover renders without the site header and footer (`BaseLayout`'s `chrome={false}`), leaving the title, tagline, glass install bar, and glass cards alone over the backdrop. Docs pages keep the full chrome.
- Reduced motion stops the landing entrance and ambient motion, but keeps the static liquid glass; only transparency, contrast, and forced-color preferences, or missing WebGL, skip it and leave the CSS fallback in place.

Edges and light:

- Hairline border: `1px solid color-mix(in srgb, #ffffff 55%, var(--rule))` in light mode, `color-mix(in srgb, #ffffff 12%, var(--rule))` in dark mode.
- Top edge highlight: `inset 0 1px 0 rgba(255, 255, 255, 0.7)` in light mode, `rgba(255, 255, 255, 0.07)` in dark mode.
- Soft shadow, light: `0 1px 2px rgba(28, 36, 48, 0.05), 0 18px 40px -20px rgba(28, 36, 48, 0.28)`.
- Soft shadow, dark: `0 1px 0 rgba(255, 255, 255, 0.03), 0 22px 48px -24px rgba(0, 0, 0, 0.7)`.
- Topography and grain backdrop: every page draws a contour field directly on the page ground through the body's `has-backdrop` class. The landing cover shows it at full strength, while docs pages use a more transparent version at 42% opacity so it stays quiet behind the glass. The landing cover adds two low-opacity `--accent` light bands that sweep along the contour paths as ambient motion; docs pages keep flat contours with no gradient sweep. A faint fractal-noise grain layer fills the same fixed ambient layer at 6% soft-light in light mode and 9% in dark mode. Contours use flat `--dim` strokes: minor contours hold 26% light or 15% dark stroke opacity and index contours 38% light or 22% dark. Twenty evenly spaced elevation levels trace a fresh random surface on each load. Each landscape has a peak and a valley. All such features stay outside the central 75% of the frame and at least 45% of the frame height apart. A radial mask quiets the field behind the hero and lets it settle toward the edges. The contour field is hidden under `prefers-contrast: more`.
- Fallback: when WebGL is unavailable the header, footer, search dialog, and landing cards keep CSS frosted glass; when `backdrop-filter` is unsupported, or the visitor asks for reduced transparency, more contrast, or forced colors, glass surfaces become solid `--surface-strong` (callouts use `--callout-bg`) with the same border and shadow. Text contrast never depends on the blur.

## Layering

1. Ground: `--page`, with the grain and topography backdrop on every page; the landing cover carries the contour field at full strength and docs pages at reduced opacity.
2. Reading plane: article sheet and standalone pages at reading glass strength, `22px` radius, soft shadow; the inline table of contents uses the same glass over a `14px` radius.
3. Chrome: fixed header in liquid glass with a tighter shadow once the page scrolls. The sidebar sits on a CSS glass rail. The footer is a quiet liquid-glass band, not a dark bar. The landing install bar and area cards sit on their own liquid-glass canvases, so the topography refracts through them.
4. Floating: search dialog in liquid glass over a blurred scrim, mobile nav sheet over a blurred scrim, header, footer, and mobile-sheet version menus, copy feedback tooltip.

## Radii and spacing

| Token | Value | Used on |
|---|---|---|
| `--radius-sm` | `10px` | small controls, icon tiles |
| `--radius` | `14px` | buttons, inputs, code blocks, callouts |
| `--radius-lg` | `22px` | article sheet, cards, dialogs |
| `--radius-pill` | `999px` | status chips only |

Every rounded element also sets `corner-shape: squircle` on the base universal rule, so cards, sheets, controls, icon tiles, callouts, code frames, pills, and copy controls share superellipse corners. Browsers without `corner-shape` fall back to the matching `border-radius`. Spacing follows a 4px scale. Section gap is `4rem` to `6rem`; card padding is `1.25rem` to `1.75rem`. Buttons stay at `12px` radius. The install-bar and code-block copy controls share the same `10px` squircle, so the page does not turn into a field of pill shapes.

## Typography

Geist sets headings, body, and controls. Geist Mono sets code, commands, literal output, and small metadata. JetBrains Mono sets the TUI mock. No display serif, no all-caps eyebrows, no gradient text.

| Role | Face | Size | Weight | Notes |
|---|---|---|---|---|
| Landing title | Geist | `clamp(5.9rem, 26vw, 8.5rem)` | 680 | line-height 0.9, tracking `-0.06em` with a `0.0475em` gap between `r` and `v` |
| Article title | Geist | `clamp(2rem, 1.6rem + 1.5vw, 2.75rem)` | 650 | line-height 1.1, tracking `-0.03em` |
| Section heading | Geist | `clamp(1.5rem, 1.2rem + 1vw, 2rem)` | 620 | line-height 1.2 |
| Body | Geist | `1rem` | 400 | line-height 1.65, measure `69ch` |
| UI and buttons | Geist | `0.92rem` | 560 | no uppercase labels |
| Code and metadata | Geist Mono | `0.85rem` | 400 to 500 | literal strings only |
| TUI mock | JetBrains Mono | `0.8rem` | 400 and 600 | terminal preview face, separate from code |

## Motion

The feel is float and settle. Elements rise a short distance, decelerate, and stop. Nothing bounces, snaps, or shifts layout on hover.

- Tokens: `--dur-fast: 160ms`, `--dur: 240ms`, `--dur-slow: 520ms`, `--ease-out: cubic-bezier(0.16, 1, 0.3, 1)`, `--ease-entrance: cubic-bezier(0.33, 0, 0.2, 1)`.
- Entrance: `14px` rise plus fade, staggered `70ms` across cards and list rows.
- Hover: nothing moves and no glow or inset edge appears. Hovers share one cyan treatment: controls, rows, and links fill with `--hover-bg`; bordered controls, pager links, and cards also take the `--hover-border` cyan outline; icons and arrows pick up `--accent`; and area cards deepen their glass and turn their title cyan. The header search trigger keeps its previous neutral surface wash, takes the `--hover-border` cyan outline, and its search icon picks up `--accent`. Open pickers keep their stronger accent outline instead of the hover outline. No transform, no hard offsets, no box-shadow change.
- Header: glass opacity and shadow tighten after `12px` of scroll.
- Dialog: scrim fades, panel slides in slightly from `-10px` and scales from `0.985` to `1`.
- Page changes: internal navigations swap in place through Astro's ClientRouter and cross-fade the viewport over `180ms` out and `300ms` in over the page ground. Browsers without View Transitions use Astro's animation fallback, and the page ground stays painted on the root canvas throughout.
- Ambient motion: the topography fades in and drifts on a 48 second loop across the cover and docs pages. On the cover, two soft accent-light gradient bands sweep across the contour paths over 24 seconds. The landing cover enters in sequence without a visibility flash: the title is visible immediately, the tagline fades in over `620ms` at `80ms`, the install row over `520ms` at `240ms`, and the three area cards rise in a staggered sequence over `300ms` each with a `180ms` stagger starting at `520ms`. Under `.js`, the install row and cards wait on `html.has-entrance-ready` (set the same tick the shader is ready, with an 1800ms fallback) so the CSS fallback never shows before the shader takes over. The home page has no header, so no titlebar enters. The entrance uses the softer `--ease-entrance` curve so each fade spreads across its duration instead of snapping in. All motion and the fade stop under `prefers-reduced-motion`.
- Reduced motion: every transform and drift is disabled; state changes remain as instant color and opacity shifts.

## Iconography

Lucide outline icons at `1.75` stroke. Every control, docs area, sidebar page, and index card has its own icon. Icon tiles are `38px` squares at `12px` radius (with `26px` to `38px` variants in the sidebar and cards) that pair the cyan `--accent` foreground with an `--accent-soft` wash and a matching hairline border. One cyan icon treatment runs across every tile; icons never sit on a wash of their own non-accent color. The tones are:

| Tone | Color | Used on |
|---|---|---|
| `accent` | `--accent` | Documentation, brand, default edges, and every icon tile |
| `steer` | `--steer` | Reference, Concepts |
| `queued` | `--queued` | Changelog, Architecture |
| `user` | `--user` | Reserved for user state |

The brand tile is `34px` with a white Lucide `cog` mark on `color-mix(in srgb, var(--accent) 72%, #082421)`. Sidebar page rows use small plain `--faint` icons that turn `--accent` when current. The sidebar starts with the first navigation group and has no section header. On compact viewports the sidebar rail is hidden and its page index moves into the navbar's mobile menu. The Lucide `cog` mark is the brand mark, the site icon, and the favicon; the favicon uses the dark-mode tile (`#268d81` with a white cog). The GitHub link uses a solid brand glyph because Lucide ships no brand icons. No emoji icons, no mixed icon sets, no filled and outline styles in the same row.

## Components

- Header: appears on docs, standalone, and 404 pages, absent on the home page. Fixed chrome glass flush with the top edge, `68px` tall (`54px` mobile), tightening shadow and opacity after `12px` of scroll, with matching body padding so content starts below it. Left is the filled accent cog tile and wordmark with a rounded focus ring; the cog tile responds on hover and press. The three areas, Documentation, Reference, and Changelog, sit in one flat row, each with its own icon. Search, GitHub, the version menu, and an icon-only theme toggle sit on the right, with one mobile menu toggle replacing the row below `980px`. The open mobile menu is a single scrollable sheet with a version menu and labeled theme toggle kept top-aligned when the picker expands inline, then the area links and the current section's page index, over a dimmed scrim. It locks page scroll, closes on outside click, Escape, or resizing above the breakpoint, and returns focus to the toggle. No product tab switcher.
- Landing cover: the cover omits the site header and footer so the backdrop stays uninterrupted. The oversized Servo title, a balanced short tagline, and the install command in a glass command bar with a `10px` squircle icon-only copy control and a primary button to the docs sit centered as one group above three glass area cards for Documentation, Reference, and Changelog that anchor the bottom over the topography backdrop, each with a cyan accent icon tile. The cover holds at least the full viewport height (`100dvh`, with a `100svh` fallback, via `--landing-header-offset: 0px`), the hero keeps a `340px` minimum height so its content never squeezes, and there is no footer below it. The bottom padding uses `--landing-bottom-space` (`64px` desktop, `36px` mobile). Below `720px` the cover holds at least `680px`, the hero grows to `clamp(440px, 68dvh, 560px)` with `12px` block margins so the title sits front and center, the cards stack, the actions stack, and the spacing tightens.
- Docs shell: three columns, `230px` sidebar, fluid article, `184px` table of contents. The sidebar is a section-scoped running index, grouped under Getting Started, Concepts, and Architecture for Documentation, with a Lucide icon per page, the current page in `--selected`, and a teal icon marker. The sidebar starts directly with its first group and has no section header. Group disclosures collapse and remember their state for the session; the active page's trail is always expanded and scrolled into view. The article sheet uses reading glass, with a hairline rule between the page subtitle and the body. Archived releases open on a centered overview of section cards linking into that edition, then continue in the same three-column shell. The table of contents is quiet, with an accent marker on the active heading and its active link kept in view. Its separator rail uses `--rule-strong`, and on light themes its heading and links use a slightly darker ink; hover settles into a soft accent pill, and the active heading takes a stronger teal fill so it stays clear over the pale backdrop. The same spy drives both table-of-contents renderings: a sticky rail on desktop and a collapsible inline panel above the article at `1120px` and below.
- Block grid: `Blocks` and `Block` (MDX) lay out at-a-glance architecture facts in a two-column grid that collapses to one column at `720px`. Each block is a quiet recessed well with a `14px` squircle radius, a hairline `--rule` border, and no shadow or hover state. A block may carry a plain `--accent` icon, a mono title for crate names, a quiet mono meta label on the right, or `wide` to span both columns. Body copy uses `--dim`, with no nested cards or lists.
- Inline code: transparent ground with a `1px` hairline outline tinted from `--rule-strong`, a `5px` radius, and cloned line decorations when wrapping. Inside a callout, the outline tints from the callout ink instead.
- Code blocks: rendered by Expressive Code as cool code wells with a `14px` radius, squircle corners, a `1px` `--code-border` hairline, compact `7px` block and `13px` inline padding matching the install bar, a `32px` minimum line area so single-line blocks match the install bar's `48px` height, and horizontal scrolling inside the block. Shell languages (`bash`, `sh`, `zsh`, `console`, `shell`, `fish`, `nu`, `powershell`, and other shell dialects) drop the title bar entirely. Other languages carry a flat `34px` `--code-band` title bar with a hairline bottom border and a `--code-dim` label inset to align with the code, naming the filename when one is given and otherwise `Rust`, `JSON`, `JSONC`, `TOML`, or `Text`; no default `Terminal` title appears. The title bar matches the TUI mock topbar instead of rendering editor-style tabs. The copy control matches the install-bar control exactly: a `32px` squared `10px` button in the top-right corner of the block, inset `8px` from the edge on headerless blocks and centered in the title bar on titled blocks, with a `14px` gap before the first line on headerless blocks and a Lucide copy icon, `--surface-strong` at 78% fill, a `--rule` hairline at 82%, and a `--dim` stroke icon, hovering to the shared cyan fill and outline and a `--prose` icon. Single-line blocks keep the control visible, while multi-line blocks reveal it on hover or keyboard focus. On copy, it switches to the accent check, border, and soft fill for the same duration and shows no tooltip. Light and dark code surfaces use the cool docs surfaces (`#edf1f6` and `#1a202a`) with cool bands (`#e5e9f0` and `#1c222c`) and borders (`#d3dae4` and `#2a333f`), never the TUI paper grounds. Syntax colors reproduce the terminal highlighter's neonchalk palette and text-aware rules: keywords italic magenta, strings red, functions blue, variables green, types teal, constants violet, delimiters ink, with light hues contrast-adjusted for the cool ground.
- Callouts: note, tip, warning, and archived variants use opaque semantic fills, hairline borders, and semantic label and icon inks from the `--callout-*` token set. Labels are `0.95rem` semibold with `20px` plain icons. Icons sit plain, with no tile or background. They stay solid inside prose, with no translucent color-mix patches layered over the card, and do not blur.
- Heading anchors: section headings in prose and changelog notes carry an empty permalink link (`aria-label="Link to <heading>"`) whose `#` glyph is drawn in CSS, visible on hover and keyboard focus and always shown at reduced opacity on touch devices. Heading ids are generated with `github-slugger` before Astro's heading pass so authored ids survive; changelog ids are prefixed with `v<version>` and release-note `h2` headings demote to `h3`, keeping release headings and note headings distinct.
- File tree: `FileTree`, `Folder`, and `File` (MDX) mock a file system to show what a directory holds, in place of box-drawing text. A recessed `--code-bg` well with a `14px` radius and `--code-border` hairline, like a code block, under an optional title bar in `--code-band` that names the root with an accent open-folder icon. Folders are `<details>` rows that start open and fold with the keyboard or a click, with a chevron that turns a quarter and an icon that swaps between closed and open; a folder with nothing under it is a plain row. Depth is a `--rule` hairline guide under the parent's chevron, not drawn branches. Rows are `28px` minimum in `0.82rem` Geist Mono, folder names semibold in `--prose` with an accent icon, file icons in `--dim` chosen by extension. A `note` is a dim sans remark after the name, and `highlight` washes a row in `--accent-soft` with an accent name for the file the prose is about.
- TUI mock: `TuiMock`, `TuiTurn`, `TuiReply`, and `TuiCommand` reproduce the Servo terminal surface inside tutorial pages without implying a live session. The screen sits in a 4:3 window under a macOS-style topbar: a `--code-band` strip divided by a `--code-border` hairline, with three plain traffic-light dots on the left and a centered `Servo` title in `--code-dim`. The transcript grows to fill the window so the prompt and status stay anchored at the bottom; below `720px` the window drops the fixed ratio so wrapped content does not clip. The screen sets its text in JetBrains Mono at weights 400 and 600, separate from the Geist Mono used by code blocks, while the topbar title stays in the sans stack. The screen keeps its dark palette in both docs themes, scoping dark prose, accent, and `--code-*` tones locally while captions and surrounding page follow the active theme. The screen uses `--tui-bg` and user turns use `--tui-turn-bg` for a subtler highlight against it, while the topbar and hairline keep the `--code-*` tones, with a title row for working directory, accent `⤷` branch, and usage, then the transcript slot. User turns are full-width `◆` bands, assistant replies are `●` rows, and commands show `$` descriptions with status, duration, and `↳` detail and output rows. A queue dock shows `Queued Messages` with at most the first two queued turns and `+ N more`; a busy readout pairs the accent spinner with a dim activity word and a right-aligned turn clock. The prompt field switches among a dim idle arrow, a `--steer` send arrow, and a `--queued` arrow after the dim `queue` word. The status row puts the model name in the prose tone on the left and the hints on the right: `Shift+Enter newline`, `Ctrl+O expand`, and, while busy, `Ctrl+Enter queue`. Mock captions explain the interaction, not the component. The mock uses only the TUI's real glyph vocabulary (`◆`, `●`, `$`, `↳`, `→`, `◜`, `…`) and stops the caret and spinner under reduced motion.
- Search dialog: compact floating glass panel (`660px` max width, `22px` radius, `28px` blur) over a `6px` blurred scrim. Header has a tone-washed search icon, autofocused combobox input with placeholder "Search documentation", and a close button. The input controls a listbox of option rows for assistive tech, and selection is tracked with `aria-activedescendant`. Footer has the version scope select, result count pill (`N of M` while more results remain), keycap hints (`↑↓`, `Enter`, `Esc`), and a "Pagefind" label. Result rows show a title, an optional version chip (omitted when the Pinned build has no version fragment or when scoped to a single version), and an excerpt. Results load twenty at a time with a Load more button that announces its state until the count is complete. Selection is an `--accent-soft` well with an accent-tinted hairline and no inset edge. Empty states are plain centered prose; a dev build with no index explains how to build and preview. On mobile the panel fills nearly the viewport width and the input stays at `16px`.
- Version menu: appears in the header (opening downward), in the footer (opening upward, bottom-anchored), and inline inside the mobile nav sheet. Each instance has unique control and list ids. The header trigger shows only the current version number (`x.y.z`) with no history icon; the footer and mobile-sheet triggers show the current edition (`x.y.z (latest)` or the release label). The floating glass menu has a search field that filters by version number or label, a scrollable list of editions with the current one marked, and a no-match state; entries whose target edition lacks the current page carry a `Home` hint. `Enter` opens the first visible edition. Switching maps the current path into the chosen edition when the page exists there and otherwise lands on that edition's home. This is the only edition picker; there is no `/versions` page.
- Footer: quiet glass band with the plain `Servo` wordmark on the left (no icon, no link columns) and the version menu plus theme toggle on the right. Theme controls share one preference across the header, footer, and mobile menu; the header and footer toggles are icon-only with accessible labels. The footer is absent on the home page, sits in flow at the end of the page, and docks flush to the viewport bottom once the page reaches its end, reserving matching body padding so the layout never jumps and the band stays visible during overscroll. The brand and controls stay on one row on mobile, with tightened padding and spacing below `720px`.
- Changelog: a centered standalone glass sheet at `52rem` max width. A labeled glass release picker at the top matches the version menu, lists every edition (marking the current one `(latest)` and checking the selected release), and jumps to a release when chosen; each release opens with an `h2` permalink anchor, title, date, and a `Latest` badge on the current release, plus a link to that edition's docs. Release-note sections are `h3` headings so the release list stays a flat two-level outline. Archived edition home is a standalone glass sheet on the ambient ground; the 404 page is an open, vertically centered composition on the ambient ground without a sheet or badge.

- Scrollbars: thin, rounded pills with a transparent track and a 2px inset. The thumb is a cool `--rule-strong`/`--prose` mix, shifting to a teal `--accent` mix on hover and full accent while dragging; light and dark themes follow their tokens. Desktop scrollbars reveal on hover, while touch and mobile widths keep them visible. Inner scrollbars inset their track 14px so the thumb clears rounded container corners while the page scrollbar stays full height. WebKit/Chromium get the pill via `::-webkit-scrollbar`, while Firefox falls back to thin `scrollbar-width` and `scrollbar-color`.

## Layout and voice

The top nav is flat across the three areas: Documentation, Reference, and Changelog, each with its area icon. Nesting stays low: Documentation groups pages by Getting Started, Concepts, and Architecture, while Reference stays flat and Changelog is a release log. Landing and archived edition overviews lead with the title and a short description; article headings carry their own meaning without kickers. Copy is humanized: present tense, active voice, no em dashes, no emoji, no version-pinned welcome framing. The version menus are the only places a release number appears by default.

## Accessibility and performance

- Body text holds at least 7:1 contrast on the composited reading pane. Secondary text holds 4.5:1. Accent text holds 4.5:1 on the page, glass, and band surfaces; full `--accent-soft` fills carry prose, icons, or a lighter tint behind accent text rather than accent text directly.
- Focus rings are `2px` `--accent` with a `3px` offset. Mobile targets are at least `44px`, including the version and theme controls in the mobile menu.
- Client-side navigations move focus to `#main` without scrolling or drawing a focus outline and announce the new page title through a polite live region. Heading permalinks are keyboard focusable and named. The search dialog exposes combobox/listbox/option roles, expanded state, and the active option; the mobile menu closes on Escape and restores focus to its toggle.
- At most four blurred layers render in one viewport: header, sidebar, one sheet, and a dialog when open. Rows inside lists do not each get their own blur. Liquid glass replaces the CSS blur on the landing cards, install bar, and search dialog; the header and footer stack a light CSS `backdrop-filter` beneath the shader canvas so scrolled content shows through, and only redraw dirty frames.
- `prefers-reduced-motion` stops drift, reveals, page transitions, and smooth scrolling in scripts. `prefers-reduced-transparency: reduce`, `prefers-contrast: more`, and `forced-colors: active` skip liquid glass entirely and drop CSS blur so glass surfaces render solid `--surface-strong`.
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
| Keep icon tiles on the cyan `--accent` on `--accent-soft` pairing | Pair an icon with a wash of its own non-accent color |
| Change hover with fill, border, and wash only | Shift, lift, glow, or add inset edges on hover |
| Stop motion for visitors who ask for less | Bounce, wobble, or keep ambient motion on |
