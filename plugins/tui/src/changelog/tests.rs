use servo_agent_plugin_sdk::PageContent;

use super::*;

const NOTES: &str = "\
# Changelog

- Nothing here is in a release.

## [Unreleased]

## [0.3.0-rc.1] - 2026-12-26

### Added

- **Leave with `/detach`.** The turn goes on without
  a terminal. See [the manual](https://example.com/manual).

  - Come back with `servo -r`.
- **Breaking: a newer log format.** Older versions cannot open it.
- **Only a headline**

### Fixed

- `servo session stop <id>` waits for the *agents* of the session, so nothing they wrote is lost. More.
- **Breaking:** set `a_b`
  again.

## [0.2.0] - 2026-12-17

- It stands under no kind.
";

/// What the notes say of one entry.
fn said(entry: &Entry) -> [&str; 3] {
    [&entry.headline, &entry.marked, &entry.body]
}

/// A headline is what the item has in bold first. An item without one, or whose bold words
/// only say what kind of change it is, is known by its first words.
#[test]
fn the_notes_are_read() {
    let releases = releases(NOTES);
    let named: Vec<_> = releases
        .iter()
        .map(|release| (release.version.as_str(), release.date.as_str()))
        .collect();
    assert_eq!(
        named,
        [("0.3.0-rc.1", "2026-12-26"), ("0.2.0", "2026-12-17")]
    );
    let [added, fixed] = &releases[0].sections[..] else {
        panic!("{releases:?}");
    };
    assert_eq!((added.name.as_str(), added.entries.len()), ("Added", 3));
    assert_eq!(
        said(&added.entries[0]),
        [
            "Leave with /detach",
            "Leave with `/detach`",
            "The turn goes on without\na terminal. See [the manual](https://example.com/manual).\n\n\
             - Come back with `servo -r`.",
        ]
    );
    assert_eq!(
        added.entries[0].words,
        "Leave with /detach. The turn goes on without a terminal. See the manual. \
         Come back with servo -r."
    );
    assert_eq!(
        said(&added.entries[1]),
        [
            "Breaking: a newer log format",
            "Breaking: a newer log format",
            "Older versions cannot open it.",
        ]
    );
    assert_eq!(
        said(&added.entries[2]),
        ["Only a headline", "Only a headline", ""]
    );
    assert_eq!(
        fixed.entries[0].headline,
        "servo session stop <id> waits for the agents of the session, so nothing…"
    );
    assert!(fixed.entries[0].marked.contains("\\<id\\>"));
    assert!(
        fixed.entries[0]
            .body
            .starts_with("`servo session stop <id>` waits")
    );
    assert_eq!(
        said(&fixed.entries[1]),
        [
            "Breaking: set a_b again",
            "Breaking\\: set a\\_b again",
            "**Breaking:** set `a_b`\nagain.",
        ]
    );
    let [other] = &releases[1].sections[..] else {
        panic!("{releases:?}");
    };
    assert_eq!(other.name, "Changes");
    assert_eq!(other.entries[0].headline, "It stands under no kind");
}

fn opened(notes: &str, running: &str) -> (Browser, servo_agent_plugin_sdk::BrowserSheets) {
    let page = page(notes, running).expect("there are releases");
    match page.content {
        PageContent::Browser { browser, sheets } => (browser, sheets),
        other => panic!("{other:?}"),
    }
}

/// The page starts on the running release, lists the others beside it, and has the changes
/// of each within it.
#[test]
fn the_page_has_every_release() {
    let (browser, sheets) = opened(NOTES, "0.2.0");
    let top: Vec<_> = browser
        .rows
        .iter()
        .filter(|row| row.within.is_none())
        .map(|row| (row.text.as_str(), row.mark.text.as_str(), row.at.as_str()))
        .collect();
    assert_eq!(
        top,
        [
            ("0.3.0-rc.1", "", "2026-12-26"),
            ("0.2.0", "●", "2026-12-17")
        ]
    );
    let start = &browser.rows[browser.start];
    assert_eq!(start.text, "0.2.0");
    let parts = sheets.read(browser.start, Sheet::Details);
    assert_eq!(parts[0], PagePart::note("You are running this version"));
    assert_eq!(parts[2], PagePart::markdown("- It stands under no kind"));

    let (browser, _) = opened(NOTES, "9.9.9");
    assert_eq!(
        browser.start, 0,
        "a build of no release starts on the newest"
    );
}

/// A search is through every release, whatever the case and the line breaks, and by version.
#[test]
fn a_search_is_through_every_release() {
    let (browser, sheets) = opened(NOTES, "0.2.0");
    let found = |text: &str| -> Vec<&str> {
        let rows = sheets.find(text);
        rows.iter()
            .map(|row| browser.rows[*row].text.as_str())
            .collect()
    };
    assert_eq!(found("WITHOUT A terminal"), ["Leave with /detach"]);
    assert_eq!(found("no kind"), ["It stands under no kind"]);
    assert_eq!(found("0.3.0"), ["0.3.0-rc.1"]);
    assert!(found("nowhere").is_empty());

    // Where a change belongs is said once, over the text or under it.
    let read = |text: &str| {
        let row = sheets.find(text)[0];
        (
            browser.rows[row].title.clone(),
            sheets.read(row, Sheet::Details).len(),
        )
    };
    assert_eq!(read("come back"), (None, 3));
    assert_eq!(read("no kind"), (Some("Changes in 0.2.0".to_owned()), 1));
}

#[test]
fn notes_with_no_release_are_no_page() {
    assert!(page("", "0.2.0").is_none());
    assert!(page("# Changelog\n\n## [Unreleased]\n\n- Soon\n", "0.2.0").is_none());
}
