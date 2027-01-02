//! What a host says about itself, and how that is written.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{SessionId, SessionWait, display_safe, is_invisible};

use crate::title::{TITLE_CHARS, cut};

/// The version of the host file this build writes, and the newest it reads. A new value of
/// an enum in it needs a new one: to an older reader the file would look damaged.
pub(super) const HOST_SCHEMA: u32 = 1;

/// The longest line that is written or read, in characters: more than a listing shows of
/// one, and little enough that a file stays small.
pub(crate) const LINE_CHARS: usize = 200;

/// What a host says about itself to whoever looks for it.
///
/// All text but the paths is one line without control or invisible characters, and cut to
/// a length. That is so when it is written, and again when it is read, since any program of
/// the same user can write such a file. **It is not redacted**: a caller that puts text of
/// the session in it takes the secrets out first. The paths stay as they are, or they would
/// lead elsewhere: whoever draws one cleans it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRecord {
    pub session: SessionId,
    /// The process of the host. What is read is never a number that a signal would reach
    /// more than one process by.
    pub pid: u32,
    /// The [`PROTOCOL`](servo_agent_plugin_sdk::protocol::connection::PROTOCOL) the host speaks.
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
    /// Whether any of them has the session in view.
    #[serde(default)]
    pub attended: bool,
    /// Whether an automation started the session, and not a person.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automation: bool,
    /// Whether the owner keeps other sessions from asking this one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_messages: bool,
    /// The other sessions that it waits for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits_for: Vec<SessionWait>,
    /// Whether a command of it waits for an app with a browser to open it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wants_browser: bool,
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
        serde_json::to_vec(&Versioned {
            schema: HOST_SCHEMA,
            record: self.clone().cleaned(),
        })
    }

    /// What a host file says, whatever fields it has besides.
    pub(super) fn decode(content: &[u8]) -> Result<Self, Undecoded> {
        // On its own first: a newer format may have changed everything else.
        let Header { schema } = serde_json::from_slice(content).map_err(malformed)?;
        if schema > u64::from(HOST_SCHEMA) {
            return Err(Undecoded::Newer(schema));
        }
        let record: Self = serde_json::from_slice(content).map_err(malformed)?;
        // A host that does not answer is ended by its number, and as a signed one 0 and what
        // is negative stand for a group of processes. The first process is no host, and its
        // group is every process there is.
        if !i32::try_from(record.pid).is_ok_and(|pid| pid > 1) {
            let reason = "it names a process that cannot be a host";
            return Err(Undecoded::Malformed(reason.to_owned()));
        }
        Ok(record.cleaned())
    }

    /// This with nothing in its text that would act on a terminal, or hide in it.
    fn cleaned(self) -> Self {
        let seen = |text: Option<String>, limit| {
            text.map(|text| one_line(&text, limit))
                .filter(|line| !line.is_empty())
        };
        Self {
            version: one_line(&self.version, LINE_CHARS),
            title: seen(self.title, TITLE_CHARS),
            since: one_line(&self.since, LINE_CHARS),
            line: seen(self.line, LINE_CHARS),
            news: self.news.map(|news| HostNews {
                at: one_line(&news.at, LINE_CHARS),
                line: one_line(&news.line, LINE_CHARS),
                ..news
            }),
            ..self
        }
    }
}

/// Why `error` keeps a host file from being read. Its own text repeats what the file has in
/// the place of what was expected, and anyone could have written that.
fn malformed(error: serde_json::Error) -> Undecoded {
    let what = if error.is_data() {
        "does not say what a host is"
    } else {
        "is not valid JSON"
    };
    let (line, column) = (error.line(), error.column());
    Undecoded::Malformed(format!("line {line} {what}, at column {column}"))
}

/// `text` as one line that hides nothing and that a terminal can draw, of at most `limit`
/// characters.
pub(crate) fn one_line(text: &str, limit: usize) -> String {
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
