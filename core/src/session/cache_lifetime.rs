//! How long Claude's cache is asked to keep what a session sends, where the config does
//! not say.
//!
//! An entry that lasts an hour costs twice the input price to write, one of five minutes
//! 1.25 times, and each use starts its time again. So an hour pays off only for a long
//! conversation that somebody pauses in. The first pause that outlasts five minutes shows
//! that, and nothing is left of the cache then, so writing it for longer loses nothing.

use servo_agent_plugin_sdk::{CacheTtl, Event, EventPayload};

use crate::clock::millis_of;

const FIVE_MINUTES_MS: u64 = 5 * 60 * 1000;

/// The input tokens from which on a lost cache costs more than an hour of keeping it is
/// likely to.
const WORTH_KEEPING: u64 = 20_000;

/// The last request of a session's conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct LastRequest {
    /// When it was sent, in milliseconds since the Unix epoch. `None` before the first.
    at_ms: Option<u64>,
    /// Whether what it wrote is kept for an hour.
    long: bool,
}

impl LastRequest {
    pub(super) fn sent(at_ms: u64, ttl: Option<CacheTtl>) -> Self {
        Self {
            at_ms: Some(at_ms),
            long: ttl == Some(CacheTtl::OneHour),
        }
    }

    /// The last one that `events` record, for a session that is resumed or forked.
    pub(super) fn of(events: &[Event]) -> Self {
        let last = events.iter().rev().find_map(|event| match &event.payload {
            EventPayload::ModelRequest { cache_ttl, .. } => Some((event.ts(), *cache_ttl)),
            _ => None,
        });
        last.map_or_else(Self::default, |(ts, ttl)| Self {
            at_ms: ts.and_then(millis_of),
            ..Self::sent(0, ttl)
        })
    }

    /// What the next request asks for, sent at `now_ms` in a conversation of `tokens`.
    pub(super) fn next(self, now_ms: u64, tokens: Option<u64>) -> Option<CacheTtl> {
        let paused = self
            .at_ms
            .is_some_and(|at| now_ms.saturating_sub(at) > FIVE_MINUTES_MS);
        let large = tokens.is_some_and(|tokens| tokens >= WORTH_KEEPING);
        (self.long || (paused && large)).then_some(CacheTtl::OneHour)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60 * 1000;

    #[test]
    fn a_large_conversation_is_kept_for_an_hour_from_its_first_pause_on() {
        let start = LastRequest::sent(0, None);
        assert_eq!(start.next(5 * MINUTE, Some(50_000)), None);
        let paused = start.next(5 * MINUTE + 1, Some(20_000));
        assert_eq!(paused, Some(CacheTtl::OneHour));
        // It stays so, however soon the next request comes.
        let kept = LastRequest::sent(6 * MINUTE, paused);
        assert_eq!(kept.next(6 * MINUTE + 1, None), Some(CacheTtl::OneHour));
    }

    #[test]
    fn a_small_or_a_new_one_is_not() {
        let start = LastRequest::sent(0, None);
        for tokens in [None, Some(19_999)] {
            assert_eq!(start.next(30 * MINUTE, tokens), None);
        }
        let first = LastRequest::default();
        assert_eq!(first.next(30 * MINUTE, Some(50_000)), None);
        // A clock that was set back is no pause.
        let later = LastRequest::sent(30 * MINUTE, None);
        assert_eq!(later.next(0, Some(50_000)), None);
    }
}
