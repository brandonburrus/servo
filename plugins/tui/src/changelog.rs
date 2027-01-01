//! `/changelog`: every release this build knows, as a page to look through.
//!
//! The notes are the Markdown of `CHANGELOG.md`: a `##` heading for each release, a `###`
//! heading for each kind of change, and a list item for each change. An item can begin with
//! a headline in bold. One without says its first words instead.

use std::ops::Range;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::protocol::rpc::{ReleaseNote, ReleaseNotes};
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    Page, PagePart, Sheet,
};

use crate::list;

/// The most characters of an entry that stand for it when it has no headline.
const FIRST_WORDS: usize = 72;

/// The notes of one release.
#[derive(Debug, Default, PartialEq, Eq)]
struct Release {
    version: String,
    date: String,
    sections: Vec<Section>,
}

/// The changes of one kind, such as `Added`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Section {
    name: String,
    entries: Vec<Entry>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Entry {
    /// Whether it came with a headline.
    named: bool,
    /// What it is called, as text.
    headline: String,
    /// The same as Markdown.
    marked: String,
    /// What it says under its headline, as Markdown.
    body: String,
    /// All of it as text, which is what a search reads.
    words: String,
}

/// The releases of `notes`, in their order. What stands under no release is left out.
fn releases(notes: &str) -> Vec<Release> {
    let mut releases: Vec<Release> = Vec::new();
    let mut events = Parser::new_ext(notes, Options::empty()).into_offset_iter();
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let title = notes[range].trim().trim_start_matches('#').trim();
                match level {
                    HeadingLevel::H2 => releases.extend(release(title)),
                    HeadingLevel::H3 => {
                        if let Some(release) = releases.last_mut() {
                            release.sections.push(Section {
                                name: title.to_owned(),
                                entries: Vec::new(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Event::Start(Tag::Item) => {
                let entry = entry(notes, range, &mut events);
                let Some(release) = releases.last_mut() else {
                    continue;
                };
                if release.sections.is_empty() {
                    release.sections.push(Section {
                        name: "Changes".to_owned(),
                        entries: Vec::new(),
                    });
                }
                if let Some(section) = release.sections.last_mut() {
                    section.entries.push(entry);
                }
            }
            _ => {}
        }
    }
    releases
}

/// The releases of `notes`, the Markdown of a changelog, for a surface that is not this one.
#[must_use]
pub fn release_notes(notes: &str) -> Vec<ReleaseNotes> {
    let releases = releases(notes).into_iter().map(|release| {
        let sections = release.sections.into_iter();
        let entries = sections.flat_map(|section| {
            let entries = section.entries.into_iter();
            entries.map(move |entry| {
                let breaking = section.name == "Breaking" || entry.words.starts_with("Breaking:");
                ReleaseNote::new(section.name.clone(), entry.marked, entry.body)
                    .with_breaking(breaking)
            })
        });
        ReleaseNotes::new(release.version, release.date, entries.collect())
    });
    releases.collect()
}

/// The release a heading such as `[0.14.0] - 2026-12-25` begins.
fn release(title: &str) -> Option<Release> {
    let (version, date) = title.split_once(" - ").unwrap_or((title, ""));
    let version = version.trim().trim_matches(['[', ']']);
    version
        .starts_with(|first: char| first.is_ascii_digit())
        .then(|| Release {
            version: version.to_owned(),
            date: date.trim().to_owned(),
            sections: Vec::new(),
        })
}

/// The entry of the item at `range`, whose events are taken up to its end.
fn entry<'a>(
    notes: &str,
    range: Range<usize>,
    events: &mut impl Iterator<Item = (Event<'a>, Range<usize>)>,
) -> Entry {
    let mut words = String::new();
    // Where the bold words the item begins with are, and what they say.
    let mut bold: Option<(Range<usize>, String)> = None;
    let mut deep = 0;
    for (event, at) in events.by_ref() {
        match event {
            Event::End(TagEnd::Item) if deep == 0 => break,
            Event::Start(Tag::Item) => deep += 1,
            Event::End(TagEnd::Item) => deep -= 1,
            Event::Start(Tag::Strong) if words.trim().is_empty() => {
                bold = Some((at, String::new()));
            }
            Event::End(TagEnd::Strong) => {
                if let Some((begins, said)) = &mut bold
                    && begins.end == at.end
                {
                    *said = words.trim().to_owned();
                }
            }
            Event::Text(text) | Event::Code(text) => words.push_str(&text),
            Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Paragraph) => words.push(' '),
            Event::Start(Tag::Paragraph | Tag::List(_)) if !words.is_empty() => words.push(' '),
            _ => {}
        }
    }
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    // One that ends in a colon, such as `Breaking:`, says what kind of change it is.
    let bold = bold.filter(|(_, said)| !said.is_empty() && !said.ends_with(':'));
    if let Some((at, said)) = bold {
        let marked = notes[at.clone()].trim_matches(['*', '_']);
        return Entry {
            named: true,
            headline: spaced(said.trim_end_matches('.')),
            marked: spaced(marked.trim_end_matches('.')),
            body: outdented(&notes[at.end..range.end]),
            words,
        };
    }
    let headline = first_words(&words);
    let text = &notes[range];
    Entry {
        named: false,
        marked: escaped(&headline),
        headline,
        body: outdented(text.trim_start().get(1..).unwrap_or_default()),
        words,
    }
}

/// The first sentence of `words`, or as much of it as there is room for.
fn first_words(words: &str) -> String {
    let sentence = words.split(". ").next().unwrap_or_default();
    list::fit_at_word(sentence.trim_end_matches('.'), FIRST_WORDS)
}

fn spaced(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Markdown that reads as `text`.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// What an item says, without the two cells in that make its lines belong to it.
fn outdented(text: &str) -> String {
    let lines = text.trim().lines();
    let lines: Vec<&str> = lines
        .map(|line| line.strip_prefix("  ").unwrap_or(line))
        .collect();
    lines.join("\n")
}

/// What a row of the page stands for.
struct Row {
    parts: Vec<PagePart>,
    /// What a search finds it by, in lower case. Nothing finds a heading.
    words: String,
}

struct Notes {
    rows: Vec<Row>,
}

impl BrowserSource for Notes {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        self.rows
            .get(row)
            .map(|row| row.parts.clone())
            .unwrap_or_default()
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let rows = self.rows.iter().enumerate();
        rows.filter(|(_, row)| row.words.contains(&text))
            .map(|(at, _)| at)
            .collect()
    }
}

/// The headlines of `section`, as a list.
fn headlines(section: &Section) -> PagePart {
    let entries = section.entries.iter();
    let items: Vec<String> = entries.map(|entry| format!("- {}", entry.marked)).collect();
    PagePart::markdown(items.join("\n"))
}

/// The page of `notes`, opened on the release that `running` is, or on the newest one.
/// `None` when there is no release in them.
pub(crate) fn page(notes: &str, running: &str) -> Option<Page> {
    let releases = releases(notes);
    if releases.is_empty() {
        return None;
    }
    let plain = |text: &str, mark: BrowserCell| BrowserRow::new(text, mark, vec![0]);
    let mut listed = Vec::new();
    let mut rows = Vec::new();
    let mut start = 0;
    for release in &releases {
        let runs = release.version == running;
        let version = listed.len();
        let mark = match runs {
            true => BrowserCell::new("●", Role::Key),
            false => BrowserCell::default(),
        };
        let mut parts = Vec::new();
        if runs {
            start = version;
            parts.push(PagePart::note("You are running this version"));
        }
        for section in &release.sections {
            parts.push(PagePart::heading(&section.name));
            parts.push(headlines(section));
        }
        listed.push(
            plain(&release.version, mark)
                .with_title(Some(format!("Servo {}", release.version)))
                .with_at(release.date.clone())
                .with_cells(vec![BrowserCell::new(&release.date, Role::Dim)]),
        );
        rows.push(Row {
            parts,
            words: format!("{} {}", release.version, release.date),
        });
        for section in &release.sections {
            let head = listed.len();
            listed.push(
                plain(&section.name, BrowserCell::default())
                    .with_kind(BrowserRowKind::Head)
                    .with_within(Some(version)),
            );
            rows.push(Row {
                parts: vec![headlines(section)],
                words: String::new(),
            });
            for entry in &section.entries {
                let place = format!("{} in {}", section.name, release.version);
                let mut parts = vec![PagePart::markdown(&entry.body)];
                // First words over the text they begin would only be said twice.
                let title = match entry.named {
                    true => {
                        parts.extend([PagePart::text(""), PagePart::note(place)]);
                        None
                    }
                    false => Some(place),
                };
                listed.push(
                    plain(&entry.headline, BrowserCell::default())
                        .with_title(title)
                        .with_under(Some(head))
                        .with_within(Some(version)),
                );
                rows.push(Row {
                    parts,
                    words: entry.words.to_lowercase(),
                });
            }
        }
    }
    // One way to look at them, so it needs no name.
    let views = vec![BrowserView::new("", vec![0])];
    let browser = Browser::new(views, vec![BrowserColumn::new("Released")], listed);
    Some(Page::browser(
        "Changelog",
        browser.with_start(start),
        Notes { rows },
    ))
}

#[cfg(test)]
mod tests;
