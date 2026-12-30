//! The pages of a session, as files that the model reads with its own tools.
//!
//! They are in the folder of the plugin in the session, where no command can write, so what is
//! there is what the site sent.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::address::Address;
use super::page::Page;

/// How long a page is taken from its file when it is asked for again.
const FRESH: Duration = Duration::from_secs(15 * 60);
/// The most pages of a session. The oldest makes way for the next.
const PAGES: usize = 50;
const INDEX: &str = "index.json";
/// Two pages that are read at once must not get the same number, and each call has a store of
/// its own. One session is open in one process, and what is done under it takes no time.
static TURN: Mutex<()> = Mutex::new(());

/// The files of a session's pages.
#[derive(Debug)]
pub(crate) struct Store {
    folder: PathBuf,
}

/// A page that is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) page: Page,
    pub(crate) file: PathBuf,
    pub(crate) at: SystemTime,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    number: u64,
    /// The address that was asked for, and the one that answered.
    asked: String,
    from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    through: Option<String>,
    /// Seconds since 1970.
    at: u64,
}

impl Store {
    pub(crate) fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// The page at `address`, when it was read less than fifteen minutes before `now`.
    pub(crate) fn find(&self, address: &Address, now: SystemTime) -> Option<Kept> {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let entries = self.entries();
        let is_it =
            |entry: &&Entry| entry.asked == address.as_str() || entry.from == address.as_str();
        let entry = entries.iter().rev().find(is_it)?;
        let at = UNIX_EPOCH + Duration::from_secs(entry.at);
        // A clock that was set back says nothing about the age of a page.
        if now.duration_since(at).ok()? >= FRESH {
            return None;
        }
        let file = self.file(entry.number);
        Some(Kept {
            page: Page {
                from: Address::read(&entry.from).ok()?,
                title: entry.title.clone(),
                text: fs::read_to_string(&file).ok()?,
                through: entry.through.clone(),
            },
            file,
            at,
        })
    }

    /// Keep `page`, which came for `address` at `now`, and say in which file it is.
    pub(crate) fn keep(
        &self,
        address: &Address,
        page: &Page,
        now: SystemTime,
    ) -> io::Result<PathBuf> {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.folder)?;
        let mut entries = self.entries();
        let number = entries.last().map_or(1, |entry| entry.number + 1);
        let file = self.file(number);
        write(&file, &page.text)?;
        entries.push(Entry {
            number,
            asked: address.as_str().to_owned(),
            from: page.from.as_str().to_owned(),
            title: page.title.clone(),
            through: page.through.clone(),
            at: now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
        });
        let gone = entries.len().saturating_sub(PAGES);
        let gone: Vec<Entry> = entries.drain(..gone).collect();
        write(&self.folder.join(INDEX), &serde_json::to_string(&entries)?)?;
        for entry in gone {
            let _ = fs::remove_file(self.file(entry.number));
        }
        Ok(file)
    }

    fn file(&self, number: u64) -> PathBuf {
        self.folder.join(format!("{number}.md"))
    }

    fn entries(&self) -> Vec<Entry> {
        let text = fs::read_to_string(self.folder.join(INDEX)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }
}

/// Replace `path` with `text`, so that a reader has the old text or the new one.
fn write(path: &Path, text: &str) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(text.as_bytes())?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests;
