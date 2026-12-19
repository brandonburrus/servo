//! What was typed before.
//!
//! One file, one escaped entry per line, newest last. It is written whole on every
//! send rather than appended to: a prompt can be several lines long, so each entry
//! keeps its newlines as escapes and stays one line on disk. The rewrite is capped,
//! so the file cannot grow without bound, and it goes through a temporary file so a
//! crash mid-write leaves the previous history rather than half of this one.
//!
//! Two sessions share this file, so a send is a reload, merge, and write under an
//! exclusive lock on the file next to it. Without one, the second session to send
//! would write its own stale list over a prompt the first had already saved.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use servo_agent_sdk::{Error, Result};

/// How many prompts are kept. A session's worth of recall, not a diary.
const LIMIT: usize = 1000;

/// The prompts typed before, and where they live.
#[derive(Debug)]
pub(crate) struct History {
    path: Option<PathBuf>,
    entries: Vec<String>,
    /// Where a walk through the history has reached, when one is under way.
    cursor: Option<usize>,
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

impl History {
    /// The history in this process's servo home.
    pub(crate) fn load() -> Self {
        Self::at(home().map(|home| home.join("history")))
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
            draft: String::new(),
            unsaved: Vec::new(),
            last_sent: None,
        }
    }

    /// Keep `entry`, and remember it for this session even if it cannot be stored.
    pub(crate) fn push(&mut self, entry: &str) -> Result<()> {
        let entry = entry.trim_end();
        if entry.is_empty() {
            return Ok(());
        }
        remember(&mut self.entries, entry);
        remember(&mut self.unsaved, entry);
        self.last_sent = Some(entry.to_owned());
        self.cursor = None;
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
        let mut next = Self::at(self.path);
        for entry in self.unsaved {
            remember(&mut next.entries, &entry);
            next.unsaved.push(entry);
        }
        next.last_sent = self.last_sent;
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
        if entries.len() > LIMIT {
            let excess = entries.len() - LIMIT;
            entries.drain(..excess);
        }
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
            let selected = self.cursor.and_then(|at| self.entries.get(at).cloned());
            self.entries = merged;
            self.reseat(selected);
            self.unsaved.clear();
        }
    }

    /// Give up a walk, so the prompt it started from is not recalled again.
    ///
    /// The cursor is what arms a walk: left set, Up recalls from a prompt the line
    /// no longer starts at and Down puts back the draft that was just discarded.
    /// The draft is only read while a walk is armed, and the next one captures its
    /// own, so dropping the cursor is the whole of it.
    pub(crate) fn reset(&mut self) {
        self.cursor = None;
    }

    /// Put the walk back on the prompt it had recalled, after a merge reordered it.
    ///
    /// A merge moves what this session typed to the end, and can evict the oldest
    /// prompt in the file, so the index a walk is on says nothing about which
    /// prompt it recalls. The prompt does. One that is gone was the oldest thing
    /// in the file — the only thing a merge drops — so the walk restarts at the
    /// oldest prompt still held, leaving the draft still ahead of it.
    fn reseat(&mut self, selected: Option<String>) {
        self.cursor = selected.and_then(|entry| {
            self.entries
                .iter()
                .rposition(|kept| *kept == entry)
                .or_else(|| (!self.entries.is_empty()).then_some(0))
        });
    }

    /// Whether a walk is under way: the line holds a recalled prompt and not the
    /// draft.
    pub(crate) fn walking(&self) -> bool {
        self.cursor.is_some()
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
        self.entries.get(at).cloned()
    }

    /// The prompt after the one being typed, or the draft once past the newest.
    pub(crate) fn next(&mut self) -> Option<String> {
        let at = self.cursor?;
        if at + 1 >= self.entries.len() {
            self.cursor = None;
            return Some(std::mem::take(&mut self.draft));
        }
        self.cursor = Some(at + 1);
        self.entries.get(at + 1).cloned()
    }

    /// Every prompt kept, oldest first.
    #[cfg(test)]
    pub(crate) fn entries(&self) -> &[String] {
        &self.entries
    }
}

/// Append `entry`, keeping the list to its newest `LIMIT` distinct prompts.
fn remember(entries: &mut Vec<String>, entry: &str) {
    entries.retain(|kept| kept != entry);
    entries.push(entry.to_owned());
    if entries.len() > LIMIT {
        let excess = entries.len() - LIMIT;
        entries.drain(..excess);
    }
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
        Ok(text) => Ok(text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(unescape)
            .collect()),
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
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    /// A directory of its own for one test.
    ///
    /// The runner hands its worker threads out again, and a recycled process id
    /// can find a directory an earlier run left: a test that left a file behind
    /// would be read by whatever runs next. A count per process is what tells
    /// them apart, and a name it still finds is cleared before it is used.
    fn temporary() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "servo-agent-tui-history-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn a_walk_back_reaches_the_oldest_prompt_and_forward_returns_the_draft() {
        let mut history = History::at(None);
        history.push("one").unwrap();
        history.push("two").unwrap();
        assert_eq!(history.previous("half").as_deref(), Some("two"));
        assert_eq!(history.previous("half").as_deref(), Some("one"));
        assert_eq!(history.previous("half"), None);
        assert_eq!(history.next().as_deref(), Some("two"));
        assert_eq!(history.next().as_deref(), Some("half"));
        assert_eq!(history.next(), None);
    }

    /// A merge moves what this session typed to the end and can drop the oldest
    /// prompt in the file, so the index a walk is on stops meaning what it meant:
    /// the walk has to follow the prompt it had recalled, not the row it was on.
    #[test]
    fn a_flush_keeps_a_walk_on_the_prompt_it_had_recalled() {
        let path = temporary().join("history");
        write(&path, &["a".to_owned()]).unwrap();
        let mut history = History::at(Some(path.clone()));
        let elsewhere = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .unwrap();
        elsewhere.lock().unwrap();
        history.push("owed").unwrap();
        elsewhere.unlock().unwrap();
        // Another session saved a prompt since this one loaded the file.
        write(&path, &["a".to_owned(), "b".to_owned()]).unwrap();
        assert_eq!(history.previous("draft").as_deref(), Some("owed"));
        history.flush();
        assert_eq!(
            history.next().as_deref(),
            Some("draft"),
            "the prompt recalled is still the one below the draft"
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// A walk that is given up on is given up on whole: the draft it was started
    /// from is the text that just got thrown away, so putting it back is putting
    /// back what the user discarded.
    #[test]
    fn a_walk_that_is_given_up_forgets_the_prompt_it_started_from() {
        let mut history = History::at(None);
        history.push("one").unwrap();
        history.push("two").unwrap();
        assert_eq!(history.previous("half").as_deref(), Some("two"));
        history.reset();
        assert_eq!(history.next(), None, "there is no walk to move on");
        assert_eq!(history.previous("plain").as_deref(), Some("two"));
        assert_eq!(
            history.next().as_deref(),
            Some("plain"),
            "a new walk starts from the line typed into, not the one given up on"
        );
    }

    #[test]
    fn a_prompt_typed_twice_is_kept_once_and_at_the_end() {
        let mut history = History::at(None);
        history.push("build").unwrap();
        history.push("test").unwrap();
        history.push("build").unwrap();
        assert_eq!(history.entries(), ["test", "build"]);
    }

    /// Another session's history write is a few lines on disk; waiting for it on
    /// the drawing thread would freeze the surface for as long as it takes, so the
    /// prompt is kept owed and merged by the next send instead.
    #[test]
    fn a_history_file_another_session_is_writing_is_left_for_the_next_send() {
        let path = temporary().join("history");
        let mut history = History::at(Some(path.clone()));
        history.push("first").unwrap();
        let elsewhere = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .expect("the lock file opens");
        elsewhere.lock().expect("the other session takes the lock");
        history
            .push("second")
            .expect("a held lock is not a failure");
        assert_eq!(
            read(&path).expect("the history reads"),
            ["first"],
            "the held file is left as the other session has it"
        );
        elsewhere.unlock().expect("the other session lets go");
        history
            .push("third")
            .expect("the owed prompt is written now");
        assert_eq!(
            read(&path).expect("the history reads"),
            ["first", "second", "third"]
        );
    }

    /// A prompt re-sent while the lock was held was typed again, so it is newer
    /// than everything the file already holds. Leaving the file's copy where it
    /// was would have it recall from the send that never reached disk.
    #[test]
    fn a_prompt_re_sent_after_a_lock_waits_at_the_newest_position() {
        let path = temporary().join("history");
        write(&path, &["build".to_owned(), "test".to_owned()]).unwrap();
        let mut history = History::at(Some(path.clone()));
        let elsewhere = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .unwrap();
        elsewhere.lock().unwrap();
        history.push("build").unwrap();
        elsewhere.unlock().unwrap();
        history.push("deploy").unwrap();
        assert_eq!(
            read(&path).expect("the history reads"),
            ["test", "build", "deploy"]
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// A send that found the file locked and a session that then closed used to
    /// lose the prompt: nothing tried again. Going idle and shutting down both
    /// store what is owed, which is the last chance the session gets.
    #[test]
    fn a_flush_stores_what_a_locked_send_left_owed() {
        let path = temporary().join("history");
        fs::create_dir_all(path.parent().expect("a directory")).expect("the directory is made");
        let mut history = History::at(Some(path.clone()));
        let elsewhere = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .expect("the lock file opens");
        elsewhere.lock().expect("the other session takes the lock");
        history.push("owed").expect("a held lock is not a failure");
        history.flush();
        assert!(
            read(&path).expect("the history reads").is_empty(),
            "a flush that meets the lock leaves the prompt owed"
        );
        elsewhere.unlock().expect("the other session lets go");
        history.flush();
        assert_eq!(
            read(&path).expect("the history reads"),
            ["owed"],
            "the owed prompt is stored now"
        );
        history.flush();
        assert_eq!(
            read(&path).expect("the history reads"),
            ["owed"],
            "a flush with nothing owed writes nothing"
        );
    }

    /// A switch replaces the app, so a prompt typed into the session being left
    /// goes with it unless it is carried, even though the file never took it.
    #[test]
    fn a_switch_carries_the_prompts_the_file_has_not_taken() {
        let path = temporary().join("history");
        fs::create_dir_all(path.parent().expect("a directory")).expect("the directory is made");
        let mut history = History::at(Some(path.clone()));
        history.push("saved").unwrap();
        let elsewhere = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .expect("the lock file opens");
        elsewhere.lock().expect("the other session takes the lock");
        history.push("owed").expect("a held lock is not a failure");
        let mut carried = history.carried();
        assert_eq!(
            carried.entries(),
            ["saved", "owed"],
            "the replacement recalls what the file never took"
        );
        elsewhere.unlock().expect("the other session lets go");
        carried.flush();
        assert_eq!(
            read(&path).expect("the history reads"),
            ["saved", "owed"],
            "and it is still owed to the file"
        );
    }

    /// Recall is a convenience, so a history that cannot be read is empty — but a
    /// save must not treat what it could not read as nothing and write over it.
    #[test]
    fn a_history_that_cannot_be_read_is_not_written_over() {
        use std::io::Write as _;

        let path = temporary().join("history");
        fs::create_dir_all(path.parent().expect("a directory")).expect("the directory is made");
        let mut file = fs::File::create(&path).expect("the history is made");
        file.write_all(&[0xff, 0xfe, b'\n'])
            .expect("bytes are written");
        drop(file);
        let kept = fs::read(&path).expect("the history is read");
        let mut history = History::at(Some(path.clone()));
        let error = history
            .push("replacement")
            .expect_err("a history that cannot be read is not replaced");
        assert!(error.to_string().contains("was not saved"), "{error}");
        assert_eq!(
            fs::read(&path).expect("the history is read"),
            kept,
            "the unreadable history is left as it was"
        );
        fs::remove_dir_all(path.parent().expect("a directory")).ok();
    }

    /// The temporary is chosen with `create_new`, so a name already taken is
    /// skipped rather than opened: a link there would otherwise be followed and the
    /// file behind it truncated.
    #[cfg(unix)]
    #[test]
    fn a_write_never_follows_a_link_left_where_a_temporary_goes() {
        use std::os::unix::fs::symlink;

        let path = temporary().join("history");
        let dir = path.parent().expect("a directory").to_owned();
        fs::create_dir_all(&dir).expect("the directory is made");
        let sentinel = dir.join("sentinel");
        fs::write(&sentinel, "keep me").expect("the sentinel is written");
        let decoy = dir.join(format!("history.tmp{}", std::process::id()));
        symlink(&sentinel, &decoy).expect("the link is made where the temporary goes");
        write(&path, &["first".to_owned()]).expect("the history is written");
        assert_eq!(
            fs::read_to_string(&sentinel).expect("the sentinel is read"),
            "keep me",
            "the file behind the link is untouched"
        );
        assert_eq!(read(&path).expect("the history reads"), ["first"]);
        assert!(decoy.is_symlink(), "the link is left for its owner");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_prompt_typed_again_is_the_newest_one_in_the_file_too() {
        let path = temporary().join("history");
        let mut history = History::at(Some(path.clone()));
        history.push("build").unwrap();
        history.push("test").unwrap();
        history.push("build").unwrap();
        assert_eq!(history.entries(), ["test", "build"]);
        assert_eq!(
            History::at(Some(path)).entries(),
            ["test", "build"],
            "the file holds the same order, so the next session recalls it the same way"
        );
    }

    #[test]
    fn what_is_stored_is_readable_by_the_next_session_and_private() {
        let path = temporary().join("history");
        let mut history = History::at(Some(path.clone()));
        history.push("first").unwrap();
        history.push("second").unwrap();
        assert_eq!(
            History::at(Some(path.clone())).entries(),
            ["first", "second"]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "history is private");
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_prompt_of_several_lines_comes_back_whole() {
        let path = temporary().join("history");
        let mut history = History::at(Some(path.clone()));
        history.push("first\n\nsecond\\n stays").unwrap();
        history.push("plain").unwrap();
        assert_eq!(
            History::at(Some(path.clone())).entries(),
            ["first\n\nsecond\\n stays", "plain"]
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// Two sessions open at once: each loads the file before either sends, then
    /// each sends. The second to send must not write its stale list over the first
    /// session's prompt.
    #[test]
    fn a_prompt_saved_by_another_session_is_kept() {
        let path = temporary().join("history");
        let mut first = History::at(Some(path.clone()));
        let mut second = History::at(Some(path.clone()));
        first.push("from the first").unwrap();
        second.push("from the second").unwrap();
        assert_eq!(
            History::at(Some(path.clone())).entries(),
            ["from the first", "from the second"]
        );
        assert_eq!(second.entries(), ["from the first", "from the second"]);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// A session merges what it typed into the file's own order, so a prompt
    /// another session saved in the meantime stays where it was typed.
    #[test]
    fn a_merge_keeps_the_order_the_prompts_were_typed_in() {
        let path = temporary().join("history");
        let mut first = History::at(Some(path.clone()));
        let mut second = History::at(Some(path.clone()));
        first.push("a").unwrap();
        second.push("b").unwrap();
        first.push("c").unwrap();
        assert_eq!(
            History::at(Some(path.clone())).entries(),
            ["a", "b", "c"],
            "the prompt the other session saved is not moved ahead of what was typed after it"
        );
        assert_eq!(
            first.entries(),
            ["a", "b", "c"],
            "the session that saved last reads the same order the file has"
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// A second session that loaded a full history and then watched all of it be
    /// evicted must not put it back: those prompts would land after everything the
    /// first session saved and push all of that off the end of the file.
    #[test]
    fn a_full_history_holds_what_the_last_session_saved_not_what_it_evicted() {
        let path = temporary().join("history");
        let evicted: Vec<String> = (0..LIMIT).map(|index| format!("old {index}")).collect();
        write(&path, &evicted).unwrap();
        let mut second = History::at(Some(path.clone()));
        let saved: Vec<String> = (0..LIMIT).map(|index| format!("new {index}")).collect();
        write(&path, &saved).unwrap();
        second.push("from the second").unwrap();
        let stored = History::at(Some(path.clone()));
        assert_eq!(stored.entries().len(), LIMIT);
        assert_eq!(
            stored.entries()[0],
            "new 1",
            "the file keeps the first session's prompts, less the one the cap drops"
        );
        assert_eq!(stored.entries().last().unwrap(), "from the second");
        assert!(
            !stored
                .entries()
                .iter()
                .any(|entry| entry.starts_with("old ")),
            "a prompt evicted before this session sent anything is not one it typed"
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn only_the_newest_prompts_are_kept() {
        let path = temporary().join("history");
        let mut history = History::at(Some(path.clone()));
        for index in 0..LIMIT + 5 {
            history.push(&format!("prompt {index}")).unwrap();
        }
        let stored = History::at(Some(path.clone()));
        assert_eq!(stored.entries().len(), LIMIT);
        assert_eq!(stored.entries()[0], "prompt 5");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
