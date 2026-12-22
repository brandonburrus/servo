//! The list the field opens while a line is still naming something it can finish:
//! a command or skill at the start of the line, a skill after a later `/`, or a
//! file in a mention.
//!
//! It is not a floating panel: its rows sit on the field's own border language,
//! under a top edge of their own that names where the rows come from, and the
//! field's top edge becomes the seam the two of them meet on. A reader sees one box
//! that grew, not a box with another box on top of it.

use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::files::Index;
use crate::list;
use crate::palette_style::PaletteStyle;
use servo_agent_sdk::palette::{Palette, Role};

/// The most rows the list shows before it stops growing. A box that filled the
/// window would be a list to scroll through, and choosing a command is not that.
pub(crate) const SHOWN: usize = 5;

/// What a row is, which decides how it is spelled in the line and in the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A slash command, which a skill is one of.
    #[default]
    Command,
    Skill,
    File,
    /// A directory: taking it goes on into it rather than finishing the mention.
    Dir,
}

/// Where a list's rows come from, which its top edge says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Source {
    #[default]
    Commands,
    Skills,
    Files,
}

impl Source {
    /// What the box calls the rows it holds.
    fn label(self) -> &'static str {
        match self {
            Self::Commands => "Commands and skills",
            Self::Skills => "Skills",
            Self::Files => "Files",
        }
    }

    /// What a list with nothing to offer says it could not find.
    fn missing(self) -> &'static str {
        match self {
            Self::Commands => "no command matches",
            Self::Skills => "no skill matches",
            Self::Files => "no file matches",
        }
    }
}

/// One row the list can offer: what it is called and what it does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// The name, without the slash or the `@`; a path for a file.
    pub(crate) name: String,
    /// The one line `/help` gives it.
    pub(crate) summary: String,
    /// The other names it answers to, without the slash.
    ///
    /// A row is offered when the line names the command by any of them: `/exit`
    /// runs `quit`, so a list that only knew `quit` would answer a line that works
    /// with "no command matches".
    pub(crate) aliases: Vec<String>,
    pub(crate) kind: Kind,
}

/// The rows the field is offering, and which of them `Enter` would take.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Menu {
    pub(crate) rows: Vec<Candidate>,
    /// What the line has typed of the name, lower-cased: the part of a row drawn
    /// bold, because it is the part the row answered.
    pub(crate) typed: String,
    /// The row `Enter` takes, counted in `rows`.
    pub(crate) picked: usize,
    /// The first row drawn, once the list is longer than the box.
    pub(crate) first: usize,
    pub(crate) source: Source,
    /// Whether the rows are still being read, which an empty list says rather than
    /// claiming nothing is there.
    pub(crate) scanning: bool,
    /// The part of the line a row replaces when it is taken: the whole line for a
    /// command, the mention for a file. Where it starts is also what says which
    /// thing in the line this list is for.
    pub(crate) range: Range<usize>,
}

/// What taking a row does to the line.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Completion {
    pub(crate) range: Range<usize>,
    pub(crate) text: String,
}

/// A skill mention the cursor is inside after the line's leading `/`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Slash {
    /// The `/` and the word that follows it.
    pub(crate) range: Range<usize>,
    /// What has been typed after the `/`, up to the cursor.
    pub(crate) query: String,
}

/// The slash word the cursor is inside, if it is inside one.
///
/// A skill trigger starts at a `/` that begins a word, just as a file mention
/// starts at an `@` that begins a word: a path such as `src/main.rs` or a URL is
/// not one.
pub(crate) fn slash_at(text: &str, cursor: usize) -> Option<Slash> {
    let cursor = cursor.min(text.len());
    let before = text.get(..cursor)?;
    let start = before
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(at, ch)| at + ch.len_utf8());
    let query = before[start..].strip_prefix('/')?;
    let end = text[cursor..]
        .find(char::is_whitespace)
        .map_or(text.len(), |at| cursor + at);
    Some(Slash {
        range: start..end,
        query: query.to_owned(),
    })
}

/// The typed mid-prompt `/word` words that name a skill of `candidates`, exact
/// or by alias, with the canonical skill name and the byte range of the spelling.
/// A word only matches when the `/` begins a word, as the completion list reads
/// it, and a slash that arrived in a paste is text.
pub(crate) fn inline_skills(
    draft: &crate::input::Draft,
    candidates: &[Candidate],
) -> Vec<(Range<usize>, String)> {
    let text = draft.text.as_str();
    let mut skills = Vec::new();
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        let begins = at == 0
            || text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if ch != '/' || !begins {
            at += ch.len_utf8();
            continue;
        }
        let word = text[at + 1..]
            .split(char::is_whitespace)
            .next()
            .unwrap_or_default();
        let end = at + 1 + word.len();
        let typed = draft.typed_at(at)
            && !draft
                .pasted
                .iter()
                .any(|range| range.start < end && at < range.end);
        if typed
            && !word.is_empty()
            && let Some(name) = candidates
                .iter()
                .filter(|candidate| candidate.kind == Kind::Skill)
                .find(|candidate| {
                    candidate.name.eq_ignore_ascii_case(word)
                        || candidate
                            .aliases
                            .iter()
                            .any(|alias| alias.eq_ignore_ascii_case(word))
                })
        {
            skills.push((at..end, name.name.clone()));
        }
        at = end.max(at + 1);
    }
    skills
}

/// A file mention the cursor is in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Mention {
    /// The `@` and everything after it that belongs to the mention.
    pub(crate) range: Range<usize>,
    /// What has been typed of the path, up to the cursor.
    pub(crate) query: String,
}

/// The mention the cursor is inside, if it is inside one.
///
/// A mention starts at an `@` that begins the line or follows whitespace, so an
/// address with an `@` in the middle of a word is not one. It ends at the next
/// whitespace, or when it is quoted (`@"a path with spaces"`) at the closing quote.
pub(crate) fn mention_at(text: &str, cursor: usize) -> Option<Mention> {
    let cursor = cursor.min(text.len());
    let before = text.get(..cursor)?;
    let begins = |at: usize| {
        at == 0
            || text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace)
    };
    // A quote opened and not yet closed holds whitespace in the path.
    if let Some(open) = before.rfind("@\"") {
        let typed = &before[open + 2..];
        if begins(open) && !typed.contains(['"', '\n']) {
            // To the quote that closes it on this line, or to the cursor when none
            // does: the rest of the line is not the path just because a quote was
            // opened, and replacing it would delete what was written after.
            let line_end = text[cursor..]
                .find('\n')
                .map_or(text.len(), |at| cursor + at);
            let end = match text[cursor..line_end].find('"') {
                Some(at) => cursor + at + 1,
                None => cursor,
            };
            return Some(Mention {
                range: open..end,
                query: typed.to_owned(),
            });
        }
    }
    let start = before
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(at, ch)| at + ch.len_utf8());
    let word = &before[start..];
    let query = word.strip_prefix('@')?;
    if query.starts_with('"') {
        return None;
    }
    let end = text[cursor..]
        .find(char::is_whitespace)
        .map_or(text.len(), |at| cursor + at);
    Some(Mention {
        range: start..end,
        query: query.to_owned(),
    })
}

impl Menu {
    /// The list a line opens, or `None` when nothing in it is being named: not a
    /// command or a mention at all, or one that is already whole.
    ///
    /// A line that starts with `/` is a command and names nothing else, and one that
    /// starts with `!` is a shell line the person wrote out in full: neither offers
    /// files, because neither is read for mentions. A `/` that begins a later word
    /// names a skill, the same way an `@` in the line names a file.
    pub(crate) fn of(
        candidates: &[Candidate],
        files: &Index,
        text: &str,
        cursor: usize,
    ) -> Option<Self> {
        if text.starts_with('/') {
            return Self::commands(candidates, text);
        }
        if text.starts_with('!') {
            return None;
        }
        if slash_at(text, cursor).is_some() {
            return Self::skills(candidates, text, cursor);
        }
        Self::files(files, text, cursor)
    }

    fn commands(candidates: &[Candidate], text: &str) -> Option<Self> {
        // A command is one word on one line: a line past the name is not naming
        // one any more, and a second line is an argument or a draft.
        let typed = text.strip_prefix('/')?;
        if typed.contains(char::is_whitespace) {
            return None;
        }
        let needle = typed.to_ascii_lowercase();
        // A line that already names a command has nothing left to choose: the
        // list is for finishing a name, and every row it would offer is that same
        // command. Left open, it would keep the arrow keys off the history and
        // let `Enter` settle on a row instead of running what was typed — and with
        // two commands sharing a prefix, on a different command than the one the
        // line spells.
        let whole = candidates.iter().any(|candidate| {
            std::iter::once(&candidate.name)
                .chain(candidate.aliases.iter())
                .any(|name| name.to_ascii_lowercase() == needle)
        });
        if whole {
            return None;
        }
        let rows: Vec<Candidate> = candidates
            .iter()
            .filter(|candidate| {
                candidate.name.to_ascii_lowercase().starts_with(&needle)
                    || candidate
                        .aliases
                        .iter()
                        .any(|alias| alias.to_ascii_lowercase().starts_with(&needle))
            })
            .cloned()
            .collect();
        Some(Self {
            rows,
            typed: needle,
            picked: 0,
            first: 0,
            source: Source::Commands,
            scanning: false,
            range: 0..text.len(),
        })
    }

    fn skills(candidates: &[Candidate], text: &str, cursor: usize) -> Option<Self> {
        let slash = slash_at(text, cursor)?;
        let needle = slash.query.to_ascii_lowercase();
        let skills = candidates
            .iter()
            .filter(|candidate| candidate.kind == Kind::Skill);
        let whole = skills.clone().any(|candidate| {
            std::iter::once(&candidate.name)
                .chain(candidate.aliases.iter())
                .any(|name| name.to_ascii_lowercase() == needle)
        });
        if whole {
            return None;
        }
        let rows: Vec<Candidate> = skills
            .filter(|candidate| {
                candidate.name.to_ascii_lowercase().starts_with(&needle)
                    || candidate
                        .aliases
                        .iter()
                        .any(|alias| alias.to_ascii_lowercase().starts_with(&needle))
            })
            .cloned()
            .collect();
        Some(Self {
            rows,
            typed: needle,
            picked: 0,
            first: 0,
            source: Source::Skills,
            scanning: false,
            range: slash.range,
        })
    }

    fn files(files: &Index, text: &str, cursor: usize) -> Option<Self> {
        let mention = mention_at(text, cursor)?;
        // A file spelled in full is the same thing a command spelled in full is:
        // nothing is left to choose, and `Enter` sends the line.
        if files.names_file(&mention.query) {
            return None;
        }
        let rows = files
            .matching(&mention.query)
            .into_iter()
            .map(|entry| Candidate {
                name: entry.path.clone(),
                summary: String::new(),
                aliases: Vec::new(),
                kind: if entry.dir { Kind::Dir } else { Kind::File },
            })
            .collect();
        Some(Self {
            rows,
            typed: mention.query.to_ascii_lowercase(),
            picked: 0,
            first: 0,
            source: Source::Files,
            scanning: files.pending(),
            range: mention.range,
        })
    }

    /// The row `Enter` would take, when there is one.
    pub(crate) fn picked(&self) -> Option<&Candidate> {
        self.rows.get(self.picked)
    }

    /// What taking the picked row does to `text`.
    ///
    /// A command becomes the line: its name, and the space its arguments start
    /// after. A file replaces the mention with its path, quoted when the path has
    /// whitespace in it, and a space after it unless one follows already. A
    /// directory is left open, without the space and without the closing quote: it
    /// is a place to go on from, and the list opens again on what is inside it.
    pub(crate) fn completed(&self, text: &str) -> Option<Completion> {
        let row = self.picked()?;
        let done = match self.source {
            Source::Commands => Completion {
                range: 0..text.len(),
                text: format!("/{} ", row.name),
            },
            Source::Skills => {
                let spaced = text
                    .get(self.range.end..)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace));
                Completion {
                    range: self.range.clone(),
                    text: format!("/{}{}", row.name, if spaced { "" } else { " " }),
                }
            }
            Source::Files => {
                let quoted = row.name.contains(char::is_whitespace);
                let dir = row.kind == Kind::Dir;
                let mut mention = format!("@{}{}", if quoted { "\"" } else { "" }, row.name);
                if quoted && !dir {
                    mention.push('"');
                }
                let spaced = text
                    .get(self.range.end..)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace));
                if !dir && !spaced {
                    mention.push(' ');
                }
                Completion {
                    range: self.range.clone(),
                    text: mention,
                }
            }
        };
        Some(done)
    }

    /// The same rows, with the pick the field remembers put on them.
    ///
    /// The rows are read from the line every time the list is asked for; the two
    /// numbers that move through them are the field's, because they are what the
    /// keys changed. Clamped here rather than trusted: the line can have narrowed
    /// the rows since the pick was made.
    pub(crate) fn at(mut self, picked: usize, first: usize) -> Self {
        let rows = self.rows.len();
        self.picked = picked.min(rows.saturating_sub(1));
        self.first = first.min(rows.saturating_sub(self.height()));
        self
    }

    /// How many rows the box draws: at least one, because a list with nothing to
    /// offer still says so.
    pub(crate) fn height(&self) -> usize {
        self.rows.len().clamp(1, SHOWN)
    }

    /// The rows the box draws, in order.
    fn visible(&self) -> &[Candidate] {
        let end = (self.first + self.height()).min(self.rows.len());
        self.rows.get(self.first..end).unwrap_or_default()
    }
}

/// Draw the box above the field: its top edge, then its rows.
///
/// `area` is the box's own height laid out for it, which is [`Menu::height`] plus
/// the edge. The field's top edge is not drawn here: the composer draws it as the
/// seam, so the two boxes meet rather than touch.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, menu: &Menu, palette: &Palette) {
    let width = area.width as usize;
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(menu.height() + 1);
    drawn.push(list::titled_edge(
        '╭',
        '╮',
        width,
        menu.source.label(),
        palette.style(Role::Dim),
    ));
    if menu.rows.is_empty() {
        drawn.push(nothing(width, menu.source, menu.scanning, palette));
    } else {
        drawn.extend(menu.visible().iter().enumerate().map(|(index, row)| {
            let selected = menu.first + index == menu.picked;
            line(width, row, &menu.typed, selected, palette)
        }));
    }
    frame.render_widget(Paragraph::new(drawn), area);
}

/// The seam the box and the field meet on, which is the field's top edge while
/// the box is open.
pub(crate) fn seam(width: usize, palette: &Palette) -> Line<'static> {
    list::edge('├', '┤', width, palette.style(Role::Dim))
}

/// The row a list with nothing to offer shows: what happened, and what `Enter`
/// still does with the line.
///
/// The row is the box's own width. Counting the gap from the inside of the two
/// edges is what keeps the right edge on the screen: a row one cell over pushes it
/// off, and a box whose edge is missing stops reading as one object.
fn nothing(width: usize, source: Source, scanning: bool, palette: &Palette) -> Line<'static> {
    let room = width.saturating_sub(4);
    // What happened is kept whole; what `Enter` still does gives its cells up
    // first, because a line that matches nothing is about to be sent as text
    // whether or not the row can say so.
    let left = list::fit(
        match scanning {
            true => "reading the workspace",
            false => source.missing(),
        },
        room,
    );
    let right = list::fit(
        "enter sends it as text",
        room.saturating_sub(list::cells(&left) + 1),
    );
    let pad = room.saturating_sub(list::cells(&left) + list::cells(&right));
    Line::from(vec![
        Span::styled("│", palette.style(Role::Dim)),
        Span::raw(" "),
        Span::styled(left, palette.style(Role::Prose)),
        Span::raw(" ".repeat(pad)),
        Span::styled(right, palette.style(Role::Dim)),
        Span::raw(" "),
        Span::styled("│", palette.style(Role::Dim)),
    ])
}

/// One row: the name with the typed part of it bold, and what it does against the
/// right edge.
///
/// The name is fitted to what the summary leaves, so a long name is cut rather than
/// the summary pushed off the row. A path is cut from its middle, because what a
/// path is known by is where it starts and the file it ends in.
fn line(
    width: usize,
    row: &Candidate,
    typed: &str,
    selected: bool,
    palette: &Palette,
) -> Line<'static> {
    let inner = width.saturating_sub(2);
    // Both ends are fitted here rather than left to the paragraph: a row wider
    // than the box pushes the right edge off the screen, and a box whose edge is
    // missing stops reading as one object.
    let slash = matches!(row.kind, Kind::Command | Kind::Skill);
    let mark = if slash { '/' } else { '@' };
    let room = match row.kind {
        Kind::Command | Kind::Skill => inner.saturating_sub(4).max(2),
        Kind::File | Kind::Dir => inner.saturating_sub(2).max(2),
    };
    let whole = format!("{mark}{}", row.name);
    let name = match row.kind {
        Kind::Command | Kind::Skill => list::fit(&whole, room),
        Kind::File | Kind::Dir => list::mid(&whole, room),
    };
    // The marker came with the row, not from the list: only what was typed after
    // it is the part the row answered. A command was answered from its first
    // letter, and a path from wherever the typed words are in it. Offsets are
    // bytes, and the lower-casing that finds them is ASCII only, so they are the
    // same offsets in the name as it is drawn.
    let (from, to) = match row.kind {
        Kind::Command | Kind::Skill => {
            let to = name
                .char_indices()
                .nth(typed.chars().count() + 1)
                .map_or(name.len(), |(at, _)| at);
            (1, to.max(1))
        }
        Kind::File | Kind::Dir => {
            match (!typed.is_empty())
                .then(|| name.to_ascii_lowercase().find(typed))
                .flatten()
            {
                Some(at) => (at.max(1), (at + typed.len()).max(1)),
                None => (1, 1),
            }
        }
    };
    let tone = match row.kind {
        Kind::Command | Kind::Skill => Role::Accent,
        Kind::File | Kind::Dir => Role::Steer,
    };
    let role = palette.style(tone);
    let head = &name[..from];
    let (bold, tail) = name[from..].split_at(to - from);
    let mut left = vec![Span::styled(head.to_owned(), role)];
    if !bold.is_empty() {
        left.push(Span::styled(
            bold.to_owned(),
            role.add_modifier(Modifier::BOLD),
        ));
    }
    if !tail.is_empty() {
        left.push(Span::styled(tail.to_owned(), role));
    }
    let room = inner.saturating_sub(2 + list::cells(&name) + list::GAP);
    let right = vec![Span::styled(
        list::fit(&row.summary, room),
        palette.style(Role::Dim),
    )];
    list::row(width, left, right, selected, palette)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn width(line: &Line<'_>) -> usize {
        line.spans.iter().map(Span::width).sum()
    }

    /// Every row of the box is the box's width, however little it has to say: a
    /// row that is one cell over loses the right edge, and the list stops reading
    /// as one box.
    #[test]
    fn every_row_is_the_boxes_own_width() {
        let palette = Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false);
        for width_in in [80, 60, 43, 40, 20] {
            assert_eq!(
                width(&nothing(width_in, Source::Commands, false, &palette)),
                width_in
            );
            assert_eq!(
                width(&nothing(width_in, Source::Files, true, &palette)),
                width_in
            );
        }
        let rows = [
            Candidate {
                name: "resume".to_owned(),
                summary: "Resume a session from this directory".to_owned(),
                aliases: Vec::new(),
                ..Candidate::default()
            },
            Candidate {
                name: "a-command-whose-name-is-longer-than-the-terminal-it-is-listed-in".to_owned(),
                summary: "and whose summary does not fit either, which is the point".to_owned(),
                aliases: Vec::new(),
                ..Candidate::default()
            },
        ];
        for width_in in [80, 60, 40, 24] {
            for row in &rows {
                for selected in [false, true] {
                    assert_eq!(
                        width(&line(width_in, row, "re", selected, &palette)),
                        width_in,
                        "a row of {width_in} cells"
                    );
                }
            }
            assert_eq!(
                width(&list::edge('╭', '╮', width_in, palette.style(Role::Dim))),
                width_in
            );
        }
    }

    fn workspace() -> Index {
        Index::new(
            [
                ("README.md", false),
                ("my notes", true),
                ("my notes/a b.txt", false),
                ("src", true),
                ("src/main.rs", false),
                ("src/menu.rs", false),
            ]
            .map(|(path, dir)| (path.to_owned(), dir)),
        )
    }

    fn command(name: &str) -> Candidate {
        Candidate {
            name: name.to_owned(),
            ..Candidate::default()
        }
    }

    fn skill(name: &str) -> Candidate {
        Candidate {
            name: name.to_owned(),
            kind: Kind::Skill,
            ..Candidate::default()
        }
    }

    /// A skill trigger is a `/` that begins a word, wherever the word is in the
    /// line; what is typed is what is before the cursor, and it replaces the word.
    #[test]
    fn a_slash_trigger_is_a_slash_that_begins_a_word() {
        let said = |text: &str, cursor: usize| slash_at(text, cursor);
        assert_eq!(
            said("please /rev", 11),
            Some(Slash {
                range: 7..11,
                query: "rev".to_owned()
            })
        );
        assert_eq!(
            said("please /rev now", 11),
            Some(Slash {
                range: 7..11,
                query: "rev".to_owned()
            }),
            "the cursor in the middle: typed up to it, replaced to the end of the word"
        );
        assert_eq!(
            said("please /rev now", 10),
            Some(Slash {
                range: 7..11,
                query: "re".to_owned()
            })
        );
        assert_eq!(
            said("src/main.rs", 7),
            None,
            "a path inside a word is not one"
        );
        assert_eq!(said("https://example.com", 8), None, "nor is a URL");
        assert_eq!(said("please /rev now", 12), None, "past the word");
        assert_eq!(said("", 0), None);
    }

    /// A mention is an `@` that begins a word, wherever the word is in the line;
    /// what is typed of it is what is before the cursor, and what it replaces is the
    /// whole word.
    #[test]
    fn a_mention_is_an_at_that_begins_a_word() {
        let said = |text: &str, cursor: usize| mention_at(text, cursor);
        assert_eq!(
            said("look at @src/ma", 15),
            Some(Mention {
                range: 8..15,
                query: "src/ma".to_owned()
            })
        );
        assert_eq!(
            said("@", 1),
            Some(Mention {
                range: 0..1,
                query: String::new()
            })
        );
        assert_eq!(
            said("see @src/main.rs here", 8),
            Some(Mention {
                range: 4..16,
                query: "src".to_owned()
            }),
            "the cursor in the middle: typed up to it, replaced to the end of the word"
        );
        assert_eq!(
            said("one\n@sr", 7),
            Some(Mention {
                range: 4..7,
                query: "sr".to_owned()
            }),
            "on a later line"
        );
        assert_eq!(
            said("mail bob@example.com", 20),
            None,
            "an address is not one"
        );
        assert_eq!(
            said("look at @src/ma now", 19),
            None,
            "the cursor is past it"
        );
        assert_eq!(said("no mention", 5), None);
        assert_eq!(said("", 0), None);
    }

    /// A quote opened after the `@` holds whitespace in the path, until it closes.
    #[test]
    fn a_quoted_mention_holds_its_whitespace() {
        let text = r#"read @"my notes/a b"#;
        assert_eq!(
            mention_at(text, text.len()),
            Some(Mention {
                range: 5..text.len(),
                query: "my notes/a b".to_owned()
            })
        );
        let closed = r#"read @"my notes/a b.txt" and"#;
        assert_eq!(
            mention_at(closed, 20),
            Some(Mention {
                range: 5..24,
                query: "my notes/a b.".to_owned()
            }),
            "inside it, up to the closing quote"
        );
        assert_eq!(
            mention_at(closed, 24),
            None,
            "after the closing quote it is done"
        );
        assert_eq!(
            mention_at(r#"say "hi"@"x"#, 11),
            None,
            "a quote is not a mention unless it follows an `@` that begins a word"
        );
    }

    /// The list names a mention's files and the line it is in is not a command's.
    #[test]
    fn a_mention_opens_the_files_and_a_slash_opens_the_commands() {
        let files = workspace();
        let commands = [command("help"), command("model")];
        let text = "look at @src/ma";
        let menu = Menu::of(&commands, &files, text, text.len()).expect("a mention is open");
        assert_eq!(menu.source, Source::Files);
        assert_eq!(menu.range, 8..15);
        assert_eq!(menu.typed, "src/ma");
        assert_eq!(
            menu.rows
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>(),
            vec!["src/main.rs"]
        );

        let menu = Menu::of(&commands, &files, "/mo", 3).expect("a command is being named");
        assert_eq!(menu.source, Source::Commands);
        assert_eq!(menu.range, 0..3);

        // A command's line, a shell line and a line with nothing to name are not
        // offered a path, whatever the cursor is in.
        assert!(Menu::of(&commands, &files, "/model @sr", 10).is_none());
        assert!(Menu::of(&commands, &files, "!ls @sr", 7).is_none());
        assert!(Menu::of(&commands, &files, "plain words", 5).is_none());
        // A file spelled in full has nothing left to choose, and a path nothing
        // matches is a list that says so.
        assert!(Menu::of(&commands, &files, "@src/main.rs", 12).is_none());
        let none = Menu::of(&commands, &files, "@nothing", 8).expect("a mention is open");
        assert!(none.rows.is_empty());
    }

    /// A skill opens after a `/` that begins a later word, and only skills answer:
    /// a command typed there would not run, while a skill can still be named.
    #[test]
    fn a_later_slash_opens_the_skills_and_replaces_only_its_word() {
        let files = workspace();
        let candidates = [command("help"), skill("review"), skill("revise")];
        let text = "please /rev";
        let menu = Menu::of(&candidates, &files, text, text.len()).expect("a skill is open");
        assert_eq!(menu.source, Source::Skills);
        assert_eq!(menu.range, 7..11);
        assert_eq!(menu.typed, "rev");
        assert_eq!(
            menu.rows
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>(),
            vec!["review", "revise"]
        );
        let mut menu = menu;
        menu.picked = 0;
        assert_eq!(
            menu.completed(text),
            Some(Completion {
                range: 7..11,
                text: "/review ".to_owned()
            })
        );

        let text = "please /rev now";
        let menu = Menu::of(&candidates, &files, text, 11).expect("open in the middle");
        assert_eq!(
            menu.completed(text),
            Some(Completion {
                range: 7..11,
                text: "/review".to_owned()
            }),
            "a space that is already there is not doubled"
        );
        assert!(
            Menu::of(&candidates, &files, "please /review", 14).is_none(),
            "a spelled skill has nothing left to choose"
        );
        assert!(
            Menu::of(&candidates, &files, "!ls /rev", 8).is_none(),
            "a shell line is not read for skills"
        );
        let none = Menu::of(&candidates, &files, "open /tmp/file", 13)
            .expect("a later slash opens the skill list");
        assert_eq!(none.source, Source::Skills);
        assert!(none.rows.is_empty(), "and says no skill matches");
        assert_eq!(
            Menu::of(&candidates, &files, "use /rev and @sr", 16).map(|menu| menu.source),
            Some(Source::Files),
            "an @ still answers under the cursor on a line that names a skill"
        );
    }

    /// A slash row's `/name` takes the accent and a file row's `@path` takes steer
    /// blue; the typed part is bold in the same role.
    #[test]
    fn row_marks_take_the_prompt_roles() {
        let palette = Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false);
        let accent = palette.style(Role::Accent);
        let slash = line(60, &skill("review"), "re", false, &palette);
        let left = &slash.spans[2..5];
        assert_eq!(left[0].content.as_ref(), "/");
        assert_eq!(left[0].style, accent);
        assert_eq!(left[1].content.as_ref(), "re");
        assert_eq!(left[1].style, accent.add_modifier(Modifier::BOLD));
        assert_eq!(left[2].content.as_ref(), "view");
        assert_eq!(left[2].style, accent);

        let steer = palette.style(Role::Steer);
        let file = Candidate {
            name: "src/main.rs".to_owned(),
            kind: Kind::File,
            ..Candidate::default()
        };
        let path = line(60, &file, "sr", false, &palette);
        let left = &path.spans[2..5];
        assert_eq!(left[0].content.as_ref(), "@");
        assert_eq!(left[0].style, steer);
        assert_eq!(left[1].content.as_ref(), "sr");
        assert_eq!(left[1].style, steer.add_modifier(Modifier::BOLD));
        assert_eq!(left[2].content.as_ref(), "c/main.rs");
        assert_eq!(left[2].style, steer);
    }

    /// Taking a row puts a path where the mention was, with the quoting and the
    /// space the kind of row needs, and goes on into a directory.
    #[test]
    fn taking_a_row_writes_the_path_into_the_line() {
        let files = workspace();
        let take = |text: &str, rows_down: usize| {
            let mut menu = Menu::of(&[], &files, text, text.len()).expect("open");
            menu.picked = rows_down;
            menu.completed(text).expect("a row")
        };
        let done = take("read @sr", 0);
        assert_eq!(
            done,
            Completion {
                range: 5..8,
                text: "@src/".to_owned()
            },
            "a directory stays open: no space, and the list goes on inside it"
        );
        let done = take("read @src/mai", 0);
        assert_eq!(
            done.text, "@src/main.rs ",
            "a file is whole, and a space follows it"
        );
        let mut menu = Menu::of(&[], &files, "read @src/mai and", 13).expect("open in the middle");
        menu.picked = 0;
        assert_eq!(menu.range, 5..13);
        assert_eq!(
            menu.completed("read @src/mai and").map(|done| done.text),
            Some("@src/main.rs".to_owned()),
            "a space that is already there is not doubled"
        );
        let done = take("read @my", 0);
        assert_eq!(
            done.text, "@\"my notes/",
            "a quoted directory is left unclosed"
        );
        let done = take(r#"read @"my notes/a"#, 0);
        assert_eq!(
            done.text, "@\"my notes/a b.txt\" ",
            "a quoted file is closed"
        );

        let commands = [command("model")];
        let mut menu = Menu::of(&commands, &files, "/mo", 3).expect("open");
        menu.picked = 0;
        assert_eq!(
            menu.completed("/mo"),
            Some(Completion {
                range: 0..3,
                text: "/model ".to_owned()
            })
        );
    }

    /// The top edge says what the rows are, in the box's own width, and gives the
    /// name up where it does not fit.
    #[test]
    fn the_top_edge_names_the_rows_and_stays_the_boxs_width() {
        let palette = Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false);
        let dim = palette.style(Role::Dim);
        for width_in in [80, 40, 27, 26, 12] {
            for source in [Source::Commands, Source::Skills, Source::Files] {
                let edge = list::titled_edge('╭', '╮', width_in, source.label(), dim);
                assert_eq!(width(&edge), width_in, "{source:?} at {width_in}");
            }
        }
        let edge: String = list::titled_edge('╭', '╮', 30, "Files", dim)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(edge, format!("╭─ Files {}╮", "─".repeat(20)));
        let tight: String = list::titled_edge('╭', '╮', 8, "Files", dim)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(tight, "╭──────╮", "no room for a name: the plain edge");
    }

    /// A quote that is never closed ends where the cursor is: what follows it on the
    /// line is not part of the path, and taking a row must not take it away.
    #[test]
    fn an_unclosed_quote_ends_at_the_cursor() {
        let text = r#"look @"my di and more words, then send"#;
        let cursor = r#"look @"my di"#.len();
        assert_eq!(
            mention_at(text, cursor),
            Some(Mention {
                range: 5..cursor,
                query: "my di".to_owned()
            })
        );
        let two_lines = "look @\"my di\nand a second line";
        assert_eq!(
            mention_at(two_lines, "look @\"my di".len()).map(|mention| mention.range),
            Some(5..12)
        );
        let closed = r#"look @"my di" and more"#;
        assert_eq!(
            mention_at(closed, cursor).map(|mention| mention.range),
            Some(5..13),
            "a quote that does close it still ends it"
        );
    }
}
