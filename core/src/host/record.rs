//! What a host says about itself, and how that is written.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{SessionId, display_safe, is_invisible};

use crate::title::{TITLE_CHARS, cut};

/// The version of the host file this build writes, and the newest it reads.
pub(super) const HOST_SCHEMA: u32 = 1;

/// The longest line that is written, in characters: more than a listing shows of one, and
/// little enough that a file stays small.
const LINE_CHARS: usize = 200;

/// What a host says about itself to whoever looks for it.
///
/// `title` and every `line` are written as one line without control or invisible
/// characters, and cut to a length. **They are not redacted**: a caller that puts text of
/// the session in them takes the secrets out first. The paths are written as they are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRecord {
    pub session: SessionId,
    pub pid: u32,
    /// The [`PROTOCOL`](servo_agent_sdk::protocol::connection::PROTOCOL) the host speaks.
    pub protocol: u32,
    /// The Servo version the host is.
    pub version: String,
    /// The program the host runs from.
    pub program: PathBuf,
    /// Where the host listens for clients.
    pub socket: PathBuf,
    /// The folder the session works in.
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub state: HostState,
    /// When `state` became what it is, as RFC 3339 UTC.
    pub since: String,
    /// What the session does or waits for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// How many agents of the session are at work.
    pub agents: u32,
    /// How many surfaces are attached.
    pub surfaces: u32,
    /// The last thing the owner should hear of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news: Option<HostNews>,
}

/// What a host is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostState {
    Working,
    /// Something waits for the owner's answer.
    NeedsYou,
    Idle,
    /// It takes no more clients and is about to be gone.
    Ending,
}

/// Something that happened which the owner should hear of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostNews {
    /// When it happened, as RFC 3339 UTC.
    pub at: String,
    pub kind: NewsKind,
    pub line: String,
}

/// What kind of thing happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewsKind {
    NeedsYou,
    Error,
    Finished,
}

/// Why the content of a host file says nothing.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Undecoded {
    /// A newer Servo wrote it, in this version of the format.
    Newer(u64),
    Malformed(String),
}

/// A record as its file has it.
#[derive(Serialize)]
struct Versioned {
    schema: u32,
    #[serde(flatten)]
    record: HostRecord,
}

/// The one field that every version of the format has.
#[derive(Deserialize)]
struct Header {
    schema: u64,
}

impl HostRecord {
    /// The content of the file that says this.
    pub(super) fn encode(&self) -> serde_json::Result<Vec<u8>> {
        let seen = |text: &Option<String>, limit| {
            text.as_deref()
                .map(|text| one_line(text, limit))
                .filter(|line| !line.is_empty())
        };
        serde_json::to_vec(&Versioned {
            schema: HOST_SCHEMA,
            record: Self {
                title: seen(&self.title, TITLE_CHARS),
                line: seen(&self.line, LINE_CHARS),
                news: self.news.as_ref().map(|news| HostNews {
                    line: one_line(&news.line, LINE_CHARS),
                    ..news.clone()
                }),
                ..self.clone()
            },
        })
    }

    /// What a host file says, whatever fields it has besides.
    pub(super) fn decode(content: &[u8]) -> Result<Self, Undecoded> {
        let malformed = |error: serde_json::Error| Undecoded::Malformed(error.to_string());
        // On its own first: a newer format may have changed everything else.
        let Header { schema } = serde_json::from_slice(content).map_err(malformed)?;
        if schema > u64::from(HOST_SCHEMA) {
            return Err(Undecoded::Newer(schema));
        }
        serde_json::from_slice(content).map_err(malformed)
    }
}

/// `text` as one line that hides nothing and that a terminal can draw, of at most `limit`
/// characters.
fn one_line(text: &str, limit: usize) -> String {
    // A line separator is both a space and invisible. It parts two words, so it stays one.
    let seen: String = display_safe(text)
        .chars()
        .filter(|c| c.is_whitespace() || !is_invisible(*c))
        .collect();
    let words: Vec<&str> = seen.split_whitespace().collect();
    cut(&words.join(" "), limit)
}

#[cfg(test)]
pub(super) mod tests;
