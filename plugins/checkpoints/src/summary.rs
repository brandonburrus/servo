//! What an undo says: to the person who ran it, and to the model that was not
//! watching.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::shadow::Undone;

/// How many paths a list names before it counts the rest. A restore can touch
/// thousands of files, and a list of them is not a report.
const LISTED: usize = 20;

/// A path or label made safe to print inside backticks and inside a message the
/// model reads: one line, no control characters, no backtick to end the span early.
///
/// File names are attacker-influenced text that this puts in front of a person and a
/// model, so nothing in one may start a new line of the message or close the quote.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '`' => '\'',
            c if c.is_control() => '?',
            c => c,
        })
        .collect()
}

/// Up to [`LISTED`] paths, then how many more there were.
pub(crate) fn list(paths: &[String]) -> String {
    named(paths, clean)
}

/// The same, each in quotes that nothing in it can end.
fn quoted(paths: &[String]) -> String {
    named(paths, |path| format!("{path:?}"))
}

fn named(paths: &[String], name: impl Fn(&str) -> String) -> String {
    let shown = paths.iter().take(LISTED).map(|path| name(path));
    let shown = shown.collect::<Vec<_>>().join(", ");
    match paths.len().saturating_sub(LISTED) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// Whether the undo changed any file.
pub(crate) fn changed_anything(undone: &Undone) -> bool {
    !(undone.changed_back.is_empty() && undone.recreated.is_empty() && undone.removed.is_empty())
}

/// What the person is told when an undo is done.
pub(crate) fn report(label: &str, undone: &Undone) -> String {
    let label = clean(label);
    let too_large = match undone.too_large.is_empty() {
        true => String::new(),
        false => format!(
            "\n\nLeft as they are, because they are too large for a checkpoint ({}): {}",
            undone.too_large.len(),
            list(&undone.too_large)
        ),
    };
    if !changed_anything(undone) {
        return match too_large.is_empty() {
            true => format!(
                "The workspace already matched what it was before \"{label}\"; nothing was \
                 changed."
            ),
            false => format!("Nothing was changed.{too_large}"),
        };
    }
    let mut text = format!("Restored the workspace to before \"{label}\".\n");
    for (name, paths) in [
        ("Changed back", &undone.changed_back),
        ("Re-created", &undone.recreated),
        ("Removed", &undone.removed),
    ] {
        if !paths.is_empty() {
            text.push_str(&format!("\n- {name} ({}): {}", paths.len(), list(paths)));
        }
    }
    if !undone.outside.is_empty() {
        text.push_str(&format!(
            "\n\nChanges made since the last checkpoint were saved first ({}), so /undo can bring them back.",
            list(&undone.outside)
        ));
    }
    text.push_str(&too_large);
    text
}

/// What the model is told with its next message, in the one line it can act on.
///
/// The model's view of the files is whatever it last read or wrote, and an undo
/// moves the disk out from under it without a tool call to show for it. It reads this as
/// Servo's own words, so the label, which can come from an issue, and the names, which a
/// command could have chosen, are quoted: nothing in one ends its quote.
pub(crate) fn note(label: &str, undone: &Undone) -> String {
    let mut text = format!(
        "The user ran /undo, and the workspace files were put back to how they were before {label:?}.",
    );
    for (name, paths) in [
        ("Changed back", &undone.changed_back),
        ("Re-created", &undone.recreated),
        ("Removed", &undone.removed),
    ] {
        if !paths.is_empty() {
            text.push_str(&format!(" {name}: {}.", quoted(paths)));
        }
    }
    if !undone.too_large.is_empty() {
        text.push_str(&format!(
            " Left as they are, because they are too large to restore: {}.",
            quoted(&undone.too_large)
        ));
    }
    text.push_str(" Anything you read or wrote earlier may no longer be on disk as you remember it; read a file again before relying on it.");
    text
}

/// What the model has not been told yet, by session: an undo leaves it, and the
/// next user message of that session carries it.
///
/// It is held in memory and not in a file under the session directory. The model
/// trusts it as Servo's, so anything that could
/// write it from a command the model ran, which under an executor that does not
/// confine writes includes a file here, would let output the model merely read put
/// words in Servo's mouth. An undo and the message after it are in one
/// process, so nothing needs to survive one. The price is that a note is lost if
/// the session ends before the next message.
///
/// The slash command and the hooks are registered by separate builds of the plugin
/// (the frontend's commands and the session's hooks come from different plugin
/// sets), so what they share has to be the process: one table, keyed by the
/// session's plugin state directory, which both name the same way.
#[derive(Debug, Default)]
pub(crate) struct Notes(Mutex<BTreeMap<PathBuf, Vec<String>>>);

impl Notes {
    /// The table every build of the plugin in this process shares.
    pub(crate) fn shared() -> &'static Notes {
        static NOTES: OnceLock<Notes> = OnceLock::new();
        NOTES.get_or_init(Notes::default)
    }

    /// Leave `text` for the next user message of the session whose plugin state
    /// directory is `session`, after anything already left: two undos before it
    /// are both told.
    pub(crate) fn leave(&self, session: &Path, text: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(session.to_path_buf())
            .or_default()
            .push(text);
    }

    /// What was left for `session`, and how many texts it is. `None` when nothing was left.
    pub(crate) fn left(&self, session: &Path) -> Option<(String, usize)> {
        let notes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let left = notes.get(session)?;
        Some((left.join("\n"), left.len()))
    }

    /// The first `count` texts for `session` were told. One that came meanwhile stays.
    pub(crate) fn forget(&self, session: &Path, count: usize) {
        let mut notes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(left) = notes.get_mut(session) {
            left.drain(..count.min(left.len()));
            if left.is_empty() {
                notes.remove(session);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn take(&self, session: &Path) -> Option<String> {
        let (left, count) = self.left(session)?;
        self.forget(session, count);
        Some(left)
    }
}

#[cfg(test)]
mod tests;
