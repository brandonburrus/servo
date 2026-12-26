//! What becomes a notification, and when: the rules every surface shares, whichever way it
//! shows one.

use std::time::{Duration, Instant};

use super::AttentionKind;
use crate::protocol::{TransientPayload, display_safe, is_invisible};

/// The longest title a notification has, in characters.
const TITLE_CHARS: usize = 80;

/// One thing to tell an owner who is looking elsewhere.
///
/// It can show on a locked screen, so its line is one of the fixed ones that
/// [`TransientPayload::Attention`] has, which hold no command, question, or answer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnerNotice {
    pub kind: AttentionKind,
    pub line: String,
}

impl OwnerNotice {
    /// How long work without agents takes before its end is worth a notification, unless
    /// the owner chose otherwise.
    pub const MIN_WORK: Duration = Duration::from_secs(30);

    /// The notification `payload` is worth, if it is one that wants the owner's attention.
    ///
    /// Work that ended is worth one when an agent ran or it took `min_work`. A kind this
    /// build does not know is worth none.
    #[must_use]
    pub fn of(payload: &TransientPayload, min_work: Duration) -> Option<Self> {
        let TransientPayload::Attention {
            kind,
            line,
            work_ms,
            agents,
        } = payload
        else {
            return None;
        };
        let worth = match kind {
            AttentionKind::NeedsYou | AttentionKind::Error => true,
            AttentionKind::Finished => {
                agents.is_some_and(|agents| agents > 0)
                    || work_ms.is_some_and(|took| Duration::from_millis(took) >= min_work)
            }
            AttentionKind::Other(_) => false,
        };
        worth.then(|| Self {
            kind: kind.clone(),
            line: line.clone(),
        })
    }

    /// What a notification of a session called `title` is headed with: one line of at most
    /// 80 characters with nothing in it that hides, or `Servo` when nothing is left.
    ///
    /// It does not redact: the caller takes the secrets out first.
    #[must_use]
    pub fn heading(title: Option<&str>) -> String {
        // A line separator is both a space and invisible. It parts two words, so it stays one.
        let seen: String = display_safe(title.unwrap_or_default())
            .chars()
            .filter(|c| c.is_whitespace() || !is_invisible(*c))
            .collect();
        let line = seen.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            return "Servo".to_owned();
        }
        if line.chars().count() <= TITLE_CHARS {
            return line;
        }
        let mut cut: String = line.chars().take(TITLE_CHARS - 1).collect();
        cut.push('…');
        cut
    }
}

/// Makes one notification of several that come close together.
///
/// The first is given at once. What comes within [`APART`](Self::APART) of it waits, and
/// becomes one that names what needs the owner if anything does, and otherwise the latest.
/// It has no clock of its own: ask [`due`](Self::due) from one that runs anyway.
#[derive(Debug, Default)]
pub struct OwnerNotices {
    given: Option<Instant>,
    waiting: Option<OwnerNotice>,
}

impl OwnerNotices {
    /// How far apart two notifications are at least.
    pub const APART: Duration = Duration::from_secs(5);

    /// Take in what happened at `now`, and return what to show for it now, if anything.
    pub fn take_in(&mut self, new: OwnerNotice, now: Instant) -> Option<OwnerNotice> {
        let named = |kept: &OwnerNotice| kept.kind == AttentionKind::NeedsYou;
        if new.kind == AttentionKind::NeedsYou || !self.waiting.as_ref().is_some_and(named) {
            self.waiting = Some(new);
        }
        self.due(now)
    }

    /// What has waited long enough at `now`.
    pub fn due(&mut self, now: Instant) -> Option<OwnerNotice> {
        let quiet = |given: Instant| now.saturating_duration_since(given) < Self::APART;
        if self.given.is_some_and(quiet) {
            return None;
        }
        let due = self.waiting.take()?;
        self.given = Some(now);
        Some(due)
    }

    /// Forget what waits, because the owner sees it for themselves.
    pub fn seen(&mut self) {
        self.waiting = None;
    }
}

#[cfg(test)]
mod tests;
