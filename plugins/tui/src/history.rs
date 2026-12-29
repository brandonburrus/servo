//! What was typed before.
//!
//! One file, one escaped entry per line, newest last. It is written whole on every
//! send rather than appended to: a prompt can be several lines long, so each entry
//! keeps its newlines as escapes and stays one line on disk. The rewrite is capped
//! in both prompts and bytes, so the file cannot grow without bound, and it goes
//! through a temporary file so a crash mid-write leaves the previous history rather
//! than half of this one.
//!
//! Two sessions share this file, so a send is a reload, merge, and write under an
//! exclusive lock on the file next to it. Without one, the second session to send
//! would write its own stale list over a prompt the first had already saved.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use servo_agent_sdk::{Error, Result};

/// How many prompts are kept. A session's worth of recall, not a diary.
const LIMIT: usize = 1000;

/// How many bytes of escaped history are kept. A single enormous paste must not
/// make every later send rewrite an unbounded file.
const BYTES: usize = 256 * 1024;

/// How long [`forget`] waits for another session, whose write is short.
const PATIENCE: Duration = Duration::from_secs(2);

/// The prompts typed before, and where they live.
#[derive(Debug)]
pub(crate) struct History {
    path: Option<PathBuf>,
    entries: Vec<String>,
    /// Where a walk through the history has reached, when one is under way.
    cursor: Option<usize>,
    /// Whether the prompt it is on was picked from a list, so that the draft is next to it.
    jumped: bool,
    /// What was being typed when the walk started, so walking back to it
    /// restores it rather than leaving the oldest prompt in the line.
    draft: String,
    /// The prompts this session typed that the file has not taken yet.
    ///
    /// Only these are merged on a write. A prompt this session loaded and the file
    /// no longer holds was evicted by another session's send, not typed here, and
    /// putting it back would land it after everything the other session has saved
    /// since — with a full history, that is all of it.
    unsaved: Vec<String>,
    /// The prompt the last send owed the file, so a later attempt writes the
    /// entry that was typed rather than whichever one is oldest among the owed.
    last_sent: Option<String>,
}

/// Where a walk through the history has got to, kept while the field is something else's.
#[derive(Debug, Default)]
pub(crate) struct Walk {
    recalled: Option<String>,
    draft: String,
}

impl History {
    /// The history in this process's servo home.
    pub(crate) fn load() -> Self {
        Self::at(home().map(|home| home.join("history")))
    }

    /// Where a file called `name` lies that every session has too, unless nothing is kept.
    pub(crate) fn beside(&self, name: &str) -> Option<PathBuf> {
        self.path.as_ref().map(|path| path.with_file_name(name))
    }

    /// The history at `path`, read if it is readable.
    ///
    /// A history that cannot be read is empty rather than fatal: recall is a
    /// convenience, and a surface that refuses to start because its history file is
    /// unreadable is a surface that cannot be used to fix the reason.
    pub(crate) fn at(path: Option<PathBuf>) -> Self {
        let entries = path
            .as_deref()
            .and_then(|path| read(path).ok())
            .unwrap_or_default();
        Self {
            path,
            entries,
            cursor: None,
            jumped: false,
            draft: String::new(),
            unsaved: Vec::new(),
            last_sent: None,
        }
    }

    /// Keep `entry`, and remember it for this session even if it cannot be stored. A walk
    /// under way stays on the prompt it had recalled: what is kept is not always what the
    /// person sent, and the draft they walked from is still theirs to walk back to.
    pub(crate) fn push(&mut self, entry: &str) -> Result<()> {
        let entry = entry.trim_end();
        if entry.is_empty() {
            return Ok(());
        }
        let selected = self.recalled().map(str::to_owned);
        remember(&mut self.entries, entry);
        remember(&mut self.unsaved, entry);
        self.last_sent = Some(entry.to_owned());
        self.reseat(selected.clone());
        let Some(path) = self.path.as_deref() else {
            // Nothing will ever be written, so nothing is owed to the file.
            self.unsaved.clear();
            return Ok(());
        };
        let merged = self.save(path, entry).map_err(|error| {
            Error::Other(format!(
                "the history in {} was not saved: {error}",
                path.display()
            ))
        })?;
        let Some(merged) = merged else {
            // Another session is writing its own history right now. Waiting for
            // it would stall the surface that is drawing this prompt, and the
            // lock is held for the length of one write, so this one is left owed:
            // `unsaved` is merged by the next send.
            return Ok(());
        };
        self.entries = merged;
        self.reseat(selected);
        // The file took everything this session had typed and has not been
        // written over since, so a later write owes it nothing.
        self.unsaved.clear();
        Ok(())
    }

    /// The history a replacement surface starts from: the file as it is now,
    /// and the prompts this session typed that the file has not taken.
    ///
    /// A switch replaces the app, so a prompt typed into the session being left
    /// is gone with it unless it is carried: the file never took it, and recall
    /// is the person's rather than the session's.
    pub(crate) fn carried(self) -> Self {
        let selected = self.recalled().map(str::to_owned);
        let mut next = Self::at(self.path);
        for entry in self.unsaved {
            remember(&mut next.entries, &entry);
            next.unsaved.push(entry);
        }
        next.last_sent = self.last_sent;
        next.draft = self.draft;
        next.reseat(selected);
        next
    }

    /// Write what this session holds, merged with what the file holds now.
    ///
    /// The read is the write's own: another session may have saved a prompt since
    /// this one loaded, and replacing the file with this session's list would drop
    /// it. The lock is what makes the read and the write one step, and it is taken
    /// without waiting: another session's write is short, so `None` says to keep
    /// this prompt owed rather than freeze the surface for it.
    fn save(&self, path: &Path, sent: &str) -> std::io::Result<Option<Vec<String>>> {
        let Some(_locked) = Lock::take(path)? else {
            return Ok(None);
        };
        // The file is the order the prompts were typed in, so it is kept whole and
        // this session only moves what it typed since the load. Putting this
        // session's whole list last instead would move a prompt another session
        // saved after this one loaded ahead of the ones typed since.
        //
        // What this session typed goes last in the order it was typed, and that
        // includes the prompt just sent and every prompt a locked write left owed:
        // each was typed again, so each is newer than anything the file holds, not
        // an entry the file already has in its old place. Keeping the file's copy
        // of an owed prompt would leave it recalling from where it was first typed
        // rather than from the send that actually reached the file.
        let mut entries = read(path)?;
        let mut typed: Vec<String> = self
            .unsaved
            .iter()
            .filter(|owed| owed.as_str() != sent)
            .cloned()
            .collect();
        typed.push(sent.to_owned());
        let fresh: HashSet<&str> = typed.iter().map(String::as_str).collect();
        entries.retain(|kept| !fresh.contains(kept.as_str()));
        entries.extend(typed);
        trim(&mut entries);
        write(path, &entries)?;
        Ok(Some(entries))
    }

    /// Store what an earlier send left owed, if the lock is free now.
    ///
    /// A send that found the file locked keeps its prompt in hand and never tries
    /// again, so a prompt typed into a session that then closed was recalled by
    /// nothing. This is only called where a wait costs nothing — every pass of the
    /// surface that finds it idle, and the surface shutting down — and it takes the
    /// lock without waiting, so a session that is still contending leaves the entry
    /// owed rather than stalling a frame.
    pub(crate) fn flush(&mut self) {
        if self.unsaved.is_empty() {
            return;
        }
        let Some(path) = self.path.as_deref() else {
            self.unsaved.clear();
            return;
        };
        let sent = self
            .last_sent
            .clone()
            .unwrap_or_else(|| self.unsaved.last().cloned().unwrap_or_default());
        // Still locked, or still unwritable, leaves the prompt owed for the next
        // flush rather than blocking this one.
        if let Ok(Some(merged)) = self.save(path, &sent) {
            let selected = self.recalled().map(str::to_owned);
            self.entries = merged;
            self.reseat(selected);
            self.unsaved.clear();
        }
    }

    /// Store `lines`, which will not be sent, as a send stores each. Answers how many of
    /// them the file has now.
    pub(crate) fn keep(&mut self, lines: &[String]) -> usize {
        for line in lines {
            self.push(line).ok();
        }
        // The last chance they get: no send comes after this one.
        self.flush();
        if self.path.is_none() || !self.unsaved.is_empty() {
            return 0;
        }
        let kept = |entry: &&String| lines.iter().any(|line| line.trim_end() == **entry);
        self.entries.iter().filter(kept).count()
    }

    /// Give up a walk, so the prompt it started from is not recalled again.
    ///
    /// The cursor is what arms a walk: left set, Up recalls from a prompt the line
    /// no longer starts at and Down puts back the draft that was just discarded.
    /// The draft is only read while a walk is armed, and the next one captures its
    /// own, so dropping the cursor is the whole of it.
    pub(crate) fn reset(&mut self) {
        self.cursor = None;
        self.jumped = false;
    }

    /// Take in what other sessions have saved since.
    pub(crate) fn reload(&mut self) {
        let Some(stored) = self.path.as_deref().and_then(|path| read(path).ok()) else {
            return;
        };
        let selected = self.recalled().map(str::to_owned);
        self.entries = stored;
        for entry in &self.unsaved {
            remember(&mut self.entries, entry);
        }
        self.reseat(selected);
    }

    /// Keep `draft` to come back to from the prompt that is about to be recalled.
    pub(crate) fn keep_draft(&mut self, draft: &str) {
        draft.clone_into(&mut self.draft);
    }

    /// Go straight to `prompt`. The one after it is the draft, and the one before it is the
    /// one that was typed before.
    pub(crate) fn jump_to(&mut self, prompt: &str) {
        self.cursor = self.entries.iter().rposition(|kept| kept == prompt);
        self.jumped = self.cursor.is_some();
    }

    /// Whether the prompt that is recalled was picked from a list.
    pub(crate) fn jumped(&self) -> bool {
        self.jumped
    }

    /// Put the walk back on the prompt it had recalled, after a merge reordered it.
    ///
    /// A merge moves what this session typed to the end, and can evict the oldest
    /// prompt in the file, so the index a walk is on says nothing about which
    /// prompt it recalls. The prompt does. One that is gone was among the oldest in
    /// the file, so the walk restarts at the oldest prompt still held, leaving the
    /// draft still ahead of it.
    fn reseat(&mut self, selected: Option<String>) {
        self.cursor = selected.and_then(|entry| {
            self.entries
                .iter()
                .rposition(|kept| *kept == entry)
                .or_else(|| (!self.entries.is_empty()).then_some(0))
        });
    }

    /// Go on with `walk`, and answer with the one that was under way.
    pub(crate) fn walk_on(&mut self, walk: Walk) -> Walk {
        let left = Walk {
            recalled: self.recalled().map(str::to_owned),
            draft: std::mem::replace(&mut self.draft, walk.draft),
        };
        self.reseat(walk.recalled);
        left
    }

    /// Whether a walk is under way: the line holds a recalled prompt and not the
    /// draft.
    pub(crate) fn walking(&self) -> bool {
        self.cursor.is_some()
    }

    /// The prompt a walk has reached, when one is under way.
    pub(crate) fn recalled(&self) -> Option<&str> {
        self.entries.get(self.cursor?).map(String::as_str)
    }

    /// The prompt before the one being typed, or `None` at the oldest.
    pub(crate) fn previous(&mut self, typing: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let at = match self.cursor {
            None => {
                self.draft = typing.to_owned();
                self.entries.len() - 1
            }
            Some(0) => return None,
            Some(at) => at - 1,
        };
        self.cursor = Some(at);
        self.jumped = false;
        self.entries.get(at).cloned()
    }

    /// The prompt after the one being typed, or the draft once past the newest.
    pub(crate) fn next(&mut self) -> Option<String> {
        let at = self.cursor?;
        if std::mem::take(&mut self.jumped) || at + 1 >= self.entries.len() {
            self.cursor = None;
            return Some(std::mem::take(&mut self.draft));
        }
        self.cursor = Some(at + 1);
        self.entries.get(at + 1).cloned()
    }

    /// Every prompt kept, oldest first.
    pub(crate) fn entries(&self) -> &[String] {
        &self.entries
    }
}

/// Take `prompts` out of the history in the servo home `home`, for a session that is
/// deleted. It waits a moment for another session that is writing there.
///
/// # Errors
///
/// The history cannot be read or written, or is being written all along.
pub fn forget(home: &Path, prompts: &[String]) -> std::io::Result<()> {
    let path = home.join("history");
    if prompts.is_empty() || !path.exists() {
        return Ok(());
    }
    let _locked = Lock::wait(&path)?;
    let mut entries = read(&path)?;
    let before = entries.len();
    entries.retain(|entry| !prompts.contains(entry));
    match entries.len() == before {
        true => Ok(()),
        false => write(&path, &entries),
    }
}

/// The prompts in the history of the servo home `home`, the newest last.
///
/// # Errors
///
/// The history cannot be read.
pub fn prompts(home: &Path) -> std::io::Result<Vec<String>> {
    read(&home.join("history"))
}

/// Add `prompt` to the history in the servo home `home`, for a surface that is not this one.
/// It waits a moment for a session that is writing there.
///
/// # Errors
///
/// The history cannot be read or written, or is being written all along.
pub fn add_prompt(home: &Path, prompt: &str) -> std::io::Result<()> {
    let prompt = prompt.trim_end();
    if prompt.is_empty() {
        return Ok(());
    }
    let path = home.join("history");
    let _locked = Lock::wait(&path)?;
    let mut entries = read(&path)?;
    remember(&mut entries, prompt);
    write(&path, &entries)
}

/// Append `entry`, keeping the list to its newest prompts within both caps.
fn remember(entries: &mut Vec<String>, entry: &str) {
    entries.retain(|kept| kept != entry);
    entries.push(entry.to_owned());
    trim(entries);
}

/// Keep the newest prompts within the count and byte caps.
///
/// The newest prompt is kept even when it alone passes the byte cap: the prompt
/// just sent has to be recallable. One that large can never fit beside the others,
/// so it is not counted against them and the next send drops it. Counting it would
/// have a single paste evict the whole history.
fn trim(entries: &mut Vec<String>) {
    let size = |entry: &str| escape(entry).len() + 1;
    let Some(newest) = entries.pop() else {
        return;
    };
    entries.retain(|entry| size(entry) <= BYTES);
    let mut total = size(&newest);
    if total > BYTES {
        total = 0;
    }
    let kept = entries
        .iter()
        .rev()
        .take(LIMIT - 1)
        .take_while(|entry| {
            total += size(entry);
            total <= BYTES
        })
        .count();
    entries.drain(..entries.len() - kept);
    entries.push(newest);
}

/// The prompts a history file holds, in the order it holds them.
///
/// A file that cannot be read is empty rather than fatal: recall is a convenience,
/// and a surface that refuses to start because its history is unreadable is a
/// surface that cannot be used to fix the reason.
/// What the file holds, or nothing when it holds nothing.
///
/// Only a missing file is empty: every other failure is returned, because a caller
/// that is about to write over the file would otherwise replace a history it could
/// not read with the handful of prompts it happens to have.
fn read(path: &Path) -> std::io::Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let mut entries: Vec<String> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(unescape)
                .collect();
            trim(&mut entries);
            Ok(entries)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// One prompt as one line: a newline in a prompt would otherwise end its entry.
fn escape(entry: &str) -> String {
    let mut line = String::with_capacity(entry.len());
    for character in entry.chars() {
        match character {
            '\\' => line.push_str("\\\\"),
            '\n' => line.push_str("\\n"),
            '\r' => line.push_str("\\r"),
            other => line.push(other),
        }
    }
    line
}

/// One line as the prompt it holds. An escape this format never wrote is kept as
/// it was, so a hand-edited line still reads as itself.
fn unescape(line: &str) -> String {
    let mut entry = String::with_capacity(line.len());
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            entry.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => entry.push('\n'),
            Some('r') => entry.push('\r'),
            Some('\\') => entry.push('\\'),
            Some(other) => {
                entry.push('\\');
                entry.push(other);
            }
            None => entry.push('\\'),
        }
    }
    entry
}

/// The lock that makes a reload, merge, and write one step.
///
/// Held on a file next to the history so a directory that is not writable for
/// anything else still cannot be written half way, and released when it drops.
struct Lock(#[allow(dead_code)] fs::File);

impl Lock {
    /// The exclusive lock, or `None` when another session holds it.
    ///
    /// Never waits: this runs on the thread that is drawing, so a wait here is a
    /// frozen surface for as long as another servo takes to write its history.
    fn take(path: &Path) -> std::io::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(error)) => Err(error),
        }
    }

    /// The exclusive lock, once whoever holds it has written.
    fn wait(path: &Path) -> std::io::Result<Self> {
        let give_up = Instant::now() + PATIENCE;
        loop {
            match Self::take(path)? {
                Some(locked) => return Ok(locked),
                None if Instant::now() < give_up => std::thread::sleep(Duration::from_millis(20)),
                None => return Err(std::io::ErrorKind::WouldBlock.into()),
            }
        }
    }
}

/// How many suffixed names a write tries before giving up.
///
/// Each attempt costs one `open`, so this only bounds a directory already full of
/// leftovers from killed writers; it is far above what one session writes.
const TEMP_ATTEMPTS: u32 = 100;

/// Write the history whole, through a temporary file next to it.
///
/// `create_new` makes choosing the temporary and creating it one step, so a name
/// that already exists is skipped rather than opened: a leftover from a killed
/// writer, or a link somebody put in the way, is never followed and truncated. The
/// rename is atomic, so a reader sees the old file or the new one, and the
/// temporary is removed on the way out of a failure so it is not left behind.
fn write(path: &Path, entries: &[String]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let stem = path.file_name().map_or_else(
        || "history".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let (temporary, mut file) = create_temporary(path, &stem)?;
    let written = (|| -> std::io::Result<()> {
        for entry in entries {
            writeln!(file, "{}", escape(entry))?;
        }
        file.flush()
    })();
    drop(file);
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
        return written;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// Create the first free temporary next to `path`, readable only by its owner.
fn create_temporary(path: &Path, stem: &str) -> std::io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    let mut taken = None;
    for attempt in 0..TEMP_ATTEMPTS {
        let name = if attempt == 0 {
            format!("{stem}.tmp{pid}")
        } else {
            format!("{stem}.tmp{pid}-{attempt}")
        };
        let temporary = path.with_file_name(name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Recall is private: what a person typed is not the next user's to
            // read. `mode` applies only when the file is created, which
            // `create_new` makes true for every handle that succeeds.
            options.mode(0o600);
        }
        match options.open(&temporary) {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => taken = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(taken.unwrap_or_else(|| std::io::Error::other("no free temporary name for the history")))
}

/// The directory servo keeps its own state in.
///
/// `SERVO_HOME` replaces it and an empty value counts as unset, which is the rule
/// the config files read, so a session's history and its config never disagree
/// about which home is in use.
pub(crate) fn home() -> Option<PathBuf> {
    let value = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    if let Some(home) = value("SERVO_HOME") {
        return Some(PathBuf::from(home));
    }
    value("HOME").map(|home| PathBuf::from(home).join(".servo"))
}

#[cfg(test)]
mod tests;
