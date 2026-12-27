//! What stored sessions take on disk, and removing what they can do without.
//!
//! What can go, and from which sessions, is the host's to decide. A frontend shows it,
//! asks the person, and says what happened.

use async_trait::async_trait;

use crate::Result;
use crate::protocol::SessionId;

/// Look at what stored sessions take, trim them, and keep one from being trimmed.
#[async_trait]
pub trait StorageAdmin: Send + Sync + 'static {
    /// What is stored now, against the limit the person set.
    async fn storage(&self) -> Result<StorageReport>;
    /// Remove files that stored sessions can do without, or with
    /// [`preview`](TrimRequest::preview) only say which.
    ///
    /// What is removed cannot be brought back, so a person has to have seen a preview.
    /// A session that is open or kept is left alone, and refused when it is the one
    /// that was asked for.
    async fn trim(&self, request: TrimRequest) -> Result<TrimReport>;
    /// Keep every file of a session and its agents from being trimmed, or stop. Whether
    /// that changed anything.
    ///
    /// The session can be open. An agent's own session is refused.
    async fn keep(&self, session: &SessionId, kept: bool) -> Result<bool>;
}

/// What stored sessions take on disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StorageReport {
    /// The bytes all stored sessions take.
    pub total: u64,
    /// The most they may take, when there is a limit.
    pub limit: Option<u64>,
    /// What the total is made of, in the order to show it.
    pub parts: Vec<StoragePart>,
    /// What the host keeps that the limit does not count.
    pub outside: Vec<StoragePart>,
    /// The memory that the running parts of the host use now, which is not on the disk.
    pub memory: Vec<StoragePart>,
    /// The largest sessions, the largest first.
    pub largest: Vec<StoredSize>,
    /// What the next cleanup removes, or why it removes nothing, in a sentence.
    pub next: String,
}

impl StorageReport {
    /// A report of nothing stored, for the setters below to fill.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    with_fields!(
        with_total => total: u64,
        with_limit => limit: Option<u64>,
        with_parts => parts: Vec<StoragePart>,
        with_outside => outside: Vec<StoragePart>,
        with_memory => memory: Vec<StoragePart>,
        with_largest => largest: Vec<StoredSize>,
        with_next => next: String,
    );
}

/// One row of a [`StorageReport`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoragePart {
    /// What it is called.
    pub name: String,
    /// The space it takes, or `None` when that could not be read.
    pub bytes: Option<u64>,
    /// What there is to say about it, such as how many sessions have some. Often empty.
    pub note: String,
}

impl StoragePart {
    /// A row with nothing more to say about it.
    #[must_use]
    pub fn new(name: impl Into<String>, bytes: Option<u64>) -> Self {
        Self {
            name: name.into(),
            bytes,
            note: String::new(),
        }
    }

    with_fields!(with_note => note: String);
}

/// What one session takes, with its agents.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoredSize {
    /// The session.
    pub id: SessionId,
    /// What it is called, when it has a title.
    pub title: Option<String>,
    /// All it takes.
    pub bytes: u64,
    /// The part of that which trimming it would remove, were it neither open nor kept.
    pub removable: u64,
    /// Whether the person keeps it.
    pub kept: bool,
    /// When it was last used, as RFC 3339.
    pub last_used: String,
}

impl StoredSize {
    /// A session with no title, of which nothing can be removed.
    #[must_use]
    pub fn new(id: SessionId, bytes: u64, last_used: impl Into<String>) -> Self {
        Self {
            id,
            title: None,
            bytes,
            removable: 0,
            kept: false,
            last_used: last_used.into(),
        }
    }

    with_fields!(
        with_title => title: Option<String>,
        with_removable => removable: u64,
        with_kept => kept: bool,
    );
}

/// What to trim. The default is what the host does by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrimRequest {
    /// What to remove, by name, in place of what the person's settings list.
    pub kinds: Vec<String>,
    /// Trim the sessions unused for this many days, whatever the settings say about
    /// age and size.
    pub older_than_days: Option<u64>,
    /// Trim this session and its agents, and no other, however recent it is.
    pub session: Option<SessionId>,
    /// Remove nothing, and answer what would go.
    pub preview: bool,
    /// The sessions that a preview named as [`TrimReport::deleted`] and that the person has
    /// agreed to delete. No other is deleted whole.
    pub delete: Vec<SessionId>,
}

impl TrimRequest {
    /// What the host does by itself.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    with_fields!(
        with_kinds => kinds: Vec<String>,
        with_older_than_days => older_than_days: Option<u64>,
        with_session => session: Option<SessionId>,
        with_preview => preview: bool,
        with_delete => delete: Vec<SessionId>,
    );
}

/// What trimming removed, or would.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrimReport {
    /// The sessions something went from.
    pub freed: Vec<TrimmedSession>,
    /// Sessions something could not be removed from, and why.
    pub failed: Vec<(SessionId, String)>,
    /// The sessions that are deleted whole, with their conversations. That happens only when
    /// the person has set `session.storage.over_limit` to `delete` and trimming is not enough.
    pub deleted: Vec<TrimmedSession>,
    /// Sessions that would be deleted, and stay because they hold work, with what it is.
    pub holding: Vec<(SessionId, String)>,
    /// The space all stored sessions take after it.
    pub total: u64,
}

impl TrimReport {
    /// A report of nothing removed.
    #[must_use]
    pub fn new(total: u64) -> Self {
        Self {
            total,
            ..Self::default()
        }
    }

    with_fields!(
        with_freed => freed: Vec<TrimmedSession>,
        with_failed => failed: Vec<(SessionId, String)>,
        with_deleted => deleted: Vec<TrimmedSession>,
        with_holding => holding: Vec<(SessionId, String)>,
    );

    /// Whether nothing goes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.freed.is_empty() && self.deleted.is_empty()
    }

    /// The space that was freed, without the sessions that are deleted.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.freed.iter().map(TrimmedSession::bytes).sum()
    }
}

/// What went from one session and its agents.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrimmedSession {
    /// The session.
    pub id: SessionId,
    /// What it is called, when it has a title.
    pub title: Option<String>,
    /// The space that was freed, by kind.
    pub kinds: Vec<(String, u64)>,
}

impl TrimmedSession {
    /// What was freed from `id`, by kind.
    #[must_use]
    pub fn new(id: SessionId, title: Option<String>, kinds: Vec<(String, u64)>) -> Self {
        Self { id, title, kinds }
    }

    /// The space that was freed.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.kinds.iter().map(|(_, bytes)| bytes).sum()
    }
}

/// `bytes` as a person reads it: `380 MiB`, `1.8 GiB`.
#[must_use]
pub fn readable_size(bytes: u64) -> String {
    let mut amount = bytes as f64;
    let mut unit = "B";
    for larger in ["KiB", "MiB", "GiB", "TiB"] {
        // What would be shown as 1024 is one of the next.
        if amount < 1023.5 {
            break;
        }
        amount /= 1024.0;
        unit = larger;
    }
    match unit != "B" && amount < 9.95 {
        true => format!("{amount:.1} {unit}"),
        false => format!("{amount:.0} {unit}"),
    }
}

/// The bytes a size such as `16GiB`, `1.5 gb`, or `100KiB` states. A number with no
/// unit is not a size.
#[must_use]
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let split = text.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (number, unit) = text.split_at(split);
    let unit = unit.trim_start().to_ascii_lowercase();
    let (base, rest) = match unit.strip_suffix("ib") {
        Some(rest) => (1024_u64, rest),
        None => (1000, unit.strip_suffix('b')?),
    };
    let power = match rest {
        "k" => 1,
        "m" => 2,
        "g" => 3,
        "t" => 4,
        _ => return None,
    };
    let scale = base.pow(power);
    if let Ok(whole) = number.parse::<u64>() {
        return whole.checked_mul(scale);
    }
    let number: f64 = number.parse().ok()?;
    // Saturates, and a fraction of a byte is no byte.
    Some((number * scale as f64) as u64)
}

/// What a plugin may do about the files it keeps of an open session.
///
/// See [`SessionCtx::storage`](crate::SessionCtx::storage).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StorageRoom {
    /// Go on writing them.
    Free,
    /// The session is over its limit: drop the oldest of them, about this many bytes, and
    /// ask again.
    Trim(u64),
    /// Write no more of them for now, for this reason, which completes "because".
    Stop(String),
}

#[cfg(test)]
mod tests;
