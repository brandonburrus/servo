//! The retry wrapper around a model request.
//!
//! Retrying is the harness's job, not the provider's: a provider only says
//! whether a failure could succeed on a second try (`Error::is_retryable`). This
//! module owns the policy — exponential backoff with full jitter, a ceiling on a
//! single wait, a ceiling on attempts, and the endpoint's `Retry-After` when it
//! sends one.
//!
//! Nothing here emits events. The caller decides what a retry looks like on the
//! wire, because only the caller holds the request id and the sequence.

use std::future::Future;
use std::time::Duration;

use servo_agent_sdk::ErrorKind;
use servo_agent_sdk::{Error, Result};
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

    /// The wait after attempt number `attempt` (1-based) failed.
    ///
    /// Full jitter, so concurrent sessions do not retry in lockstep. An endpoint
    /// that names a `Retry-After` is a floor, clamped here to `max_wait`;
    /// `attempt_with_retry` refuses a hint over `max_wait` before calling this,
    /// so an outage the endpoint already says is long is not retried.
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
    ErrorKind::new(match error {
        Error::Connect(_) => ErrorKind::CONNECT,
        Error::Timeout(_) => ErrorKind::TIMEOUT,
        Error::Status { .. } if error.is_context_length_exceeded() => ErrorKind::CONTEXT_LENGTH,
        Error::Status { .. } if error.is_retryable() => ErrorKind::HTTP_STATUS,
        Error::Status { .. } => ErrorKind::HTTP_PERMANENT,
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
        // Waiting longer than the policy allows would hide a long outage behind
        // one clamped attempt; the turn fails now instead.
        if error
            .retry_after()
            .is_some_and(|wait| wait > policy.max_wait)
        {
            return Err(error);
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
