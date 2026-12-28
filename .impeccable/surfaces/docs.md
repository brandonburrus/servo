# Surface brief: public documentation site

Mode: **Read** (the `/` cover borrows one Persuade beat, but every page still succeeds by making the reader understand and act).

## Audience and scene

Developers meeting Servo for the first time, usually in a browser beside a terminal. They want to know what Servo is, install it, run a first session, and then look up exact CLI, config, session, protocol, and SDK behavior. Existing users come back for reference and to read an older version's docs.

## Visual world — "Quiet glass over cool daylight"

A light, composed docs surface where depth comes from frosted glass instead of raised plastic. The cool blue-grey ground and teal accent stay. Chrome, sidebar rails, the footer, search, and floating panels sit as frosted panes over the cool page ground, with a faint procedurally drawn topographic contour field on the cover, while long-form prose rests on a nearly opaque reading pane. Hairline edges and soft layered shadows replace hard offsets. Geist sets headings, body, and controls, paired with Geist Mono for code and metadata. Lucide outline icons carry navigation, actions, and callout meaning, and the Servo mark, a cog with three spokes and nine teeth, is the icon and favicon. The dark accent is a deeper teal (`#31b6a7`) so it holds on dark glass. 69ch measure, generous spacing, and motion that floats and settles without bouncing.

## Information architecture

Three top-level areas, no nesting past the Documentation groups:

- **Documentation** (`/docs/`): Getting Started, Concepts, and Architecture, served at `/docs/<group>/<slug>/`; `/docs/` redirects to the first page.
- **Reference** (`/reference/`): manual pages for CLI, configuration, session and protocol, and the Servo SDK, served flat at `/reference/<slug>/`; `/reference/` redirects to the first page.
- **Changelog** (`/changelog/`): release notes, not a documentation group.

The shipped 0.1.0 content is 13 documentation pages plus the changelog with no roadmap or planned-behavior language. The version menu lives in the footer, defaults to the latest release, and is the only edition picker; there is no `/versions` page and no Guides section.

## Signature devices

- The `/` cover hides the site header and footer, and centers an oversized Servo title and one balanced short tagline in the upper cover over a quiet flat `--dim` topographic contour backdrop. The contours are generated procedurally on every page load from offscreen rises and randomly oriented waves at 20 elevation levels, drop closed contours so no centered rings appear, flow across the viewport as open meandering lines, fade in, and drift on one slow loop while two low-opacity accent light bands sweep along the paths. The install command in a glass command bar with a `10px` squircle icon-only copy control and a primary button into the docs sits below the tagline, above three area cards for Documentation, Reference, and Changelog that anchor the bottom. Each card leads with a cyan accent Lucide icon tile. On hover, each card takes a fixed cyan outline and its title turns cyan. A quiet `v<version>` label sits under the cards, equidistant from the cards and the viewport bottom. The cover holds at least the large viewport height.
- The header nav is flat across the three areas: Documentation, Reference, and Changelog in one row with icons. Search and GitHub sit on the right; below `980px` the row collapses into one scrollable mobile menu sheet in the navbar, with the area links followed by the current section's page index.
- The docs sidebar is a section-scoped running index. Documentation groups pages under Getting Started, Concepts, and Architecture; Reference stays flat. Every page carries its own Lucide icon plus a small cyan accent icon tile on the sidebar home link; the current page sits in a soft selected well with a teal icon. On compact viewports the sidebar rail is hidden and the page index lives in the navbar mobile menu. Section roots at `/docs/`, `/reference/`, and archived `/v/<version>/<section>/` redirect to their first page instead of rendering an index.
- Hover never shifts layout, glows, or adds a left inset edge: cards and controls change glass fill, border, text color, and wash only. No translate or lift on hover.
- Archived versions wear a banner and mirror their current paths under `/v/<version>/...`; the footer version menu preserves the page when it exists in the target edition and otherwise falls back to that edition's home. The menu has its own search field filtering by version number or label, and `Enter` opens the first visible result.
- Code blocks are Expressive Code wells with a `14px` radius, squircle corners, a `1px` `--code-border` hairline, and horizontal scrolling inside the block. Shell languages drop the title bar; other languages carry a filename or generic language title. The copy control is a squared `9px` button in the code band using `--code-band`, `--code-selected`, and border tokens with an accent hover, focus ring, and success tooltip. Code surfaces use the cool docs grounds in light and dark, with the same syntax palette and token classification as the terminal and light hues adjusted for the cool ground. Corners everywhere are squircles (`corner-shape: squircle`) over rounded radii with a graceful round fallback.
- Tutorial pages can reach for the TUI mock primitives (`TuiMock`, `TuiTurn`, `TuiReply`, `TuiCommand`) to show the live surface: title row, turn bands, command evidence rows, the folded summary, the closing line of a turn, a queue dock capped at the first two queued turns plus `+ N more`, busy readout, prompt control states, and status hints. It matches the TUI glyph and state vocabulary and stays inside the viewport at 390px.
- Callouts use opaque semantic fills, glyph tiles, hairline borders, and icon inks, never translucent color-mix patches layered over the card.
- The search dialog is a compact floating glass panel over a blurred scrim: tone-washed icon, autofocused input, close control, version scope select, result count, keycap hints, and result rows with title, optional version chip, and excerpt. Selection is an accent well with an accent-tinted hairline and no inset edge.
- The footer is a quiet glass band with a plain `Servo` wordmark on the left and the version menu plus theme toggle on the right, stacking on mobile. No link columns.
- Motion fades and lifts content into place as it enters the viewport; on the landing cover the title appears first, the install row fades in next, and the three cards rise one by one. Hover changes card and control fill without moving them, and `prefers-reduced-motion` stops drift, reveals, mock carets, and mock spinners.

## Required surfaces

Landing, section-root redirects, article pages, archived edition overviews and pages, changelog, designed 404, search dialog, mobile navigation, theme toggle with no-flash persistence in the footer, archive banner, searchable version menu in the footer, callouts, reference tables, prev/next navigation.

## Constraints

No client framework runtime, no third-party search or theme, no CMS, no analytics. Shipped 0.1.0 behavior only. Static HTML/CSS with small progressive scripts. Keyboard complete, visible focus, 4.5:1 body contrast, 44px mobile targets, reduced motion respected, checked at 390 / 768 / 1440.
