# Surface brief: public documentation site

Mode: **Read** (the `/` cover borrows one Persuade beat, but every page still succeeds by making the reader understand and act).

## Audience and scene

Developers meeting Servo for the first time, usually in a browser beside a terminal. They want to know what Servo is, install it, run a first session, and then look up exact CLI, config, session, protocol, and SDK behavior. Existing users come back for reference and to read an older version's docs.

## Visual world: a quiet page over contour lines

Text and navigation lie on one ground without panels, in two tones, with one teal accent and icons that have no color of their own. The character comes from a field of contour lines, drawn new on every load, and from Servo's own terminal, shown as it really looks. `docs/DESIGN.md` is the system, with every token and component.

## Information architecture

Five areas in one flat row: Get Started, Guides, Customize, Reference, and Changelog. `spec/tech/docs-site.md` says which pages each has and how they are addressed.

## Required surfaces

Landing, section-root redirects, article pages, archived edition overviews and pages, one page per release, designed 404, search dialog, mobile navigation, theme toggle with no-flash persistence, archive banner, searchable version menu, notes, reference tables, prev/next navigation.
