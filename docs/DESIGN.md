# Servo docs design system

Status: proposal for approval. The site still uses the previous look until this paper is accepted.

Live mockup: run `npm run dev` from `docs/` and open `/design-preview/`. The page is noindex, excluded from the sitemap, and is a review artifact rather than a public docs page.

## The idea

Quiet glass over cool daylight.

The docs already have a cool blue-grey ground, dark ink, and a teal accent. Those colors stay. Glassmorphism here is one material used to show depth: the header, sidebar, search dialog, and floating cards sit as frosted panes above the page, while the words rest on the calmest, strongest pane.

Three rules keep it minimal and elegant:

1. Prose sits on the strongest pane. Reading surfaces are nearly opaque and only ever blur a low-contrast ambient wash. Long-form text never floats over color, imagery, or motion.
2. Depth comes from blur, hairline edges, and soft shadows. No hard offset shadows, no square corners, no neon glow, no gradient text, no glass applied to every box.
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
- Ambient wash: two large radial fields on the fixed page ground, one teal from `--accent` at 9% light or 13% dark and one cool blue from `--steer` at 7% light or 10% dark. They give the glass something to pull color from. They drift on 28 second and 34 second alternate cycles, and they stop under reduced motion.
- Fallback: when `backdrop-filter` is unsupported or the visitor asks for reduced transparency or more contrast, glass surfaces become solid `--surface` with the same border and shadow. Text contrast never depends on the blur.

## Layering

1. Ground: `--page` plus the ambient wash.
2. Reading plane: article sheet and standalone pages at reading glass strength, `22px` radius, soft shadow.
3. Chrome: sticky header at chrome glass strength, hairline bottom border, deeper shadow once the page scrolls. The sidebar sits on a glass rail. The footer is a quiet glass band with a hairline top border, not a dark bar.
4. Floating: search dialog over a blurred scrim, mobile nav sheet, version popover, copy feedback pill.

## Radii and spacing

| Token | Value | Used on |
|---|---|---|
| `--radius-sm` | `10px` | small controls, icon tiles |
| `--radius` | `14px` | buttons, inputs, code blocks, callouts |
| `--radius-lg` | `22px` | article sheet, cards, dialogs |
| `--radius-pill` | `999px` | status chips and copy pills only |

Spacing follows a 4px scale. Section gap is `4rem` to `6rem`; card padding is `1.25rem` to `1.75rem`. Buttons stay at `12px` radius so the page does not turn into a field of pill shapes.

## Typography

Five sans-serif pairs are live in the mockup for review. Each pair sets one sans-serif face for headings, body, and controls, and one mono face for code, commands, literal output, and small metadata. The pair switcher updates the whole paper so the reading experience and code rhythm can be judged together. No display serif, no all-caps eyebrows, no gradient text.

| Pair | Display and body | Code and metadata | Feel |
|---|---|---|---|
| Instrument | Instrument Sans | IBM Plex Mono | Neutral humanist, current default |
| Geist | Geist | Geist Mono | Crisp and technical |
| DM Sans | DM Sans | JetBrains Mono | Warm geometric |
| Manrope | Manrope | DM Mono | Soft and rounded |
| Bricolage | Bricolage Grotesque | Instrument Sans | Expressive display, calm body and code |

Bricolage Grotesque carries large display and section headings while Instrument Sans holds body, controls, and code samples. The other four pairs use their sans-serif face for both display and body.

| Role | Face | Size | Weight | Notes |
|---|---|---|---|---|
| Landing title | Selected display face | `clamp(2.75rem, 2rem + 3vw, 4.25rem)` | 650 | line-height 1.05, tracking `-0.03em` |
| Article title | Selected display face | `clamp(2rem, 1.6rem + 1.5vw, 2.75rem)` | 650 | line-height 1.1, tracking `-0.03em` |
| Section heading | Selected display face | `clamp(1.5rem, 1.2rem + 1vw, 2rem)` | 620 | line-height 1.2 |
| Body | Selected body face | `1rem` | 400 | line-height 1.65, measure `69ch` |
| UI and buttons | Selected body face | `0.92rem` | 560 | no uppercase labels |
| Code and metadata | Selected mono face | `0.85rem` | 400 to 500 | literal strings only |

## Motion

The feel is float and settle. Elements rise a short distance, decelerate, and stop. Nothing bounces or snaps.

- Tokens: `--dur-fast: 160ms`, `--dur: 240ms`, `--dur-slow: 520ms`, `--ease-out: cubic-bezier(0.16, 1, 0.3, 1)`.
- Entrance: `14px` rise plus fade, staggered `70ms` across cards and list rows.
- Hover: cards lift `3px` and the shadow deepens. Controls brighten their glass edge. No hard offsets.
- Header: glass opacity and shadow tighten after `12px` of scroll.
- Dialog: scrim fades, panel scales from `0.97` to `1`.
- Ambient wash: slow drift, paused under `prefers-reduced-motion`.
- Reduced motion: every transform and drift is disabled; state changes remain as instant color and opacity shifts.

## Iconography

Lucide outline icons at `1.75` stroke and sizes `16`, `18`, `20`, and `24`. Every control and every docs area has its own icon. Icon tiles are `38px` squares at `12px` radius, filled with a glass or `--accent-soft` tint and a teal icon. The Lucide `cog` mark is the brand mark, the site icon, and the favicon. The GitHub link uses a solid brand glyph because Lucide ships no brand icons. No emoji icons, no mixed icon sets, no filled and outline styles in the same row.

## Components

- Header: sticky chrome glass, `68px` tall. Left is the cog tile and wordmark. The six docs areas sit in one flat row. Search, theme toggle, and GitHub sit on the right. No product tab switcher.
- Landing cover: cog mark, a plain large sans headline, one plain paragraph, the install command in a glass command bar with a copy pill, primary and ghost buttons, and a transcript figure in a floating glass card. Below: three glass capability cards, the docs area grid, and a quiet line to versions and the changelog. No version-pinned framing on the cover.
- Docs shell: three columns, `15.5rem` sidebar, fluid article, `13rem` table of contents. The sidebar is a running index on a glass rail, with the current page in `--selected` and a teal marker. The article sheet uses reading glass. The table of contents is quiet, with an accent marker on the active heading.
- Code blocks: `--band` well inside the article, `14px` radius, hairline border, top bar for filename or language, and a glass copy pill. Syntax colors come from the theme tokens.
- Callouts: `--accent-soft`, `--warn`, `--steer`, or neutral tint, a hairline border, and an icon tile. They stay solid inside prose and do not blur.
- Transcript figure: deep navy `#151a22` glass card in both themes, with a light hairline border, soft shadow, and the existing syntax colors. It reads as a terminal pane without darkening the whole page.
- Search dialog: scrim with `8px` blur and `rgba(21, 26, 34, 0.45)`, floating glass panel at `28px` blur, hairline border, result rows with `--accent-soft` hover.
- Version switcher: sits in the footer, defaults to the latest release, and maps the current path into the chosen edition. Its popover uses floating glass.
- Footer: quiet glass band with brand, doc links, and the version switcher.
- Versions, changelog, 404: standalone glass sheets on the ambient ground.

## Layout and voice

The top nav is docs-first and flat across the six docs areas. Nesting stays low: the sidebar lists every area and page in one running index. Headings carry their own meaning, so there are no eyebrows or kicker labels anywhere. Copy is humanized: present tense, active voice, no em dashes, no emoji, no version-pinned welcome framing. The version switcher is the only place a release number appears by default.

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

## Questions for review

1. Typography: which of the five pairs should the docs use?
2. Ambient wash: is the subtle two-field wash the right amount, or should the ground stay flat and quiet?
3. Reading pane: should the article sheet be reading-glass at 90% opacity, or a fully solid surface with glass only on chrome and floating panels?
4. Footer: quiet glass band, or a solid surface with a hairline top border?
