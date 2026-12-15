# Surface brief: public documentation site

Mode: **Read** (the `/` cover borrows one Persuade beat, but every page still succeeds by making the reader understand and act).

## Audience and scene

Developers meeting Servo for the first time after the 0.1.0 release, usually in a browser beside a terminal. They want to know what Servo is, install it, run a first session, and then look up exact CLI, config, session, protocol, and SDK behavior. Existing users come back for reference and to read a previous version's docs.

## Visual world — "A field manual for a quiet machine"

Warm paper by day, deep ink by night. Servo's terminal role colors and glyphs are inherited, but spent only where they carry meaning: accent for links and focus, green for success or run, orange for caution, blue for controls, red for errors. Newsreader sets the reading surface and large display lines; IBM Plex Mono marks commands, metadata, labels, and transcripts; Instrument Sans carries navigation and controls. One-pixel rules organize the page instead of cards, shadows, gradients, or rounded containers. 68ch measure, deep margins, monospaced marginalia, uppercase mono section labels, and a version indicator that reads like an edition stamp.

## Signature devices

- The `/` cover is an asymmetric typographic composition: oversized Newsreader display, a narrow mono field note, and a static accessible transcript figure rendered from real markup.
- The docs sidebar is a "running index": the full book's areas and pages remain visible, with the current page marked by a glyph and focus color.
- Archived versions wear a banner and stay inside their own `/v/<version>/` tree; the switcher preserves the current page when it exists in the target edition and otherwise falls back to that edition's home.
- Code blocks carry an optional filename or shell label, a working copy button, and the same syntax palette as the terminal.

## Required surfaces

Landing, docs home and article pages, archived edition pages, versions history, changelog, designed 404, search dialog, mobile navigation, theme toggle with no-flash persistence, archive banner, version selector, callouts, steps, key/value lists, transcript figure, reference tables, prev/next navigation.

## Constraints

No client framework runtime, no third-party search or theme, no CMS, no analytics. Shipped 0.1.0 behavior only. Static HTML/CSS with small progressive scripts. Keyboard complete, visible focus, 4.5:1 body contrast, 44px mobile targets, reduced motion respected, checked at 390 / 768 / 1440.
