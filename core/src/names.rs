//! The names a person typed in a message, read for the model.
//!
//! What sends a message says where in its text the person typed a name
//! ([`Input::expand`](servo_agent_plugin_sdk::Input::expand)): `@` and the path of a file, `#`
//! and a number, or `/` and a skill. The session reads those when the turn that carries the message
//! starts, and the text that is recorded is the message as typed with each file it named
//! after it, or what its skills have for the model with the message as their arguments,
//! so everything downstream (the log, the redaction pass, the title, a resume) sees one
//! ordinary message. Nothing here looks for a name: a message that a program wrote, and
//! text that was pasted, name nothing whatever they hold, and nothing a model writes is
//! read.
//!
//! After an `@` a name can also be one that a plugin [reads](servo_agent_plugin_sdk::NameSource),
//! such as an agent. What it stands for goes where a file's text does. A `#` and a
//! number are always a plugin's, such as an issue, and what they stand for goes after the
//! files. With no plugin that knows them they are only words.
//!
//! A file that cannot be read does not stop the message. It is sent as the words it was,
//! and the reason is told beside it. A skill that cannot be loaded does stop it: the
//! message asks for what the skill says, and would ask for something else without it.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::{
    Completions, Error, Excerpt, NameNote, NameSign, Reference, Result, SessionId,
    SlashCommandEntry, Warning, mention_block, reference_block,
};

mod excerpts;
pub(crate) mod files;
pub(crate) mod index;
mod skills;
mod sources;

use files::Refused;
use index::Workspace;
use skills::Skills;
use sources::{Referred, Sources};

/// The most all the files of one message may be, in bytes, so that one naming many
/// files cannot add up to what no single file is allowed to.
const MESSAGE_LIMIT: usize = 1024 * 1024;

/// The most the blocks of everything a message names with `#` may be, in bytes as they are
/// sent.
const REFERENCES_LIMIT: usize = 64 * 1024;

/// The characters that end a sentence or close a bracket, which are not part of a
/// path unless the path really ends in one.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"'];

/// Where the files a message names are read from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Folder {
    /// Where relative paths begin, and what a path must stay inside once links are
    /// followed: a link in the workspace that points out of it names nothing.
    pub(crate) root: PathBuf,
    /// What the session's sandbox keeps from commands. A person's `@` does not get
    /// around it either.
    pub(crate) protected: Vec<PathBuf>,
}

impl Folder {
    /// Its root and what is protected, with links followed. No root when it is gone.
    fn resolved(&self) -> (Option<PathBuf>, Vec<PathBuf>) {
        let protected = self.protected.iter();
        let protected = protected.map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()));
        (self.root.canonicalize().ok(), protected.collect())
    }
}

/// Where the names in the first message of a session are read, when it was typed in the
/// session this one takes the place of: a session can move to a worktree of its own for
/// its first message, and the person who typed that saw the files of the checkout.
#[derive(Clone, Debug)]
pub struct FirstNames {
    /// That session.
    pub session: SessionId,
    /// The directory it works in.
    pub folder: PathBuf,
    /// What its sandbox keeps from commands.
    pub protected: Vec<PathBuf>,
    /// Its slash commands, of which some are skills.
    pub commands: Vec<Arc<SlashCommandEntry>>,
}

/// Where the names of a message are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Elsewhere {
    pub(crate) folder: Folder,
    pub(crate) skills: Skills,
}

/// What a message names, and where that is read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Names {
    pub(crate) expand: Vec<Range<usize>>,
    /// The lines of files that go with it.
    pub(crate) excerpts: Vec<Excerpt>,
    /// `None` for where the session works.
    pub(crate) elsewhere: Option<Elsewhere>,
}

/// Where a session looks up the names in its messages, shared by the task that runs its
/// turns and the handles that take messages for it.
#[derive(Clone, Default)]
pub(crate) struct Lookup {
    /// Empty until the host installs some.
    pub(crate) skills: Skills,
    /// Where the session works.
    folder: Arc<Mutex<Folder>>,
    /// The session this one took the place of, and where what was typed in it is read.
    first: Arc<Mutex<Option<(SessionId, Elsewhere)>>>,
    /// What is in `folder`, once somebody asks.
    files: Workspace,
    /// What a name can be besides a file. They are the same wherever it was typed.
    pub(crate) sources: Sources,
}

impl Lookup {
    /// The lookup of a session that works in `folder`.
    pub(crate) fn of(folder: Folder) -> Self {
        Self {
            folder: Arc::new(Mutex::new(folder)),
            ..Self::default()
        }
    }

    /// The session's sandbox protects `protected` from here on.
    pub(crate) fn protect(&self, protected: Vec<PathBuf>) {
        self.folder().protected = protected;
    }

    /// Where the names of a message are read that was typed where the session works.
    pub(crate) fn here(&self) -> Elsewhere {
        Elsewhere {
            folder: self.folder().clone(),
            skills: self.skills.clone(),
        }
    }

    /// The files, and what plugins have besides files, that finish `typed`.
    pub(crate) async fn complete(&self, typed: &str) -> Completions {
        let folder = self.folder().clone();
        let files = self.files.complete(&folder, typed);
        self.sources.complete(typed, files).await
    }

    pub(crate) fn set_first(&self, first: FirstNames) {
        let elsewhere = Elsewhere {
            folder: Folder {
                root: first.folder,
                protected: first.protected,
            },
            skills: self.skills.among(first.commands),
        };
        *self.first() = Some((first.session, elsewhere));
    }

    /// Refuse a message that says `text`, and was typed `elsewhere` if not where the
    /// session works, unless each range of `expand` holds a name in it.
    pub(crate) fn check(
        &self,
        text: &str,
        expand: &[Range<usize>],
        elsewhere: Option<&Elsewhere>,
    ) -> Result<()> {
        check(
            text,
            expand,
            elsewhere.map_or(&self.skills, |it| &it.skills),
        )
    }

    /// Refuse `excerpts` that a message may not carry. This waits for the disk.
    pub(crate) async fn check_excerpts(
        &self,
        excerpts: &[Excerpt],
        elsewhere: Option<&Elsewhere>,
    ) -> Result<()> {
        if excerpts.is_empty() {
            return Ok(());
        }
        let folder = elsewhere.map_or_else(|| self.folder().clone(), |it| it.folder.clone());
        let excerpts = excerpts.to_vec();
        crate::session::blocking(move || excerpts::check(&excerpts, &folder)).await
    }

    /// The session is sent something now by whoever moved it, and what they send after it
    /// was typed where the session works. Answers with where this was typed, if that is
    /// elsewhere.
    pub(crate) fn sent(&self) -> Option<Elsewhere> {
        self.first().take().map(|(_, elsewhere)| elsewhere)
    }

    /// Where a message was typed that was [`sent`](Self::sent) before anything else.
    pub(crate) fn typed_before(&self) -> Option<Elsewhere> {
        self.first()
            .as_ref()
            .map(|(_, elsewhere)| elsewhere.clone())
    }

    /// Where what was typed in `session` is read, if this one took its place.
    pub(crate) fn typed_in(&self, session: &SessionId) -> Option<Elsewhere> {
        let first = self.first();
        let (_, elsewhere) = first.as_ref().filter(|(before, _)| before == session)?;
        Some(elsewhere.clone())
    }

    fn folder(&self) -> MutexGuard<'_, Folder> {
        self.folder.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn first(&self) -> MutexGuard<'_, Option<(SessionId, Elsewhere)>> {
        self.first.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A message with what its names hold.
#[derive(Debug)]
pub(crate) struct Read {
    pub(crate) text: String,
    /// What to say of the names that were sent as the words they are.
    pub(crate) warning: Option<Warning>,
    /// What the model is told about the names beside the message.
    pub(crate) notes: Vec<NameNote>,
    /// What it has to know of the blocks that the message has now.
    pub(crate) manuals: Vec<String>,
}

impl Read {
    /// A message that names nothing.
    pub(crate) fn unnamed(text: String) -> Self {
        Self {
            text,
            warning: None,
            notes: Vec::new(),
            manuals: Vec::new(),
        }
    }

    pub(crate) fn with_notes(self, notes: Vec<NameNote>) -> Self {
        Self { notes, ..self }
    }
}

/// The skill a name calls for, if it is `/` and a word.
fn skill(written: &str) -> Option<&str> {
    let word = written.strip_prefix('/')?;
    (!word.is_empty() && !word.contains(char::is_whitespace)).then_some(word)
}

/// The skills `expand` names in `text`, in the order they come in it.
pub(crate) fn skills<'a>(text: &'a str, expand: &[Range<usize>]) -> Vec<&'a str> {
    let written = expand.iter().filter_map(|range| text.get(range.clone()));
    written.filter_map(skill).collect()
}

/// A name as it was typed after an `@`, a `#`, or an `&`, with what it may mean, most likely first:
/// as written, and for a path with the punctuation a sentence puts after a word taken off it.
struct Name<'a> {
    sign: NameSign,
    written: &'a str,
    paths: Vec<&'a str>,
    quoted: bool,
}

impl<'a> Name<'a> {
    /// The name `range` holds in `text`, if it is in it and holds one.
    fn at(text: &'a str, range: &Range<usize>) -> Option<Self> {
        let written = text.get(range.clone())?;
        if let Some(number) = written.strip_prefix('#') {
            let goes_on = |ch: char| ch.is_alphanumeric() || ch == '_';
            let whole = !text[range.end..].starts_with(goes_on);
            NameSign::number(written).filter(|_| whole)?;
            return Some(Self {
                sign: NameSign::Hash,
                written,
                paths: vec![number],
                quoted: false,
            });
        }
        if written.starts_with('&') {
            // What follows the range says whether an ID ends there.
            let whole = NameSign::session(&text[range.start..]) == Some(written.len());
            let name = written.strip_prefix('&').filter(|_| whole)?;
            let title = name.strip_prefix('"').and_then(|it| it.strip_suffix('"'));
            return Some(Self {
                sign: NameSign::And,
                written,
                paths: vec![title.unwrap_or(name)],
                quoted: title.is_some(),
            });
        }
        let path = written.strip_prefix('@')?;
        // A quoted path holds whitespace, up to the quote that closes it.
        if let Some(quoted) = path
            .strip_prefix('"')
            .and_then(|path| path.strip_suffix('"'))
            && !quoted.contains(['"', '\n'])
        {
            let paths = vec![quoted];
            return Some(Self {
                sign: NameSign::At,
                written,
                paths,
                quoted: true,
            });
        }
        if path.is_empty() || path.contains(char::is_whitespace) {
            return None;
        }
        let mut paths = vec![path];
        let stripped = path.trim_end_matches(TRAILING);
        if stripped.len() < path.len() && !stripped.is_empty() {
            paths.push(stripped);
        }
        Some(Self {
            sign: NameSign::At,
            written,
            paths,
            quoted: false,
        })
    }
}

/// Whether `range` holds a name in `text`, of a file, a number, or a skill.
fn holds_name(text: &str, range: &Range<usize>) -> bool {
    Name::at(text, range).is_some() || text.get(range.clone()).and_then(skill).is_some()
}

/// Refuse `expand` unless each of its ranges holds a name in `text`, in the order they
/// come in it, and each skill it names is one of `known`. What sent it may be another
/// process, so nothing about it is taken for granted.
fn check(text: &str, expand: &[Range<usize>], known: &Skills) -> Result<()> {
    let mut end = 0;
    for range in expand {
        if !holds_name(text, range) {
            return Err(Error::Invalid(format!(
                "bytes {} to {} of the message hold no name to read",
                range.start, range.end
            )));
        }
        if range.start < end {
            return Err(Error::Invalid(format!(
                "two names in the message overlap at byte {}",
                range.start
            )));
        }
        end = range.end;
    }
    match skills(text, expand)
        .into_iter()
        .find(|name| known.find(name).is_none())
    {
        Some(name) => Err(Error::Invalid(format!("there is no /{name} skill"))),
        None => Ok(()),
    }
}

/// Those of `expand` that hold a name, for a text that was read from a log.
pub(crate) fn held(text: &str, expand: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let mut end = 0;
    let names = expand.into_iter().filter(|range| {
        let kept = range.start >= end && holds_name(text, range);
        if kept {
            end = range.end;
        }
        kept
    });
    names.collect()
}

/// Where the names `expand` has in `text` are in `changed`, which is `text` with its
/// secrets taken out. One that is no longer there is left out.
pub(crate) fn moved(text: &str, changed: &str, expand: &[Range<usize>]) -> Vec<Range<usize>> {
    if text == changed {
        return expand.to_vec();
    }
    let mut from = 0;
    let found = expand.iter().filter_map(|range| {
        let name = &text[range.clone()];
        let at = changed[from..]
            .match_indices(name)
            .map(|(at, _)| from + at)
            // The same letters in the middle of a word are something else's.
            .find(|at| {
                let before = changed[..*at].chars().next_back();
                before.is_none_or(char::is_whitespace)
                    && holds_name(changed, &(*at..*at + name.len()))
            })?;
        from = at + name.len();
        Some(at..from)
    });
    found.collect()
}

/// `text` with what `skills` have for the model before it, the files `expand` names after
/// it, with the lines of `excerpts` ahead of them, then what its numbers stand for, and what to say about the ones that cannot be read. Those in `referred` were read
/// already, each in its place in `expand`. This waits for the disk.
pub(crate) fn read(
    text: String,
    skills: &[String],
    expand: &[Range<usize>],
    excerpts: &[Excerpt],
    mut referred: Vec<Option<Referred>>,
    folder: &Folder,
) -> Read {
    let (root, protected) = folder.resolved();
    let mut blocks = excerpts::blocks(excerpts, root.as_deref(), &protected);
    // After the files, wherever they are named.
    let mut references = String::new();
    let mut full = false;
    let mut read: Vec<PathBuf> = Vec::new();
    let mut unread = Unread::default();
    // They are checked to fit when the message comes, so the files have what is left.
    let mut total: usize = excerpts.iter().map(|excerpt| excerpt.text.len()).sum();
    let mut named: Vec<Reference> = Vec::new();
    referred.resize_with(expand.len(), || None);
    for (range, referred) in expand.iter().zip(referred) {
        let Some(name) = Name::at(&text, range) else {
            continue;
        };
        // The model is told of it in a note.
        if name.sign == NameSign::And {
            continue;
        }
        if name.sign == NameSign::Hash {
            match referred {
                None | Some(Ok(None)) => {}
                Some(Ok(Some(reference))) if named.contains(&reference) => {}
                Some(Ok(Some(reference))) => {
                    let block = reference_block(&reference);
                    full |= references.len() + block.len() > REFERENCES_LIMIT;
                    if full {
                        let limit = REFERENCES_LIMIT / 1024;
                        let why =
                            format!("the references the line names are already over {limit} KiB");
                        unread.say(&name, &why, FEWER);
                    } else {
                        references.push_str(&block);
                        named.push(reference);
                    }
                }
                Some(Err(why)) => {
                    let hint = match why == sources::TOO_MANY {
                        true => FEWER,
                        false => UNREFERRED,
                    };
                    unread.say(&name, &why, hint);
                }
            }
            continue;
        }
        match referred {
            None => {}
            Some(Ok(None)) => continue,
            Some(Ok(Some(reference))) => {
                let bytes = reference.body.as_ref().map_or(0, String::len);
                if named.contains(&reference) {
                } else if total + bytes > MESSAGE_LIMIT {
                    unread.push(&name, &Refused::Over);
                } else {
                    total += bytes;
                    blocks.push_str(&reference_block(&reference));
                    named.push(reference);
                }
                continue;
            }
            Some(Err(why)) => {
                unread.say(
                    &name,
                    &why,
                    "put it right, or take the name out, and send it again",
                );
                continue;
            }
        }
        match file(&name, root.as_deref(), &protected) {
            Ok((canonical, _, _)) if read.contains(&canonical) => {}
            Ok((_, _, body)) if total + body.len() > MESSAGE_LIMIT => {
                unread.push(&name, &Refused::Over);
            }
            Ok((canonical, label, body)) => {
                total += body.len();
                blocks.push_str(&mention_block(&label, &body));
                read.push(canonical);
            }
            Err(why) => unread.push(&name, &why),
        }
    }
    let mut text = match skills {
        [] => text,
        skills => format!("{}\n\nARGUMENTS: {}", skills.join("\n\n"), text.trim()),
    };
    text.push_str(&blocks);
    text.push_str(&references);
    let mut manuals: Vec<String> = named.into_iter().filter_map(|it| it.manual).collect();
    manuals.dedup();
    Read {
        text,
        warning: unread.warning(),
        notes: Vec::new(),
        manuals,
    }
}

/// The file `name` means: its canonical path, how the transcript names it, and what it
/// holds.
fn file(
    name: &Name<'_>,
    root: Option<&Path>,
    protected: &[PathBuf],
) -> Result<(PathBuf, String, String), Refused> {
    let mut refused = Refused::Missing;
    let Some(root) = root else {
        return Err(refused);
    };
    for path in &name.paths {
        match files::open(root, path, protected) {
            Ok(file) => return Ok(file),
            // The spelling with its punctuation is tried first, and what it
            // found out is the better answer to give if the next fails too
            // only when it got further than not finding anything.
            Err(why) if refused == Refused::Missing => refused = why,
            Err(_) => {}
        }
    }
    Err(refused)
}

/// What to do about a number that nobody could look up.
const UNREFERRED: &str =
    "check the number, and your sign-in with gh auth status, then send it again";

/// What to do about a number that a message has no room for.
const FEWER: &str = "name it in another message";

/// What to say about the names of one message that could not be read.
#[derive(Default)]
struct Unread {
    said: Vec<String>,
    hints: Vec<&'static str>,
}

impl Unread {
    fn push(&mut self, name: &Name<'_>, why: &Refused) {
        self.say(name, &why.said(), why.hint());
    }

    fn say(&mut self, name: &Name<'_>, why: &str, hint: &'static str) {
        let said = format!("{} was sent as typed: {why}", name.written);
        if !self.said.contains(&said) {
            self.said.push(said);
        }
        if !self.hints.contains(&hint) {
            self.hints.push(hint);
        }
    }

    fn warning(self) -> Option<Warning> {
        let said = !self.said.is_empty();
        said.then(|| Warning::new(self.said.join("; "), self.hints.join("; ")))
    }
}

#[cfg(test)]
mod tests;
