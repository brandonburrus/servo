//! What the models read, as JSON, so that no text in a session can pass for another part.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    PastCommand, PastPart, PastText, PastWhat, PastWords, estimate_tokens,
};

/// What stands for text that came from somewhere else than the keyboard.
pub(crate) const PASTED: &str = "[pasted text left out]";

/// `words` cut where typed text and other text meet, and which is which.
fn pieces(words: &PastWords) -> Vec<(bool, &str)> {
    let text = words.text.as_str();
    let mut pieces = Vec::new();
    let mut at = 0;
    for range in &words.keyed {
        // One that fits nowhere proves nothing.
        let (Some(before), Some(typed)) = (text.get(at..range.start), text.get(range.clone()))
        else {
            continue;
        };
        pieces.push((false, before));
        pieces.push((true, typed));
        at = range.end;
    }
    pieces.push((false, &text[at..]));
    pieces.retain(|(_, piece)| !piece.trim().is_empty());
    pieces
}

/// All that the owner typed in `words`, with [`PASTED`] where something else stands. `None`
/// when they typed nothing.
pub(crate) fn typed(words: &PastWords) -> Option<String> {
    let pieces = pieces(words);
    if !pieces.iter().any(|(typed, _)| *typed) {
        return None;
    }
    let said = pieces.iter().map(|(typed, piece)| match typed {
        true => piece.trim(),
        false => PASTED,
    });
    Some(said.collect::<Vec<_>>().join(" "))
}

/// `text` as it is compared: a space for any run of them, and no case.
fn plain(text: &str) -> String {
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    words.join(" ")
}

/// Whether the owner typed `quote` in `words`, in one go.
pub(crate) fn has_typed(words: &PastWords, quote: &str) -> bool {
    let quote = plain(quote);
    quote.chars().any(char::is_alphanumeric)
        && pieces(words)
            .iter()
            .any(|(typed, piece)| *typed && plain(piece).contains(&quote))
}

/// Whether `quote` stands in `text`.
pub(crate) fn has(text: &str, quote: &str) -> bool {
    let quote = plain(quote);
    quote.chars().any(char::is_alphanumeric) && plain(text).contains(&quote)
}

/// The words of `text` that can tell what it is about.
pub(crate) fn words(text: &str) -> BTreeSet<String> {
    let words = text.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|word| word.chars().count() > 2);
    words.map(str::to_lowercase).collect()
}

/// A session as the first call reads it.
pub(crate) struct Text {
    parts: Vec<PastPart>,
    /// How many parts at its start the model does not get.
    pub(crate) left_out: usize,
    /// What came up to this part was looked at before.
    pub(crate) since: u64,
}

impl Text {
    /// The end of `session` that takes at most `room` tokens.
    pub(crate) fn new(session: PastText, room: u64, since: u64) -> Self {
        let mut parts = session.parts;
        let mut bytes = 0;
        let fits = |part: &&PastPart| {
            bytes += part_of(part).to_string().len() + 1;
            estimate_tokens(bytes) <= room
        };
        let kept = parts.iter().rev().take_while(fits).count();
        let left_out = parts.len() - kept;
        parts.drain(..left_out);
        Self {
            parts,
            left_out,
            since,
        }
    }

    /// Whether the owner typed anything in it, and it went on since it was looked at. A
    /// session that a command or a script started has nothing typed.
    pub(crate) fn is_worth_it(&self) -> bool {
        let has_typed = |part: &PastPart| owners(&part.what).and_then(typed).is_some();
        self.parts.iter().any(has_typed) && self.parts.iter().any(|part| self.is_new(part.seq))
    }

    pub(crate) fn is_new(&self, n: u64) -> bool {
        n > self.since
    }

    pub(crate) fn json(&self) -> Value {
        self.parts.iter().map(part_of).collect()
    }

    pub(crate) fn part(&self, n: u64) -> Option<&PastWhat> {
        let part = self.parts.iter().find(|part| part.seq == n);
        part.map(|part| &part.what)
    }

    /// What the owner sent, and the commands that ran.
    pub(crate) fn owners_and_commands(&self) -> String {
        let said = self.parts.iter().filter_map(|part| match &part.what {
            PastWhat::Command(command) => Some(command.line.as_str()),
            what => owners(what).map(|words| words.text.as_str()),
        });
        said.collect::<Vec<_>>().join("\n")
    }

    /// What came after the part `n`, up to the next message of the owner.
    pub(crate) fn until_next_message(&self, n: u64) -> impl Iterator<Item = &PastWhat> {
        let later = self.parts.iter().filter(move |part| part.seq > n);
        let later = later.map(|part| &part.what);
        later.take_while(|what| !matches!(what, PastWhat::Owner(_)))
    }

    /// The part that has the next message of the owner after the part `n`.
    pub(crate) fn next_message(&self, n: u64) -> Option<u64> {
        let mut later = self.parts.iter().filter(|part| part.seq > n);
        let message = later.find(|part| owners(&part.what).is_some());
        message.map(|part| part.seq)
    }

    /// What the owner typed last before the part `n`.
    pub(crate) fn typed_before(&self, n: u64) -> Option<String> {
        let earlier = self.parts.iter().rev().filter(|part| part.seq < n);
        earlier.filter_map(|part| typed(owners(&part.what)?)).next()
    }

    /// The commands that ran after the part `n`.
    pub(crate) fn commands_after(&self, n: u64) -> impl Iterator<Item = &PastCommand> {
        let later = self.parts.iter().filter(move |part| part.seq > n);
        later.filter_map(|part| match &part.what {
            PastWhat::Command(command) => Some(command),
            _ => None,
        })
    }

    /// What the owner typed after the part `n`, one text for each message.
    pub(crate) fn typed_after(&self, n: u64) -> Vec<String> {
        let later = self.parts.iter().filter(|part| part.seq > n);
        later
            .filter_map(|part| typed(owners(&part.what)?))
            .collect()
    }
}

/// The owner's words in a part, if it has any.
pub(crate) fn owners(what: &PastWhat) -> Option<&PastWords> {
    match what {
        PastWhat::Owner(words) => Some(words),
        PastWhat::Refused { reason, .. } => reason.as_ref(),
        _ => None,
    }
}

fn segments(words: &PastWords) -> Value {
    let pieces = pieces(words).into_iter();
    pieces
        .map(|(typed, piece)| match typed {
            true => json!({ "typed": piece }),
            false => json!({ "not_typed": piece }),
        })
        .collect()
}

fn part_of(part: &PastPart) -> Value {
    let n = part.seq;
    match &part.what {
        PastWhat::Owner(words) => json!({ "n": n, "user": segments(words) }),
        PastWhat::Model(text) => json!({ "n": n, "model": text }),
        PastWhat::Command(command) => {
            let ended = match command.passed {
                Some(true) => "passed",
                Some(false) => "failed",
                None => "unknown",
            };
            let by = if command.by_owner { "user" } else { "model" };
            let mut ran = json!({
                "n": n, "command": command.line, "run_by": by, "ended": ended,
            });
            if let Some(given) = &command.given {
                ran["given"] = json!(given);
            }
            ran
        }
        PastWhat::Agent(task) => {
            let mut told = json!({ "n": n, "agent_was_told": task.task });
            if let Some(definition) = &task.definition {
                told["definition"] = json!(definition);
            }
            told
        }
        PastWhat::Refused { line, reason } => {
            let why = reason.as_ref().map(segments);
            json!({ "n": n, "user_said_no_to": line, "why": why })
        }
        PastWhat::Undone { files } => json!({ "n": n, "user_undid_changes_to": files }),
        _ => json!({ "n": n }),
    }
}

#[cfg(test)]
mod tests;
