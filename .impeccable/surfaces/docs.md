# Surface brief: public documentation site

Mode: **Read** (the `/` cover borrows one Persuade beat, but every page still succeeds by making the reader understand and act).

## Audience and scene

Developers meeting Servo for the first time, usually in a browser beside a terminal. They want to know what Servo is, install it, run a first session, and then look up exact CLI, config, session, protocol, and SDK behavior. Existing users come back for reference and to read an older version's docs.

## Visual world — "Soft hardware, quiet terminal"

A light, tactile docs surface with the calm of a well-made tool. Semi-neumorphism: soft raised cards on a cool paper ground, paired light and dark shadows, generous curves, and inset wells for code, inputs, and active states. Instrument Sans sets the whole reading surface and large display lines; IBM Plex Mono marks commands, metadata, labels, and transcripts. Tabler outline icons carry navigation, actions, and callout meaning, and the Tabler `nut` mark is the Servo icon and favicon. Teal accent for links, focus, and active states, with the terminal role colors used only for status. 68ch measure, deep margins, and motion that arrives gently and settles quickly.

## Signature devices

- The `/` cover leads with the `/` nut mark, a large sans-serif headline, and a live transcript figure rendered from real markup. Docs links come first; the latest release is assumed, so the cover carries no version-pinned framing.
- The header nav is docs-first: Docs, Guides, and Changelog, with one flat row instead of nested menus. The version switcher lives in the footer, defaults to the latest release, and maps the current page into the chosen edition.
- The docs sidebar is a "running index": the full book's areas and pages remain visible, with the current page marked on a soft selected well.
- Archived versions wear a banner and stay inside their own `/v/<version>/` tree; the switcher preserves the current page when it exists in the target edition and otherwise falls back to that edition's home.
- Code blocks sit in inset wells with an optional filename or shell label, a working copy button, and the same syntax palette as the terminal.
- Motion fades and lifts content into place as it enters the viewport, and respects `prefers-reduced-motion`.

## Required surfaces

Landing, docs home and article pages, archived edition pages, versions history, changelog, designed 404, search dialog, mobile navigation, theme toggle with no-flash persistence, archive banner, version selector in the footer, callouts, steps, key/value lists, transcript figure, reference tables, prev/next navigation.

## Constraints

No client framework runtime, no third-party search or theme, no CMS, no analytics. Shipped 0.1.0 behavior only. Static HTML/CSS with small progressive scripts. Keyboard complete, visible focus, 4.5:1 body contrast, 44px mobile targets, reduced motion respected, checked at 390 / 768 / 1440.
