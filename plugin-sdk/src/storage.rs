//! What stored sessions take on disk, and removing what they can do without.
//!
//! What can go, and from which sessions, is the host's to decide. A frontend shows it,
//! asks the person, and says what happened.

use crate::protocol::{StorageReport, TrimReport, TrimRequest};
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
