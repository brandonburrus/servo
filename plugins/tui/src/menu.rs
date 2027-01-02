//! The list the field opens while a line is still naming something it can finish:
//! a command or skill at the start of the line, a skill after a later `/`, a file in a
//! mention, an issue after a `#`, or another session after an `&`.
//!
//! It is not a floating panel: its rows sit on the field's own border language,
//! under a top edge of their own that names where the rows come from, and the
//! field's top edge becomes the seam the two of them meet on. A reader sees one box
//! that grew, not a box with another box on top of it.

use std::collections::BTreeMap;
use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::files::Files;
use crate::list;
use crate::mention::number_end;
use crate::naming::OtherSessions;
use crate::numbers::Numbers;
use crate::palette_style::PaletteStyle;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{GithubState, NameSign, nearest};

/// What the list of issues says while GitHub is asked, with a wedge that turns after it.
const FETCHING: &str = "Fetching from GitHub...";

/// The row that lists the sessions of all projects.
const EVERYWHERE: &str = "Look in all projects";

/// The row that has the person's own words take the misspelled one.
const LEARN: &str = "Add to my words";

/// What a row is, which decides how it is spelled in the line and in the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A slash command, which a skill is one of.
    #[default]
    Command,
    Skill,
    /// A command that starts one workflow.
    Workflow,
    File,
    /// An agent, by the name of its definition.
    Agent,
    /// A directory: taking it goes on into it rather than finishing the mention.
    Dir,
    /// An issue or a pull request, by its number.
    Number,
    /// Another session, by its title in quotes or its ID.
    Session,
    /// To look for one in all projects.
    Everywhere,
    /// What a command offers for the text after its name.
    Argument,
    /// An input of the command, as its name with an `=`.
    Input,
    /// A file that is the value of one.
    InputFile,
    /// What a misspelled word may have been meant to be.
    Word,
    /// Never to mark that word again.
    Learn,
}

/// Where a list's rows come from, which its top edge says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Source {
    #[default]
    Commands,
    Skills,
    Files,
    Numbers,
    Sessions,
    Arguments,
    Spelling,
}

impl Source {
    /// What the box calls the rows it holds.
    fn label(self) -> &'static str {
        match self {
            Self::Commands => "Commands and skills",
            Self::Skills => "Skills",
            Self::Files => "Files",
            Self::Numbers => "Issues and PRs",
            Self::Sessions => "Sessions",
            Self::Arguments => "Arguments",
            Self::Spelling => "Spelling",
        }
    }

    /// What a list with nothing to offer says it could not find.
    fn missing(self) -> &'static str {
        match self {
            Self::Commands => "no command matches",
            Self::Skills => "no skill matches",
            Self::Files => "no file matches",
            Self::Numbers => "no issue or PR matches",
            Self::Sessions => "no session matches",
            Self::Arguments | Self::Spelling => "nothing matches",
        }
    }

    /// What it says while the first of its rows are being read.
    fn scanning(self) -> &'static str {
        match self {
            Self::Numbers => FETCHING,
            Self::Sessions => "reading the sessions",
            _ => "reading the workspace",
        }
    }

    /// What it says that `Enter` does with a line that it has no row for.
    fn sends(self) -> &'static str {
        match self {
            // A line that opens with `/` is never sent to the model.
            Self::Commands => "/help lists them all",
            Self::Numbers | Self::Sessions => "enter sends it as typed",
            _ => "enter sends it as text",
        }
    }
}

/// One row the list can offer: what it is called and what it does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// The name, without the slash, the `@`, the `#`, or the `&`; a path for a file.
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
    /// Whether it is a command that does nothing without an argument, so that taking it
    /// leaves the line to be finished rather than running it.
    pub(crate) needs_more: bool,
    /// What the row shows in place of its name, for an argument whose value is
    /// not what a person reads.
    pub(crate) label: Option<String>,
    /// How an issue or a pull request stands, which is the color of its number.
    pub(crate) state: Option<GithubState>,
    /// The names of the inputs a command takes as `name=value`.
    pub(crate) inputs: Vec<String>,
}

/// The command that `typed` was most likely meant to name.
pub(crate) fn meant<'a>(candidates: &'a [Candidate], typed: &str) -> Option<&'a str> {
    let names = candidates.iter().flat_map(Candidate::names);
    nearest(typed, names.map(String::as_str))
}

/// What a command offered for the text after its name, the newest answer in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Offered {
    /// The command, as the line spelled it.
    pub(crate) name: String,
    pub(crate) rows: Vec<Candidate>,
}

/// The command and what is typed after it, when `text` is one line that names a
/// command and is past its name. Nothing may be typed after it yet.
pub(crate) fn arguments_of(text: &str) -> Option<(&str, &str)> {
    let (name, args) = text.strip_prefix('/')?.split_once(' ')?;
    (!text.contains('\n')).then_some((name, args.trim_start()))
}

/// The rows the field is offering, and which of them `Enter` would take.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Menu {
    pub(crate) rows: Vec<Candidate>,
    /// What the line has typed of the name, lower-cased: the part of a row drawn
    /// bold, because it is the part the row answered.
    pub(crate) typed: String,
    /// The row a key takes, counted in `rows`.
    pub(crate) picked: usize,
    /// Whether the picked row is drawn as the choice. What a command offers is not until
    /// a row is moved to, since `Enter` runs the line as typed until then.
    pub(crate) marked: bool,
    /// The first row drawn, once the list is longer than the box.
    pub(crate) first: usize,
    /// The most rows the box shows at once.
    pub(crate) most: usize,
    pub(crate) source: Source,
    /// Whether the rows are still being read, which an empty list says rather than
    /// claiming nothing is there.
    pub(crate) scanning: bool,
    /// Why there are no rows, when that is not that nothing matches.
    pub(crate) problem: Option<String>,
    /// What the row of an empty list says while GitHub is asked, with its wedge.
    fetching: Option<String>,
    /// The command that the line was likely meant to name, when it names none.
    meant: Option<String>,
    /// The misspelled word that the rows are for, which is what the box is called then.
    word: Option<String>,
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

/// The byte ranges of the typed mid-prompt `/word` words that name a skill of
/// `candidates`, exact or by alias.
/// A word only matches when the `/` begins a word, as the completion list reads
/// it, and a slash that arrived in a paste is text.
pub(crate) fn inline_skills(
    draft: &crate::input::Draft,
    candidates: &[Candidate],
) -> Vec<Range<usize>> {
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
            && candidates
                .iter()
                .filter(|candidate| candidate.kind == Kind::Skill)
                .any(|candidate| {
                    candidate.name.eq_ignore_ascii_case(word)
                        || candidate
                            .aliases
                            .iter()
                            .any(|alias| alias.eq_ignore_ascii_case(word))
                })
        {
            skills.push(at..end);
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
    signed_at('@', text, cursor)
}

/// The name of a session that the cursor is inside, after an `&`, if it is inside one: a word, or
/// a title in quotes that is not closed before the cursor. What cannot begin a name, such as the
/// second `&` of two, begins none.
pub(crate) fn session_at(text: &str, cursor: usize) -> Option<Mention> {
    if text.starts_with(['/', '!']) {
        return None;
    }
    let named = signed_at('&', text, cursor)?;
    // One in a quoted path is part of the path.
    let path = mention_at(text, cursor).filter(|path| path.range.start < named.range.start);
    if path.is_some_and(|path| text[path.range.start..].starts_with("@\"")) {
        return None;
    }
    let begins = |query: &str| !query.starts_with(|ch: char| !ch.is_alphanumeric());
    let quoted = text[named.range.start + 1..].starts_with('"');
    (quoted || begins(&named.query)).then_some(named)
}

/// What the cursor is inside of that begins with `sign`: see [`mention_at`].
fn signed_at(sign: char, text: &str, cursor: usize) -> Option<Mention> {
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
    if let Some(open) = before.rfind(&format!("{sign}\"")) {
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
    let query = word.strip_prefix(sign)?;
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

/// Where the number is that the cursor is in, and the digits of it before the cursor, if it
/// is in one: after a `#` that begins a word, and at a whole number as far as it goes.
pub(crate) fn number_at(text: &str, cursor: usize) -> Option<Mention> {
    let cursor = cursor.min(text.len());
    let before = text.get(..cursor)?;
    let start = before.rfind(char::is_whitespace).map_or(0, |at| {
        at + before[at..].chars().next().map_or(0, char::len_utf8)
    });
    let query = before[start..].strip_prefix('#')?;
    let end = number_end(text, start).filter(|end| *end >= cursor)?;
    let whole = end == start + 1 || NameSign::number(&text[start..end]).is_some();
    whole.then(|| Mention {
        range: start..end,
        query: query.to_owned(),
    })
}

/// `rows` for a name typed as far as `typed`, or `None` when it is whole and nothing longer
/// starts with it: then nothing is left to choose, the arrow keys walk the history, and
/// `Enter` does with the line what it says. A whole one comes first, because it is what
/// the line names as it stands.
fn unfinished(mut rows: Vec<Candidate>, typed: &str) -> Option<Vec<Candidate>> {
    let Some(at) = rows.iter().position(|row| row.is(typed)) else {
        return Some(rows);
    };
    let whole = rows.remove(at);
    let longer = |name: &String| {
        name.get(..typed.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(typed))
    };
    if !rows.iter().any(|row| row.names().any(longer)) {
        return None;
    }
    rows.insert(0, whole);
    Some(rows)
}

impl Candidate {
    fn names(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.name).chain(&self.aliases)
    }

    /// Whether `typed` is the whole of one of its names. A path and a value are read as
    /// they are written, and a command in any case.
    fn is(&self, typed: &str) -> bool {
        self.names().any(|name| match self.kind {
            Kind::Command | Kind::Skill | Kind::Workflow => name.eq_ignore_ascii_case(typed),
            Kind::Everywhere => false,
            _ => name == typed,
        })
    }
}

impl Menu {
    /// The list a line opens, or `None` when nothing in it is being named: not a
    /// command or a mention at all, or one that is already whole. A whole name that a longer
    /// one starts with keeps the list, first in it, because it may not be what is meant.
    ///
    /// A line that starts with `/` is a command and names nothing else, and one that
    /// starts with `!` is a shell line the person wrote out in full: neither offers
    /// files, because neither is read for mentions. A `/` that begins a later word
    /// names a skill, the same way an `@` in the line names a file.
    pub(crate) fn of(
        candidates: &[Candidate],
        files: &Files,
        numbers: &Numbers,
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
        Self::files(files, text, cursor).or_else(|| Self::numbers(numbers, text, cursor))
    }

    /// The list of what a command offered for its arguments, or `None` when it
    /// offered nothing for this line or the line already holds one row whole and no
    /// longer one starts with it.
    pub(crate) fn arguments(offered: &Offered, text: &str) -> Option<Self> {
        let (name, typed) = arguments_of(text)?;
        if name != offered.name || offered.rows.is_empty() {
            return None;
        }
        Some(Self {
            rows: unfinished(offered.rows.clone(), typed)?,
            typed: typed.to_ascii_lowercase(),
            picked: 0,
            marked: false,
            first: 0,
            most: 0,
            source: Source::Arguments,
            scanning: false,
            problem: None,
            fetching: None,
            meant: None,
            word: None,
            range: 0..text.len(),
        })
    }

    /// What `word`, which is misspelled at `range`, may have been meant to be.
    pub(crate) fn spelling(word: &str, range: Range<usize>, offered: &[String]) -> Self {
        let row = |name: &str, kind| Candidate {
            name: name.to_owned(),
            kind,
            ..Candidate::default()
        };
        let offered = offered.iter().map(|word| row(word, Kind::Word));
        Self {
            rows: offered.chain([row(LEARN, Kind::Learn)]).collect(),
            marked: true,
            source: Source::Spelling,
            word: Some(word.to_owned()),
            range,
            ..Self::default()
        }
    }

    fn commands(candidates: &[Candidate], text: &str) -> Option<Self> {
        // A command is one word on one line: a line past the name is not naming
        // one any more, and a second line is an argument or a draft.
        let typed = text.strip_prefix('/')?;
        if typed.contains(char::is_whitespace) {
            return None;
        }
        let needle = typed.to_ascii_lowercase();
        let found = |starts: bool| {
            let needle = needle.as_str();
            candidates.iter().filter(move |candidate| {
                let name = candidate.name.to_ascii_lowercase();
                // A prompt of a server is known by its own name as much as by the server's.
                let own = name.split_once(':').map(|(_, own)| own);
                let begins = name.starts_with(needle)
                    || own.is_some_and(|own| own.starts_with(needle))
                    || candidate
                        .aliases
                        .iter()
                        .any(|alias| alias.to_ascii_lowercase().starts_with(needle));
                match starts {
                    true => begins,
                    false => !begins && name.contains(needle),
                }
            })
        };
        // The ones that only have it somewhere in them come after the others.
        let rows: Vec<Candidate> = found(true).chain(found(false)).cloned().collect();
        let meant = match rows.is_empty() {
            true => meant(candidates, typed).map(str::to_owned),
            false => None,
        };
        Some(Self {
            rows: unfinished(rows, typed)?,
            typed: needle,
            picked: 0,
            marked: true,
            first: 0,
            most: 0,
            source: Source::Commands,
            scanning: false,
            problem: None,
            fetching: None,
            meant,
            word: None,
            range: 0..text.len(),
        })
    }

    fn skills(candidates: &[Candidate], text: &str, cursor: usize) -> Option<Self> {
        let slash = slash_at(text, cursor)?;
        let needle = slash.query.to_ascii_lowercase();
        let skills = candidates
            .iter()
            .filter(|candidate| candidate.kind == Kind::Skill);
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
            rows: unfinished(rows, &slash.query)?,
            typed: needle,
            picked: 0,
            marked: true,
            first: 0,
            most: 0,
            source: Source::Skills,
            scanning: false,
            problem: None,
            fetching: None,
            meant: None,
            word: None,
            range: slash.range,
        })
    }

    fn files(files: &Files, text: &str, cursor: usize) -> Option<Self> {
        let mention = mention_at(text, cursor)?;
        let rows = unfinished(files.matching(&mention.query), &mention.query)?;
        Some(Self {
            rows,
            typed: mention.query.to_ascii_lowercase(),
            picked: 0,
            marked: true,
            first: 0,
            most: 0,
            source: Source::Files,
            scanning: files.reading(),
            problem: None,
            fetching: None,
            meant: None,
            word: None,
            range: mention.range,
        })
    }

    /// The issues and pull requests, where the project has some.
    ///
    /// It stays when the number is whole, for `Enter` to take it: a number is most often typed
    /// to its end, and the key would send a message that goes on. Until the session has said
    /// whether there is such a one, it is a row as it was typed.
    fn numbers(numbers: &Numbers, text: &str, cursor: usize) -> Option<Self> {
        let named = number_at(text, cursor).filter(|_| numbers.are_named())?;
        let mut rows = numbers.matching(&named.query);
        let scanning = numbers.reading(&named.query);
        let whole = rows.iter().position(|row| row.name == named.query);
        let typed = Candidate {
            name: named.query.clone(),
            label: Some(format!("#{}", named.query)),
            summary: FETCHING.to_owned(),
            kind: Kind::Number,
            state: numbers.state(&named.query),
            ..Candidate::default()
        };
        let first = match whole {
            Some(at) => Some(rows.remove(at)),
            None => (scanning && !named.query.is_empty()).then_some(typed),
        };
        rows.splice(0..0, first);
        Some(Self {
            rows,
            typed: named.query,
            picked: 0,
            marked: true,
            first: 0,
            most: 0,
            source: Source::Numbers,
            scanning,
            problem: numbers.problem().map(str::to_owned),
            fetching: None,
            meant: None,
            word: None,
            range: named.range,
        })
    }

    /// The other sessions, once the session has said that there are some.
    pub(crate) fn sessions(named: &OtherSessions, text: &str, cursor: usize) -> Option<Self> {
        let typing = session_at(text, cursor).filter(|_| named.are_named())?;
        let rows = named.matching(&typing.query);
        Some(Self {
            rows: unfinished(rows, &typing.query)?,
            typed: typing.query.to_ascii_lowercase(),
            marked: true,
            source: Source::Sessions,
            scanning: named.reading(&typing.query),
            range: typing.range,
            ..Self::default()
        })
    }

    /// Whether it says that GitHub is being asked.
    pub(crate) fn fetches(&self) -> bool {
        let first = self.rows.first();
        self.source == Source::Numbers
            && self.scanning
            && self.problem.is_none()
            && first.is_none_or(|row| row.summary.starts_with(FETCHING))
    }

    /// Put the wedge of `phase` after that.
    pub(crate) fn turn(&mut self, phase: u8) {
        if !self.fetches() {
            return;
        }
        let said = format!("{FETCHING} {}", crate::view::spinner(phase));
        match self.rows.first_mut() {
            Some(row) => row.summary = said,
            None => self.fetching = Some(said),
        }
    }

    /// The same rows in a box that shows no more than `most` of them.
    pub(crate) fn of_at_most(self, most: usize) -> Self {
        Self { most, ..self }
    }

    /// What the box calls the rows it holds.
    fn label(&self) -> &str {
        if let Some(word) = &self.word {
            return word;
        }
        if self.source != Source::Files {
            return self.source.label();
        }
        let any = |is: fn(&Candidate) -> bool| self.rows.iter().any(is);
        let agents = any(|row| row.kind == Kind::Agent);
        let files = any(|row| row.kind != Kind::Agent);
        match (agents, files) {
            (true, true) => "Agents and files",
            (true, false) => "Agents",
            (false, _) => Source::Files.label(),
        }
    }

    /// Say on the row of each agent which of `working` were started from it.
    pub(crate) fn say_who_works(&mut self, working: &BTreeMap<String, String>) {
        for row in &mut self.rows {
            if row.kind != Kind::Agent {
                continue;
            }
            let started = working.iter().filter(|(_, name)| **name == row.name);
            let ids: Vec<&str> = started.map(|(id, _)| id.as_str()).collect();
            row.summary = match ids.as_slice() {
                [] => continue,
                [id] => format!("running · agent {id}"),
                [ids @ .., last] => format!("running · agents {} and {last}", ids.join(", ")),
            };
        }
    }

    /// The row `Enter` would take, when there is one.
    pub(crate) fn picked(&self) -> Option<&Candidate> {
        self.rows.get(self.picked)
    }

    /// Whether the first row is what the line names in full already.
    pub(crate) fn is_whole(&self) -> bool {
        self.rows.first().is_some_and(|row| row.is(&self.typed))
    }

    /// Whether the line is finished once the picked row is in it, so that the key that takes
    /// the row sends the line too. A command runs, and so does one with the argument it
    /// offered; a name is a word of a message that goes on.
    pub(crate) fn finishes(&self) -> bool {
        self.picked().is_some_and(|row| match self.source {
            Source::Commands => row.kind == Kind::Command && !row.needs_more,
            Source::Arguments => true,
            Source::Skills
            | Source::Files
            | Source::Numbers
            | Source::Sessions
            | Source::Spelling => false,
        })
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
            Source::Arguments => {
                let (name, _) = arguments_of(text)?;
                Completion {
                    range: 0..text.len(),
                    text: format!("/{name} {}", row.name),
                }
            }
            Source::Spelling => Completion {
                range: self.range.clone(),
                text: match row.kind {
                    Kind::Learn => return None,
                    _ => row.name.clone(),
                },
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
            Source::Sessions if row.kind == Kind::Everywhere => return None,
            Source::Numbers | Source::Sessions => {
                let sign = match self.source {
                    Source::Sessions => '&',
                    _ => '#',
                };
                let spaced = text
                    .get(self.range.end..)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace));
                Completion {
                    range: self.range.clone(),
                    text: format!("{sign}{}{}", row.name, if spaced { "" } else { " " }),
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

    /// The word that the rows are for, when it is misspelled.
    pub(crate) fn word(&self) -> Option<&str> {
        self.word.as_deref()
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

    /// The same list in a box that has room for `most` rows, with the picked one in it.
    pub(crate) fn within(mut self, most: usize) -> Self {
        self.most = self.most.min(most);
        let height = self.height();
        self.first = self
            .first
            .clamp((self.picked + 1).saturating_sub(height), self.picked);
        self
    }

    /// How many rows the box draws: at least one, because a list with nothing to
    /// offer still says so.
    pub(crate) fn height(&self) -> usize {
        self.rows.len().clamp(1, self.most.max(1))
    }

    /// The rows the box draws, in order.
    pub(crate) fn visible(&self) -> &[Candidate] {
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
        menu.label(),
        palette.style(Role::Dim),
    ));
    if menu.rows.is_empty() {
        drawn.push(nothing(width, menu, palette));
    } else {
        drawn.extend(menu.visible().iter().enumerate().map(|(index, row)| {
            let selected = menu.marked && menu.first + index == menu.picked;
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
fn nothing(width: usize, menu: &Menu, palette: &Palette) -> Line<'static> {
    let room = width.saturating_sub(4);
    // What happened is kept whole; what `Enter` still does gives its cells up
    // first, because a line that matches nothing is about to be sent as text
    // whether or not the row can say so.
    let left = list::fit(
        match menu.problem.as_ref().or(menu.fetching.as_ref()) {
            Some(said) => said,
            None if menu.scanning => menu.source.scanning(),
            None => menu.source.missing(),
        },
        room,
    );
    let right = list::fit(
        menu.meant
            .as_ref()
            .map_or(menu.source.sends().into(), |name| {
                std::borrow::Cow::from(format!("did you mean /{name}?"))
            })
            .as_ref(),
        room.saturating_sub(list::cells(&left) + 1),
    );
    let pad = room.saturating_sub(list::cells(&left) + list::cells(&right));
    let tone = match menu.fetches() {
        true => Role::Dim,
        false => Role::Prose,
    };
    Line::from(vec![
        Span::styled("│", palette.style(Role::Dim)),
        Span::raw(" "),
        Span::styled(left, palette.style(tone)),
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
    let room = match row.kind {
        Kind::Command | Kind::Skill | Kind::Workflow => inner.saturating_sub(4).max(2),
        Kind::File | Kind::Agent | Kind::Dir => inner.saturating_sub(2).max(2),
        // A long title leaves the room for what it is of.
        Kind::Number | Kind::Session | Kind::Everywhere => inner
            .saturating_sub(2 + list::GAP + list::cells(&row.summary))
            .max(2),
        // A title can fill the row, and what it says about itself still shows.
        Kind::Argument | Kind::Input | Kind::InputFile | Kind::Word | Kind::Learn => {
            (inner * 2 / 3).max(2)
        }
    };
    let name = match row.kind {
        Kind::Command | Kind::Skill | Kind::Workflow => list::fit(&format!("/{}", row.name), room),
        Kind::File | Kind::Agent | Kind::Dir => list::mid(&format!("@{}", row.name), room),
        Kind::Number | Kind::Argument | Kind::Input => {
            list::fit(row.label.as_deref().unwrap_or(&row.name), room)
        }
        Kind::InputFile => list::mid(row.label.as_deref().unwrap_or(&row.name), room),
        Kind::Session => list::fit(
            &format!("&{}", row.label.as_deref().unwrap_or(&row.name)),
            room,
        ),
        Kind::Everywhere => list::fit(EVERYWHERE, room),
        Kind::Word | Kind::Learn => list::fit(&row.name, room),
    };
    // The marker came with the row, not from the list: only what was typed after
    // it is the part the row answered. A command was answered from its first
    // letter, and a path from wherever the typed words are in it. Offsets are
    // bytes, and the lower-casing that finds them is ASCII only, so they are the
    // same offsets in the name as it is drawn.
    let (from, to) = match row.kind {
        // One that was found by what stands further on in its name.
        Kind::Command | Kind::Skill | Kind::Workflow
            if !row.name.to_ascii_lowercase().starts_with(typed) =>
        {
            name.to_ascii_lowercase()
                .find(typed)
                .map_or((1, 1), |at| (at, at + typed.len()))
        }
        Kind::Command | Kind::Skill | Kind::Workflow | Kind::Agent | Kind::Number => {
            // A label can begin with anything, or be empty.
            let from = name.chars().next().map_or(0, char::len_utf8);
            let to = name
                .char_indices()
                .nth(typed.chars().count() + 1)
                .map_or(name.len(), |(at, _)| at);
            (from, to.max(from))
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
        Kind::Word | Kind::Learn | Kind::Everywhere => (0, 0),
        Kind::Session | Kind::Argument | Kind::Input | Kind::InputFile => name
            .to_ascii_lowercase()
            .find(typed)
            .map_or((0, 0), |at| (at, at + typed.len())),
    };
    let tone = match row.kind {
        Kind::Command | Kind::Skill | Kind::Argument => Role::Accent,
        Kind::Workflow | Kind::Input => Role::Workflow,
        Kind::File | Kind::Dir | Kind::InputFile => Role::Steer,
        Kind::Number => number_role(row.state),
        Kind::Agent => Role::of_agent(&row.name),
        Kind::Word => Role::Prose,
        Kind::Session => Role::Session,
        Kind::Learn | Kind::Everywhere => Role::Dim,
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
    // Only the number has its color, and a title is words to read.
    let (tail, title) = match row.kind {
        // A cut name can end inside the number, so where that ends may be no boundary.
        Kind::Number => {
            let mut at = (row.name.len() + 1).saturating_sub(to).min(tail.len());
            while !tail.is_char_boundary(at) {
                at -= 1;
            }
            tail.split_at(at)
        }
        _ => (tail, ""),
    };
    let (tail, equals) = match row.kind {
        Kind::Input => tail.split_at(tail.len() - usize::from(tail.ends_with('='))),
        _ => (tail, ""),
    };
    let dim = palette.style(Role::Dim);
    let prose = palette.style(Role::Prose);
    for (said, style) in [(tail, role), (equals, dim), (title, prose)] {
        if !said.is_empty() {
            left.push(Span::styled(said.to_owned(), style));
        }
    }
    let room = inner.saturating_sub(2 + list::cells(&name) + list::GAP);
    let right = vec![Span::styled(
        list::fit(&row.summary, room),
        palette.style(Role::Dim),
    )];
    list::row(width, left, right, selected, palette)
}

/// The role of a number, which is that of any mention until it is known how it stands.
pub(crate) fn number_role(state: Option<GithubState>) -> Role {
    state.map_or(Role::Steer, GithubState::role)
}

#[cfg(test)]
mod tests;
