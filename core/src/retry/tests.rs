use std::cell::Cell;
use std::sync::Mutex;

use super::*;

#[test]
fn waits_double_and_stop_at_the_ceiling() {
    let policy = RetryPolicy {
        base: Duration::from_secs(1),
        factor: 2,
        max_wait: Duration::from_secs(60),
        max_attempts: 6,
    };
    // Roll the maximum, so the jitter window is fully visible.
    let full = |attempt: u32| policy.delay_with(attempt, None, |upper| upper - 1);
    assert_eq!(full(1), Duration::from_secs(1));
    assert_eq!(full(2), Duration::from_secs(2));
    assert_eq!(full(3), Duration::from_secs(4));
    assert_eq!(full(4), Duration::from_secs(8));
    assert_eq!(full(5), Duration::from_secs(16));
    assert_eq!(full(6), Duration::from_secs(32));
    assert_eq!(full(7), Duration::from_secs(60));
    assert_eq!(full(64), Duration::from_secs(60));
}

#[test]
fn full_jitter_can_shrink_a_wait_to_nothing() {
    let policy = RetryPolicy::default();
    assert_eq!(
        policy.delay_with(4, None, |_| 0),
        Duration::ZERO,
        "full jitter means any point in the window, including zero"
    );
}

#[test]
fn a_retry_after_is_a_floor_and_the_ceiling_still_wins() {
    let policy = RetryPolicy::default();
    assert_eq!(
        policy.delay_with(1, Some(Duration::from_secs(5)), |_| 0),
        Duration::from_secs(5)
    );
    assert_eq!(
        policy.delay_with(1, Some(Duration::from_secs(600)), |_| 0),
        Duration::from_secs(60),
        "waiting ten minutes is worse than failing the turn"
    );
    // A hint shorter than the backoff does not shorten it.
    assert_eq!(
        policy.delay_with(4, Some(Duration::from_millis(1)), |upper| upper - 1),
        Duration::from_secs(8)
    );
}

#[test]
fn a_wait_is_never_wider_than_the_ceiling() {
    let policy = RetryPolicy {
        base: Duration::from_secs(10),
        factor: 10,
        max_wait: Duration::from_secs(30),
        max_attempts: 3,
    };
    for attempt in 1..=10 {
        assert!(policy.delay(attempt, None) <= Duration::from_secs(30));
    }
}

#[test]
fn jitter_stays_inside_the_window() {
    for _ in 0..100 {
        assert!(random_below(7) < 7);
    }
    assert_eq!(random_below(0), 0);
    assert_eq!(random_below(1), 0);
}

/// A provider that fails a given number of times before succeeding, with the
/// attempts counted and the notices kept.
struct Trip {
    failures: Mutex<Vec<Error>>,
    attempts: Cell<u32>,
    notices: Mutex<Vec<RetryNotice>>,
}

impl Trip {
    fn new(failures: Vec<Error>) -> Self {
        Self {
            failures: Mutex::new(failures),
            attempts: Cell::new(0),
            notices: Mutex::new(Vec::new()),
        }
    }

    async fn attempt(&self) -> Result<&'static str> {
        self.attempts.set(self.attempts.get() + 1);
        let mut failures = self.failures.lock().expect("no test poisons the lock");
        if failures.is_empty() {
            return Ok("reply");
        }
        Err(failures.remove(0))
    }

    fn notice(&self, notice: &RetryNotice) {
        self.notices
            .lock()
            .expect("no test poisons the lock")
            .push(notice.clone());
    }

    fn notices(&self) -> Vec<RetryNotice> {
        self.notices
            .lock()
            .expect("no test poisons the lock")
            .clone()
    }
}

fn status(status: u16) -> Error {
    Error::Status {
        status,
        message: "no".to_owned(),
        retry_after_ms: None,
        error_type: None,
        code: None,
        param: None,
    }
}

#[tokio::test]
async fn a_transient_failure_is_retried_until_it_succeeds() {
    let trip = Trip::new(vec![status(503), Error::Connect("refused".into())]);
    let cancel = CancellationToken::new();
    let outcome = attempt_with_retry(
        &RetryPolicy::immediate(),
        &cancel,
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await
    .expect("the third attempt succeeds");
    assert_eq!(outcome, Some("reply"));
    assert_eq!(trip.attempts.get(), 3);
    assert_eq!(trip.notices().len(), 2);
    assert_eq!(trip.notices()[0].attempt, 1);
    assert_eq!(trip.notices()[0].kind().as_str(), ErrorKind::HTTP_STATUS);
    assert_eq!(trip.notices()[0].status(), Some(503));
    assert_eq!(trip.notices()[1].kind().as_str(), ErrorKind::CONNECT);
    assert_eq!(trip.notices()[1].status(), None);
}

#[tokio::test]
async fn a_permanent_failure_is_not_retried() {
    let trip = Trip::new(vec![status(400)]);
    let outcome = attempt_with_retry(
        &RetryPolicy::immediate(),
        &CancellationToken::new(),
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await;
    assert!(matches!(outcome, Err(Error::Status { status: 400, .. })));
    assert_eq!(trip.attempts.get(), 1);
    assert!(trip.notices().is_empty());
}

#[tokio::test]
async fn attempts_are_bounded_and_the_last_error_is_returned() {
    let trip = Trip::new(vec![status(503); 10]);
    let policy = RetryPolicy {
        base: Duration::ZERO,
        max_wait: Duration::ZERO,
        max_attempts: 3,
        ..RetryPolicy::default()
    };
    let outcome = attempt_with_retry(
        &policy,
        &CancellationToken::new(),
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await;
    assert!(matches!(outcome, Err(Error::Status { status: 503, .. })));
    assert_eq!(trip.attempts.get(), 3);
    assert_eq!(trip.notices().len(), 2, "no wait before the last try");
}

#[tokio::test]
async fn a_quota_status_is_permanent_and_not_retried() {
    let trip = Trip::new(vec![Error::Status {
        status: 429,
        message: "quota spent".into(),
        retry_after_ms: Some(0),
        error_type: Some("insufficient_quota".into()),
        code: Some("insufficient_quota".into()),
        param: None,
    }]);
    let outcome = attempt_with_retry(
        &RetryPolicy::immediate(),
        &CancellationToken::new(),
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await;
    assert!(matches!(outcome, Err(Error::Status { status: 429, .. })));
    assert_eq!(trip.attempts.get(), 1);
    assert!(trip.notices().is_empty());
    assert_eq!(error_kind(&status(400)).as_str(), ErrorKind::HTTP_PERMANENT);
}

#[tokio::test]
async fn a_retry_after_over_the_policy_ceiling_fails_without_retrying() {
    let trip = Trip::new(vec![
        Error::Status {
            status: 429,
            message: "later".into(),
            retry_after_ms: Some(120_000),
            error_type: None,
            code: None,
            param: None,
        },
        status(429),
    ]);
    let outcome = attempt_with_retry(
        &RetryPolicy::immediate(),
        &CancellationToken::new(),
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await;
    assert!(matches!(outcome, Err(Error::Status { status: 429, .. })));
    assert_eq!(trip.attempts.get(), 1, "waiting two minutes is not clamped");
    assert!(trip.notices().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_inside_the_ceiling_is_honored() {
    let trip = Trip::new(vec![Error::Status {
        status: 429,
        message: "later".into(),
        retry_after_ms: Some(5_000),
        error_type: None,
        code: None,
        param: None,
    }]);
    let policy = RetryPolicy {
        base: Duration::from_millis(1),
        max_wait: Duration::from_secs(60),
        ..RetryPolicy::default()
    };
    let started = tokio::time::Instant::now();
    let outcome = attempt_with_retry(
        &policy,
        &CancellationToken::new(),
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await
    .expect("the second attempt succeeds");
    assert!(outcome.is_some());
    assert_eq!(trip.notices()[0].retry_in, Duration::from_secs(5));
    assert!(started.elapsed() >= Duration::from_secs(5));
    assert_eq!(trip.notices()[0].kind().as_str(), ErrorKind::HTTP_STATUS);
}

#[tokio::test]
async fn permanent_quota_and_context_length_have_distinct_log_kinds() {
    let quota = Error::Status {
        status: 429,
        message: "quota".into(),
        retry_after_ms: None,
        error_type: Some("insufficient_quota".into()),
        code: None,
        param: None,
    };
    assert!(!quota.is_retryable());
    assert_eq!(error_kind(&quota).as_str(), ErrorKind::HTTP_PERMANENT);
    let context = Error::Status {
        status: 400,
        message: "too long".into(),
        retry_after_ms: None,
        error_type: Some("invalid_request_error".into()),
        code: Some("context_length_exceeded".into()),
        param: Some("messages".into()),
    };
    assert!(context.is_context_length_exceeded());
    assert_eq!(error_kind(&context).as_str(), ErrorKind::CONTEXT_LENGTH);
    assert_eq!(
        error_kind(&Error::Timeout("slow".into())).as_str(),
        ErrorKind::TIMEOUT
    );
}

#[tokio::test]
async fn a_policy_of_one_attempt_never_retries() {
    let trip = Trip::new(vec![status(503)]);
    let policy = RetryPolicy {
        max_attempts: 1,
        ..RetryPolicy::immediate()
    };
    let outcome = attempt_with_retry(
        &policy,
        &CancellationToken::new(),
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await;
    assert!(outcome.is_err());
    assert_eq!(trip.attempts.get(), 1);
}

#[tokio::test(start_paused = true)]
async fn cancelling_while_waiting_returns_no_outcome() {
    let trip = Trip::new(vec![status(503); 5]);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        token.cancel();
    });
    let slow = RetryPolicy {
        base: Duration::from_secs(30),
        max_wait: Duration::from_secs(30),
        ..RetryPolicy::default()
    };
    let outcome = attempt_with_retry(
        &slow,
        &cancel,
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await;
    assert!(matches!(outcome, Ok(None)), "cancellation is not a failure");
    assert_eq!(trip.attempts.get(), 1);
}

#[tokio::test]
async fn a_token_cancelled_before_the_first_attempt_does_nothing() {
    let trip = Trip::new(Vec::new());
    let cancel = CancellationToken::new();
    cancel.cancel();
    let outcome = attempt_with_retry(
        &RetryPolicy::immediate(),
        &cancel,
        || trip.attempt(),
        |_| {},
    )
    .await;
    assert!(matches!(outcome, Ok(None)));
    assert_eq!(trip.attempts.get(), 0);
}

#[test]
fn the_notice_reports_the_wait_in_whole_milliseconds() {
    let notice = RetryNotice {
        attempt: 2,
        error: status(429),
        retry_in: Duration::from_millis(1_500),
    };
    assert_eq!(notice.retry_in_ms(), 1_500);
    assert_eq!(notice.kind().as_str(), "http_status");
}
