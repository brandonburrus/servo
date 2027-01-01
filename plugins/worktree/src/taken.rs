//! Telling the model of a session which of its files came from a fork, or went back.
//!
//! The session is usually closed when that happens, so it is written down in the plugin's
//! state and said with the owner's next message.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::{
    Result, SessionCtx, UserMessageAnswer, UserMessageHook, UserMessageInput, UserMessagePatch,
};

/// What is still to be told, in the state folder of the plugin.
const FILE: &str = "taken.json";

/// The most that is read of what is still to be told.
const MOST: u64 = 16 * 1024 * 1024;

/// How many files are named.
const NAMED: usize = 50;

/// Files of a session that its fork changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// The branch of the fork.
    pub branch: String,
    /// The top of the checkout the files are in.
    pub to: String,
    /// Their paths in it.
    pub files: Vec<String>,
    /// The commit they came from.
    pub snapshot: String,
    /// Whether they are as they were before again.
    pub undone: bool,
}

impl Note {
    fn said(&self) -> String {
        let mut named: Vec<String> = self
            .files
            .iter()
            .take(NAMED)
            // A command could have chosen a name that reads like more of this.
            .map(|file| format!("{file:?}"))
            .collect();
        if let Some(more) = self.files.len().checked_sub(NAMED).filter(|more| *more > 0) {
            named.push(format!("{more} more"));
        }
        let what = match self.undone {
            false => "The user took changes from a fork of this session, on branch",
            true => "The user put back changes that came from a fork of this session, on branch",
        };
        format!(
            "{what} {}. These files in {} changed since you last saw them, and are not committed: {}.",
            self.branch,
            self.to,
            named.join(", ")
        )
    }
}

fn read(path: &Path) -> io::Result<Vec<Note>> {
    files::read_json(path, MOST).map(Option::unwrap_or_default)
}

/// Have the model of the session whose state of this plugin is in `state` told of `note`
/// with the next message. One that takes back what it was not told of yet leaves nothing
/// to tell. The session runs no turn meanwhile.
///
/// # Errors
///
/// The file could not be read or written.
pub fn leave(state: &Path, note: Note) -> io::Result<()> {
    let path = state.join(FILE);
    let mut notes = read(&path)?;
    let untold = |kept: &Note| !kept.undone && kept.snapshot == note.snapshot;
    match notes.iter().rposition(untold).filter(|_| note.undone) {
        Some(at) => {
            notes.remove(at);
        }
        None => notes.push(note),
    }
    files::private_dir(state)?;
    files::replace(&path, &serde_json::to_vec(&notes)?)
}

/// The model was told of `told`. What was left since stays.
fn forget(path: &Path, told: &[Note]) -> io::Result<()> {
    let mut notes = read(path)?;
    for note in told {
        if let Some(at) = notes.iter().position(|kept| kept == note) {
            notes.remove(at);
        }
    }
    if notes.is_empty() {
        return fs::remove_file(path);
    }
    files::replace(path, &serde_json::to_vec(&notes)?)
}

/// Says it with the owner's next message.
pub(crate) struct Tell;

#[async_trait]
impl UserMessageHook for Tell {
    fn fault_policy(&self) -> servo_agent_plugin_sdk::FaultPolicy {
        servo_agent_plugin_sdk::FaultPolicy::FailOpen
    }

    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        // It is about what the owner did, so it waits for their own words.
        let path: Option<PathBuf> = ctx.plugin_dir().map(|dir| dir.join(FILE));
        let Some(path) = path.filter(|_| input.from.is_none()) else {
            return Ok(UserMessageAnswer::unchanged());
        };
        let notes = read(&path).unwrap_or_default();
        if notes.is_empty() {
            return Ok(UserMessageAnswer::unchanged());
        }
        let said: Vec<String> = notes.iter().map(Note::said).collect();
        let ctx = ctx.clone();
        let patch = UserMessagePatch::new(input.input)
            .with_note(Some(said.join("\n")))
            .when_told(move || {
                if let Err(error) = forget(&path, &notes) {
                    ctx.warn(
                        &format!(
                            "the model is told again of the files that came from a fork: {error}"
                        ),
                        "check the permissions of the session's folder",
                    );
                }
            });
        Ok(UserMessageAnswer::Continue { patch: Some(patch) })
    }
}

#[cfg(test)]
mod tests;
