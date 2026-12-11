//! What was typed before.
//!
//! One file, one entry per line, newest last. It is written whole on every send
//! rather than appended to: a prompt can be several lines long, and a format that
//! has to escape them is a format that can be half-written. The rewrite is capped,
//! so the file cannot grow without bound, and it goes through a temporary file so a
//! crash mid-write leaves the previous history rather than half of this one.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use servo_plugin_api::{Error, Result};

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
            .and_then(|path| fs::read_to_string(path).ok())
            .map(|text| {
                text.lines()
                    .filter(|line| !line.trim().is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            path,
            entries,
            cursor: None,
            draft: String::new(),
        }
    }

    /// Keep `entry`, and remember it for this session even if it cannot be stored.
    pub(crate) fn push(&mut self, entry: &str) -> Result<()> {
        let entry = entry.trim_end();
        if entry.is_empty() {
            return Ok(());
        }
        self.entries.retain(|kept| kept != entry);
        self.entries.push(entry.to_owned());
        if self.entries.len() > LIMIT {
            let excess = self.entries.len() - LIMIT;
            self.entries.drain(..excess);
        }
        self.cursor = None;
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        write(path, &self.entries).map_err(|error| {
            Error::Other(format!(
                "the history in {} was not saved: {error}",
                path.display()
            ))
        })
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

/// Write the history whole, through a temporary file next to it.
fn write(path: &Path, entries: &[String]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("tmp{}", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Recall is private: what a person typed is not the next user's to read.
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    for entry in entries {
        writeln!(file, "{entry}")?;
    }
    file.flush()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// The directory servo keeps its own state in.
///
/// `SERVO_HOME` replaces it and an empty value counts as unset, which is the rule
/// the config files read, so a session's history and its config never disagree
/// about which home is in use.
fn home() -> Option<PathBuf> {
    let value = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    if let Some(home) = value("SERVO_HOME") {
        return Some(PathBuf::from(home));
    }
    value("HOME").map(|home| PathBuf::from(home).join(".servo"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary() -> PathBuf {
        let name = format!(
            "servo-tui-history-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        std::env::temp_dir().join(name)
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

    #[test]
    fn a_prompt_typed_twice_is_kept_once_and_at_the_end() {
        let mut history = History::at(None);
        history.push("build").unwrap();
        history.push("test").unwrap();
        history.push("build").unwrap();
        assert_eq!(history.entries(), ["test", "build"]);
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
