//! Words of the message that is being written which may not say what the person meant: a
//! command or a file that Servo cannot find, and an English word that is misspelled.
//!
//! Everything happens on this machine. The dictionary is read on a thread of its own when
//! the first words are written, since that takes some 20 ms, and until then nothing is
//! misspelled. What looks like code is never checked, and neither is a name with a capital
//! letter in a sentence. When many words are unknown the message is in another language, and
//! none of them is marked.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use ratatui::style::Style;
use spellbook::Dictionary;

use crate::input::Draft;
use crate::menu::Candidate;
use crate::written::Look;

mod curl;
mod own;

pub(crate) use curl::{Curls, curl};

/// The longest message that is checked, which is checked again at every key.
const LONGEST: usize = 16 * 1024;

/// How many words the person is offered for a misspelled one.
const OFFERED: usize = 5;

/// With this many misspelled words, a message where they are more than a third of those that
/// were checked is not in English.
const FOREIGN: usize = 4;

/// The words of code that the dictionary does not have.
const CODE: &str = include_str!("proof/code.txt");

/// What may be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Doubt {
    /// Nothing has this name.
    Unknown,
    Misspelled,
}

/// Where they are, in order and apart.
pub(crate) type Doubts = Arc<[(Range<usize>, Doubt)]>;

/// The message, and what is known about it.
#[derive(Clone, Copy)]
pub(crate) struct Page<'a> {
    pub(crate) draft: &'a Draft,
    pub(crate) cursor: usize,
    pub(crate) commands: &'a [Candidate],
    pub(crate) agents: &'a [String],
    /// Where a path begins. With none, no file is looked for.
    pub(crate) folder: Option<&'a Path>,
    /// The file of the words that the person added.
    pub(crate) added: Option<&'a Path>,
    /// What is no prose: names, pastes, and what the terminal put there.
    pub(crate) own: &'a [Range<usize>],
    pub(crate) looks: &'a [(Range<usize>, Look)],
    /// Whether words are checked.
    pub(crate) spelling: bool,
}

/// What the last look at a message found, kept because it is drawn many times between keys.
#[derive(Default)]
struct Last {
    text: String,
    cursor: usize,
    own: Vec<Range<usize>>,
    /// How many commands there were, and agents, and whether the words could be checked.
    knew: (usize, usize, bool),
    doubts: Doubts,
}

#[derive(Default)]
pub(crate) struct Proof {
    words: Arc<OnceLock<Words>>,
    asked: std::cell::Cell<bool>,
    seen: bool,
    last: RefCell<Last>,
    /// Which paths there are, asked once for each while the message is written.
    paths: RefCell<HashMap<PathBuf, bool>>,
}

impl Proof {
    /// What is doubtful on `page`. A word that is being typed is not, until it is left.
    pub(crate) fn read(&self, page: Page<'_>) -> Doubts {
        let text = page.draft.text.as_str();
        if text.trim().is_empty() || text.len() > LONGEST {
            self.paths.borrow_mut().clear();
            return Doubts::default();
        }
        let words = self.words(page);
        let knew = (page.commands.len(), page.agents.len(), words.is_some());
        let mut last = self.last.borrow_mut();
        let same = last.text == text && last.cursor == page.cursor && last.own == page.own;
        if !same || last.knew != knew {
            let mut doubts = self.unknown(page);
            let leaves = |at: &Range<usize>| at.end != page.cursor;
            let misspelled = words
                .map(|words| words.misspelled(page))
                .unwrap_or_default();
            let misspelled = misspelled.into_iter().filter(leaves);
            doubts.extend(misspelled.map(|at| (at, Doubt::Misspelled)));
            doubts.sort_by_key(|(at, _)| at.start);
            *last = Last {
                text: text.to_owned(),
                cursor: page.cursor,
                own: page.own.to_vec(),
                knew,
                doubts: doubts.into(),
            };
        }
        Arc::clone(&last.doubts)
    }

    /// The misspelled words of `page`, the one that is being typed among them.
    pub(crate) fn misspelled(&self, page: Page<'_>) -> Vec<Range<usize>> {
        let words = self.words(page);
        words
            .map(|words| words.misspelled(page))
            .unwrap_or_default()
    }

    /// What `word` may have been meant to be, the likeliest first.
    pub(crate) fn suggest(&self, word: &str) -> Vec<String> {
        let mut found = Vec::new();
        if let Some(words) = self.words.get() {
            words.english.suggest(word, &mut found);
        }
        found.truncate(OFFERED);
        found
    }

    /// Never mark `word` again, in any session.
    pub(crate) fn learn(&mut self, word: &str, added: Option<&Path>) -> std::io::Result<()> {
        let word = bare(word).to_lowercase();
        let kept = own::keep(added, &word);
        // Nothing else holds them once they were read.
        if let Some(words) = Arc::get_mut(&mut self.words).and_then(OnceLock::get_mut) {
            words.own.insert(word);
        }
        *self.last.borrow_mut() = Last::default();
        kept
    }

    /// Whether the dictionary came since this was asked last, which marks what is written.
    pub(crate) fn came(&mut self) -> bool {
        let came = !self.seen && self.words.get().is_some();
        self.seen |= came;
        came
    }

    fn words(&self, page: Page<'_>) -> Option<&Words> {
        if !page.spelling || page.draft.text.starts_with(['/', '!']) {
            return None;
        }
        if !self.asked.replace(true) {
            let words = Arc::downgrade(&self.words);
            let folder = page.folder.map(Path::to_owned);
            let added = page.added.map(Path::to_owned);
            std::thread::spawn(move || {
                let read = Words::read(folder.as_deref(), added.as_deref());
                if let (Some(read), Some(words)) = (read, words.upgrade()) {
                    let _ = words.set(read);
                }
            });
        }
        self.words.get()
    }

    /// The command that the line runs and the files it names, where there is no such one.
    fn unknown(&self, page: Page<'_>) -> Vec<(Range<usize>, Doubt)> {
        let text = page.draft.text.as_str();
        let being_typed = |at: &Range<usize>| at.start < page.cursor && page.cursor <= at.end;
        let mut found = Vec::new();
        if let Some(line) = text.strip_prefix('/') {
            let name = line.split(char::is_whitespace).next().unwrap_or_default();
            let at = 0..name.len() + 1;
            let is = |known: &str| known.eq_ignore_ascii_case(name);
            let mut commands = page.commands.iter();
            // One with another `/` in it is a path.
            let doubtful = !name.is_empty()
                && !name.contains('/')
                && page.draft.typed_at(0)
                && !page.commands.is_empty()
                && !being_typed(&at)
                && !commands.any(|one| is(&one.name) || one.aliases.iter().any(|it| is(it)));
            if doubtful {
                found.push(at);
            }
        } else if !text.starts_with('!')
            && let Some(folder) = page.folder
        {
            let mut mentions = crate::mention::ranges(page.draft);
            let agents = crate::mention::agents(page.draft, page.agents);
            mentions.retain(|at| {
                !being_typed(at)
                    && !agents.iter().any(|(agent, _)| agent == at)
                    && !self.is_there(&text[at.clone()], folder)
            });
            found = mentions;
        }
        found.into_iter().map(|at| (at, Doubt::Unknown)).collect()
    }

    /// Whether the file that `mention` names is there, or it may name something else that
    /// only the session knows, such as a resource of a server.
    fn is_there(&self, mention: &str, folder: &Path) -> bool {
        crate::mention::paths(mention).iter().any(|path| {
            if path.contains(':') {
                return true;
            }
            let path = match path.strip_prefix("~/") {
                Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
                None => folder.join(path),
            };
            let mut paths = self.paths.borrow_mut();
            match paths.get(&path) {
                Some(is) => *is,
                None => {
                    let is = path.exists();
                    paths.insert(path, is);
                    is
                }
            }
        })
    }
}

/// The words that are spelled right.
struct Words {
    english: Dictionary,
    code: HashSet<&'static str>,
    /// Those that the person added, and the names in the project.
    own: HashSet<String>,
}

impl Words {
    fn read(folder: Option<&Path>, own: Option<&Path>) -> Option<Self> {
        let aff = include_str!("proof/en_US.aff");
        let dic = include_str!("proof/en_US.dic");
        let mut words = own::read(own);
        if let Some(folder) = folder {
            own::names(folder, &mut words);
        }
        Some(Self {
            english: Dictionary::new(aff, dic).ok()?,
            code: CODE.split_whitespace().collect(),
            own: words,
        })
    }

    fn has(&self, word: &str) -> bool {
        let word = bare(word);
        let lower = word.to_lowercase();
        self.code.contains(lower.as_str()) || self.own.contains(&lower) || self.english.check(word)
    }

    fn misspelled(&self, page: Page<'_>) -> Vec<Range<usize>> {
        let text = page.draft.text.as_str();
        let is_prose = |at: &Range<usize>| {
            let apart = |other: &Range<usize>| other.end <= at.start || at.end <= other.start;
            let mut codes = page.looks.iter().filter(|(_, look)| !look.is_prose());
            page.own.iter().all(apart) && codes.all(|(code, _)| apart(code))
        };
        let mut checked = 0;
        let mut found = Vec::new();
        for word in words(text).into_iter().filter(is_prose) {
            checked += 1;
            if !self.has(&text[word.clone()]) {
                found.push(word);
            }
        }
        match found.len() >= FOREIGN && found.len() * 3 > checked {
            true => Vec::new(),
            false => found,
        }
    }
}

/// `word` without the `'s` after it, and with the apostrophe that a keyboard has.
fn bare(word: &str) -> &str {
    let owner = word.strip_suffix("'s").or_else(|| word.strip_suffix("’s"));
    owner.unwrap_or(word)
}

/// The words of `text` that are plain English as far as they look: letters alone, with a
/// capital at most where a sentence begins.
fn words(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut begins = true;
    let mut at = 0;
    for piece in text.split_inclusive(char::is_whitespace) {
        let start = at;
        at += piece.len();
        let word = piece.trim_end();
        let around = |ch: char| ch.is_ascii_punctuation() && !"/\\@#$%&=<>`|^+".contains(ch);
        let inner = word.trim_start_matches(around);
        let start = start + word.len() - inner.len();
        let inner = inner.trim_end_matches(around);
        let first = begins;
        // A new line begins a sentence too, and so does the word after a mark of a list.
        let ends = word
            .trim_end_matches(['"', '\'', ')'])
            .ends_with(['.', '!', '?', ':']);
        begins = ends || piece.contains('\n') || (begins && inner.is_empty());
        let parts = || inner.split('-');
        // `feature-flag-name` is a name.
        if inner.is_empty() || parts().count() > 2 {
            continue;
        }
        let mut from = start;
        let mut plain = Vec::new();
        for part in parts() {
            let range = from..from + part.len();
            from = range.end + 1;
            let mut letters = part.chars();
            let capital = letters.next().is_some_and(char::is_uppercase);
            let is_word = |ch: char| ch.is_lowercase() || matches!(ch, '\'' | '’');
            if !letters.all(is_word) || !part.starts_with(char::is_alphabetic) {
                plain.clear();
                break;
            }
            if part.chars().count() > 2 && (!capital || first) {
                plain.push(range);
            }
        }
        found.append(&mut plain);
    }
    found
}

/// `marks`, in order and apart, with the line of each of `doubts` under them.
pub(crate) fn under(
    marks: Vec<(Range<usize>, Style)>,
    doubts: &[(Range<usize>, Doubt)],
) -> Vec<(Range<usize>, Style)> {
    if doubts.is_empty() {
        return marks;
    }
    let ends = |range: &Range<usize>| [range.start, range.end];
    let mut edges: Vec<usize> = marks.iter().flat_map(|(range, _)| ends(range)).collect();
    edges.extend(doubts.iter().flat_map(|(range, _)| ends(range)));
    edges.sort_unstable();
    edges.dedup();
    let pieces = edges.windows(2).filter_map(|edge| {
        let mark = marks.iter().find(|(range, _)| range.contains(&edge[0]));
        let doubt = doubts.iter().find(|(range, _)| range.contains(&edge[0]));
        let style = mark.map(|(_, style)| *style);
        let style = match doubt {
            Some((_, doubt)) => curl::tagged(style.unwrap_or_default(), *doubt),
            None => style?,
        };
        Some((edge[0]..edge[1], style))
    });
    pieces.collect()
}

#[cfg(test)]
mod tests;
