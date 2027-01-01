//! The retry wrapper around a model request.
//!
//! Retrying is the harness's job, not the provider's: a provider only says
//! whether a failure could succeed on a second try (`Error::is_retryable`). This
//! module owns the policy — exponential backoff with full jitter, a ceiling on a
//! single wait, a ceiling on attempts, and the endpoint's `Retry-After` when it
//! sends one. A `Retry-After` past every wait still ahead ends the request at once.
//!
//! Nothing here emits events. The caller decides what a retry looks like on the
//! wire, because only the caller holds the request id and the sequence.

use std::future::Future;
use std::time::Duration;

use servo_agent_plugin_sdk::ErrorKind;
use servo_agent_plugin_sdk::{Error, Result};
use tokio_util::sync::CancellationToken;

/// How many times a request may be tried, and how long to wait between tries.
///
/// The defaults are the spec's: base 1s, factor 2, full jitter, no single wait
/// over 60s, at most 6 attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    /// The first wait. Every later wait doubles it.
    pub base: Duration,
    /// What each wait is multiplied by.
    pub factor: u32,
    /// The ceiling on a single wait, including one an endpoint asked for.
    pub max_wait: Duration,
    /// Total attempts, counting the first one.
    pub max_attempts: u32,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base: Duration::from_secs(1),
            factor: 2,
            max_wait: Duration::from_secs(60),
            max_attempts: 6,
        }
    }
}

impl RetryPolicy {
    /// A policy whose waits are as close to zero as the clock allows, for tests.
    #[must_use]
    pub fn immediate() -> Self {
        Self {
            base: Duration::ZERO,
            max_wait: Duration::ZERO,
            ..Self::default()
        }
    }

    /// The same for a backup model, which is tried twice before the next one is.
    pub(crate) fn of_backup(self) -> Self {
        Self {
            max_attempts: self.max_attempts.min(2),
            ..self
        }
    }

    /// The wait after attempt number `attempt` (1-based) failed.
    ///
    /// Full jitter, so concurrent sessions do not retry in lockstep. An endpoint
    /// that names a `Retry-After` waits at least that long, but never past the
    /// ceiling: a larger hint is cut down to it, and [`Self::out_of_reach`] is what
    /// says whether the waits after this one can make up the rest.
    #[must_use]
    pub fn delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        self.delay_with(attempt, retry_after, random_below)
    }

    fn delay_with(
        &self,
        attempt: u32,
        retry_after: Option<Duration>,
        roll: impl Fn(u64) -> u64,
    ) -> Duration {
        let factor = self.factor.max(1);
        let exponential = self
            .base
            .saturating_mul(factor.saturating_pow(attempt.saturating_sub(1)))
            .min(self.max_wait);
        let jittered = Duration::from_millis(roll(exponential.as_millis() as u64 + 1));
        let hinted = retry_after.unwrap_or_default();
        jittered.max(hinted).min(self.max_wait)
    }

    /// Whether the wait the endpoint asked for is longer than every wait still
    /// ahead of a request that has failed `attempt` times.
    ///
    /// Such a request would spend its attempts, minutes of them, on failing the
    /// same way: a monthly limit that resets in two weeks is not a rate limit.
    fn out_of_reach(&self, attempt: u32, retry_after: Option<Duration>) -> bool {
        let left = self.max_attempts.saturating_sub(attempt);
        retry_after.is_some_and(|wait| wait > self.max_wait.saturating_mul(left))
    }
}

/// One retry about to happen, handed to the caller so it can say so on the wire.
#[derive(Clone, Debug)]
pub struct RetryNotice {
    /// The attempt that just failed, 1-based.
    pub attempt: u32,
    /// Why it failed.
    pub error: Error,
    /// How long the wrapper is about to wait.
    pub retry_in: Duration,
}

/// The failure kind, as the log spells it.
///
/// One mapping for both `model.retry` and `model.error`, so the two events cannot
/// describe the same failure differently.
#[must_use]
pub fn error_kind(error: &Error) -> ErrorKind {
    if let Some(stated) = error.error_kind() {
        return stated.clone();
    }
    ErrorKind::new(match error {
        Error::Connect(_) => ErrorKind::CONNECT,
        Error::Timeout(_) => ErrorKind::TIMEOUT,
        Error::Status { .. } if error.is_quota() => ErrorKind::QUOTA,
        Error::Status { .. } if error.is_context_length() => ErrorKind::CONTEXT_LENGTH,
        Error::Status { .. } => ErrorKind::HTTP_STATUS,
        Error::Stream(_) => ErrorKind::STREAM,
        Error::Decode(_) => ErrorKind::DECODE,
        _ => ErrorKind::OTHER,
    })
}

impl RetryNotice {
    /// The failure kind, as the log spells it.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        error_kind(&self.error)
    }

    /// The HTTP status, when the endpoint answered with one.
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        self.error.status()
    }

    /// The wait in whole milliseconds, as the log records it.
    #[must_use]
    pub fn retry_in_ms(&self) -> u64 {
        self.retry_in.as_millis().try_into().unwrap_or(u64::MAX)
    }
}

/// Run `attempt` until it succeeds, fails permanently, or runs out of attempts.
///
/// `Ok(None)` means the caller cancelled while an attempt or a wait was in
/// flight: cancellation is not a failure, and the caller is expected to end the
/// turn rather than report an error.
pub async fn attempt_with_retry<T, F, Fut, N>(
    policy: &RetryPolicy,
    cancel: &CancellationToken,
    mut attempt: F,
    mut on_retry: N,
) -> Result<Option<T>>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
    N: FnMut(&RetryNotice),
{
    let mut tried: u32 = 0;
    loop {
        tried += 1;
        let outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(None),
            outcome = attempt() => outcome,
        };
        let error = match outcome {
            Ok(value) => return Ok(Some(value)),
            Err(error) => error,
        };
        if !error.is_retryable() || tried >= policy.max_attempts.max(1) {
            return Err(error);
        }
        if policy.out_of_reach(tried, error.retry_after()) {
            return Err(not_retried(error, tried));
        }
        let notice = RetryNotice {
            attempt: tried,
            retry_in: policy.delay(tried, error.retry_after()),
            error,
        };
        on_retry(&notice);
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(None),
            () = tokio::time::sleep(notice.retry_in) => {}
        }
    }
}

/// `error` after `tried` attempts, saying why there is not another one.
fn not_retried(error: Error, tried: u32) -> Error {
    let again = if tried > 1 { " again" } else { "" };
    let wait = wait_label(error.retry_after().unwrap_or_default());
    match error {
        Error::Status {
            status,
            message,
            retry_after_ms,
            api_error,
        } => Error::Status {
            status,
            message: format!(
                "{}. Not retried{again}: the endpoint asked for a wait of {wait}.",
                message.trim_end().trim_end_matches('.')
            ),
            retry_after_ms,
            api_error,
        },
        // Only a status carries a `Retry-After`.
        other => other,
    }
}

/// A wait in its two largest units, such as `16d 22h`.
fn wait_label(wait: Duration) -> String {
    let seconds = wait.as_secs();
    let units = [
        (seconds / 86_400, 'd'),
        (seconds / 3_600 % 24, 'h'),
        (seconds / 60 % 60, 'm'),
        (seconds % 60, 's'),
    ];
    let first = units.iter().position(|(count, _)| *count > 0).unwrap_or(3);
    units[first..]
        .iter()
        .take(2)
        .enumerate()
        .filter(|(index, (count, _))| *index == 0 || *count > 0)
        .map(|(_, (count, unit))| format!("{count}{unit}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A value below `upper`, from the process's per-instance `RandomState`.
///
/// Jitter does not need a cryptographic source, and pulling in a rand stack for
/// it would be another dependency for one number.
fn random_below(upper: u64) -> u64 {
    if upper <= 1 {
        return 0;
    }
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(upper);
    hasher.finish() % upper
}

#[cfg(test)]
mod tests;
