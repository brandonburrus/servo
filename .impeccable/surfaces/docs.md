# Surface brief: public documentation site

Mode: **Read** (the `/` cover borrows one Persuade beat, but every page still succeeds by making the reader understand and act).

## Audience and scene

Developers meeting Servo for the first time, usually in a browser beside a terminal. They want to know what Servo is, install it, run a first session, and then look up exact CLI, config, session, protocol, and SDK behavior. Existing users come back for reference and to read an older version's docs.

## Visual world — "Quiet glass over cool daylight"

A light, composed docs surface where depth comes from frosted glass instead of raised plastic. The cool blue-grey ground and teal accent stay. Chrome, sidebar rails, the footer, search, and floating panels sit as frosted panes over the cool page ground, with a faint procedurally drawn topographic contour field on the cover, while long-form prose rests on a nearly opaque reading pane. Hairline edges and soft layered shadows replace hard offsets. Geist sets headings, body, and controls, paired with Geist Mono for code and metadata. Lucide outline icons carry navigation, actions, and callout meaning, and the Lucide `cog` mark is the Servo icon and favicon. The dark accent is a deeper teal (`#31b6a7`) so it holds on dark glass. 69ch measure, generous spacing, and motion that floats and settles without bouncing.

## Information architecture

Three top-level sections, no nesting past the Docs groups:

- **Docs** (`/docs/`): Getting Started, Concepts, and Architecture, served at `/docs/<group>/<slug>/`.
- **Guides** (`/guides/`): task-focused walkthroughs, served flat at `/guides/<slug>/`.
- **Reference** (`/reference/`): manual pages for CLI, configuration, session and protocol, and plugin SDK, served flat at `/reference/<slug>/`.

The shipped 0.1.0 content is 20 pages with no roadmap or planned-behavior language. The version switcher lives in the footer and defaults to the latest release.

## Signature devices

- The `/` cover hides the site header and centers an oversized Servo title and one short tagline in the opening viewport over a quiet flat `--dim` topographic contour backdrop. The contours are generated procedurally on every page load from offscreen rises and randomly oriented waves, drop closed contours so no centered rings appear, flow across the viewport as open meandering lines, fade in, and drift on one slow loop. The install command in a glass command bar with an icon-only copy control and a button into the docs sit below them, and three area cards for Docs, Guides, and Reference anchor the bottom of the full-height cover. The cover holds at least the large viewport height so the footer starts below the fold and requires a scroll. No version-pinned framing on the cover.
- The header nav is docs-first: Docs, Guides, and Reference in one flat row. Versions and Changelog live in the mobile menu's secondary list and in the footer.
- The docs sidebar is a section-scoped running index. Docs groups pages under Getting Started, Concepts, and Architecture; Guides and Reference stay flat. Every page carries its own Lucide icon; the current page sits in a soft selected well with a teal icon. Section index pages hide the sidebar and table of contents and use a title-led masthead in a single centered sheet, then hairline-separated group bands: group label and purpose line in a left column with a stacked list of directory rows (single-line truncated descriptions) to the right. Guides and Reference render one full-width stacked list. Below `760px` the group heading stacks above the list.
- Archived versions wear a banner and mirror their current paths under `/v/<version>/...`; the switcher preserves the page when it exists in the target edition and otherwise falls back to that edition's home.
- Code blocks are Expressive Code wells with a `14px` radius, squircle corners, a `1px` `--code-border` hairline, and horizontal scrolling inside the block. Shell languages drop the title bar; other languages carry a filename or generic language title. The copy control is a squared `9px` button in the code band using `--code-band`, `--code-selected`, and border tokens with an accent hover, focus ring, and success tooltip. Code surfaces use the cool docs grounds in light and dark, with the same syntax palette and token classification as the terminal and light hues adjusted for the cool ground. Corners everywhere are squircles (`corner-shape: squircle`) over rounded radii with a graceful round fallback.
- Guides can reach for the TUI mock primitives (`TuiMock`, `TuiTurn`, `TuiReply`, `TuiCommand`) to show the live surface: title row, turn bands, command evidence rows, a queue dock capped at the first two queued turns plus `+ N more`, busy readout, prompt control states, and status hints. It matches the TUI glyph and state vocabulary and stays inside the viewport at 390px.
- Callouts use opaque semantic fills, glyph tiles, hairline borders, and icon inks, never translucent color-mix patches layered over the card.
- Motion fades and lifts content into place as it enters the viewport, settles cards on hover, and stops drift, reveals, mock carets, and mock spinners under `prefers-reduced-motion`.

## Required surfaces

Landing, docs home, section indexes, article pages, archived edition pages and section indexes, versions history, changelog, designed 404, search dialog, mobile navigation, theme toggle with no-flash persistence in the footer, archive banner, version selector in the footer, callouts, reference tables, prev/next navigation.

## Constraints

No client framework runtime, no third-party search or theme, no CMS, no analytics. Shipped 0.1.0 behavior only. Static HTML/CSS with small progressive scripts. Keyboard complete, visible focus, 4.5:1 body contrast, 44px mobile targets, reduced motion respected, checked at 390 / 768 / 1440.
