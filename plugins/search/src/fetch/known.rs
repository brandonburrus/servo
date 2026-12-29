//! The addresses that need no permission check: those the owner typed, and those a search
//! found. Neither was made up by the model or by a page, so neither can carry data away.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::{PoisonError, RwLock};

use super::address::Address;

/// The most addresses that are remembered.
const MOST: usize = 10_000;
/// Where they are kept, in the folder that the plugin has in the session: one on each line.
const FILE: &str = "known-addresses";

/// The addresses that are known in a session.
#[derive(Debug, Default)]
pub(crate) struct Known(RwLock<State>);

#[derive(Debug, Default)]
struct State {
    addresses: HashSet<Address>,
    /// Whether those from before the session was resumed are among them.
    is_read: bool,
}

impl Known {
    /// Remember each address in `text`, which the owner wrote.
    pub(crate) fn typed(&self, text: &str, folder: Option<&Path>) {
        self.add(addresses(text), folder);
    }

    /// Remember what a search found.
    pub(crate) fn found<'a>(&self, urls: impl IntoIterator<Item = &'a str>, folder: Option<&Path>) {
        let urls = urls.into_iter().filter_map(|url| Address::read(url).ok());
        self.add(urls, folder);
    }

    /// `folder` is where the session keeps them, so that a resumed one has them again.
    fn add(&self, addresses: impl IntoIterator<Item = Address>, folder: Option<&Path>) {
        let mut state = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(folder) = folder.filter(|_| !state.is_read) {
            state.is_read = true;
            let kept = fs::read_to_string(folder.join(FILE)).unwrap_or_default();
            let kept = kept.lines().filter_map(|line| Address::read(line).ok());
            state.addresses.extend(kept.take(MOST));
        }
        let mut fresh = String::new();
        for address in addresses {
            if state.addresses.len() < MOST && state.addresses.insert(address.clone()) {
                fresh.push_str(address.as_str());
                fresh.push('\n');
            }
        }
        if let Some(folder) = folder.filter(|_| !fresh.is_empty()) {
            // One that is not written is asked about after a resume, and nothing worse.
            let _ = append(folder, &fresh);
        }
    }

    pub(crate) fn has(&self, address: &Address) -> bool {
        let state = self.0.read().unwrap_or_else(PoisonError::into_inner);
        state.addresses.contains(address)
    }
}

fn append(folder: &Path, lines: &str) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(folder.join(FILE))?;
    file.write_all(lines.as_bytes())
}

/// The addresses that a person wrote in `text`, with or without `https://`.
fn addresses(text: &str) -> impl Iterator<Item = Address> + '_ {
    text.split(|c: char| c.is_whitespace() || "<>\"`|".contains(c))
        .map(|word| {
            // `[text](address)` and `(address)`.
            let inner = word.rsplit_once("](").map_or(word, |(_, address)| address);
            let inner = inner.trim_start_matches(['(', '[', '{', '\'', '*', '_']);
            let ended =
                inner.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*', ']', '}', '…']);
            let is_open = ended.matches('(').count() >= ended.matches(')').count();
            let closed = if is_open {
                ended
            } else {
                ended.trim_end_matches([')', '.', ','])
            };
            closed
        })
        .filter(|word| is_address(word))
        .filter_map(|word| Address::read(word).ok())
}

/// Whether a person who wrote `word` meant an address. Without a scheme it has to look like
/// one: `docs.rs/tokio` does, and `main.rs` in the middle of a sentence does no harm, because
/// nobody can put data in a name that the owner wrote.
fn is_address(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    lower.starts_with("https://")
        || lower.starts_with("http://")
        || (!word.contains("://")
            && !word.contains('@')
            && word
                .split('/')
                .next()
                .is_some_and(|host| host.contains('.') && !host.starts_with('.')))
}

#[cfg(test)]
mod tests;
