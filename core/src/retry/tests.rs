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
        "no single wait passes the ceiling"
    );
    // A hint shorter than the backoff does not shorten it.
    assert_eq!(
        policy.delay_with(4, Some(Duration::from_millis(1)), |upper| upper - 1),
        Duration::from_secs(8)
    );
}

/// The endpoint's hint reaches here as a `Duration` built from whatever
/// the provider parsed, so the largest one it can send must not overflow the
/// arithmetic that compares it with the waits left.
#[tokio::test(start_paused = true)]
async fn a_wait_the_attempts_left_cannot_reach_fails_at_once_and_says_so() {
    for (hint, said) in [
        (1_463_171_000, "16d 22h"),
        (300_001, "5m"),
        (u64::MAX, "213503982334d 14h"),
    ] {
        let trip = Trip::new(vec![limited("usage limit reached.", hint)]);
        let started = tokio::time::Instant::now();
        let outcome = attempt_with_retry(
            &RetryPolicy::default(),
            &CancellationToken::new(),
            || trip.attempt(),
            |notice| trip.notice(notice),
        )
        .await;
        let error = outcome.expect_err("no attempt left would be late enough");
        assert_eq!(
            error.to_string(),
            format!(
                "HTTP 429: usage limit reached. Not retried: the endpoint asked for a wait of {said}."
            )
        );
        assert_eq!(error.retry_after(), Some(Duration::from_millis(hint)));
        assert_eq!(trip.attempts.get(), 1);
        assert!(trip.notices().is_empty());
        assert_eq!(started.elapsed(), Duration::ZERO, "nothing was waited for");
    }
}

/// A limit that resets inside the waits still ahead is ridden out, one ceiling
/// at a time.
#[tokio::test(start_paused = true)]
async fn a_wait_the_attempts_left_can_reach_is_cut_to_the_ceiling_and_retried() {
    let trip = Trip::new(vec![limited("slow down", 300_000)]);
    let outcome = attempt_with_retry(
        &RetryPolicy::default(),
        &CancellationToken::new(),
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await;
    assert!(matches!(outcome, Ok(Some("reply"))));
    assert_eq!(trip.notices()[0].retry_in, Duration::from_secs(60));
}

/// An endpoint that names the same wait every time is given up on when the
/// attempts left stop covering it, not after a last one that had no chance.
#[tokio::test(start_paused = true)]
async fn a_wait_that_never_shrinks_is_given_up_on_when_it_is_out_of_reach() {
    let trip = Trip::new(vec![limited("slow down", 120_000); 10]);
    let outcome = attempt_with_retry(
        &RetryPolicy::default(),
        &CancellationToken::new(),
        || trip.attempt(),
        |notice| trip.notice(notice),
    )
    .await;
    let error = outcome.expect_err("the limit never lifts");
    assert!(
        error
            .to_string()
            .contains("Not retried again: the endpoint asked for a wait of 2m."),
        "{error}"
    );
    assert_eq!(
        trip.attempts.get(),
        5,
        "a sixth would come a minute too early"
    );
}

#[test]
fn a_wait_is_said_in_its_two_largest_units() {
    for (seconds, said) in [
        (0, "0s"),
        (59, "59s"),
        (60, "1m"),
        (61, "1m 1s"),
        (3_600, "1h"),
        (3_661, "1h 1m"),
        (90_061, "1d 1h"),
        (86_460, "1d"),
    ] {
        assert_eq!(wait_label(Duration::from_secs(seconds)), said);
    }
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
        api_error: None,
    }
}

/// A 429 whose endpoint named the wait it wants.
fn limited(message: &str, retry_after_ms: u64) -> Error {
    Error::Status {
        status: 429,
        message: message.to_owned(),
        retry_after_ms: Some(retry_after_ms),
        api_error: None,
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
        api_error: Some(Box::new({
            let mut api_error = servo_agent_plugin_sdk::ApiError::default();
            api_error.kind = Some("insufficient_quota".into());
            api_error.code = Some("insufficient_quota".into());
            api_error.param = None;
            api_error
        })),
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
    assert_eq!(error_kind(&status(400)).as_str(), ErrorKind::HTTP_STATUS);
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_inside_the_ceiling_is_honored() {
    let trip = Trip::new(vec![Error::Status {
        status: 429,
        message: "later".into(),
        retry_after_ms: Some(5_000),
        api_error: None,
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
        api_error: Some(Box::new({
            let mut api_error = servo_agent_plugin_sdk::ApiError::default();
            api_error.kind = Some("insufficient_quota".into());
            api_error.code = None;
            api_error.param = None;
            api_error
        })),
    };
    assert!(!quota.is_retryable());
    assert_eq!(error_kind(&quota).as_str(), ErrorKind::QUOTA);
    let context = Error::Status {
        status: 400,
        message: "too long".into(),
        retry_after_ms: None,
        api_error: Some(Box::new({
            let mut api_error = servo_agent_plugin_sdk::ApiError::default();
            api_error.kind = Some("invalid_request_error".into());
            api_error.code = Some("context_length_exceeded".into());
            api_error.param = Some("messages".into());
            api_error
        })),
    };
    assert!(context.is_context_length());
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
    // The jitter can roll a wait shorter than the cancel below. The endpoint's hint
    // is a floor under it, so the cancel always lands during the first wait.
    let trip = Trip::new(vec![limited("slow down", 30_000); 5]);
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

fn status_with(status: u16, code: Option<&str>) -> Error {
    Error::Status {
        status,
        message: String::new(),
        retry_after_ms: None,
        api_error: code.map(|code| {
            let mut api_error = servo_agent_plugin_sdk::ApiError::default();
            api_error.code = Some(code.to_owned());
            Box::new(api_error)
        }),
    }
}

#[test]
fn a_429_for_an_exhausted_quota_is_logged_as_quota() {
    assert_eq!(
        error_kind(&status_with(429, Some("insufficient_quota"))).as_str(),
        ErrorKind::QUOTA
    );
}

#[test]
fn a_context_length_rejection_is_logged_as_context_length() {
    assert_eq!(
        error_kind(&status_with(400, Some("context_length_exceeded"))).as_str(),
        ErrorKind::CONTEXT_LENGTH
    );
}

/// A provider that did not say what kind of failure it is gets no guess from the
/// status: a 429 is not always a limit that waiting ends.
#[test]
fn a_status_failure_without_a_stated_kind_is_http_status() {
    for error in [
        status_with(429, None),
        status_with(429, Some("rate_limit_exceeded")),
        status_with(400, Some("invalid_value")),
        status_with(503, Some("insufficient_quota")),
    ] {
        assert_eq!(error_kind(&error).as_str(), ErrorKind::HTTP_STATUS);
    }
}

#[test]
fn the_kind_a_provider_stated_is_the_kind_that_is_logged() {
    for kind in [
        ErrorKind::RATE_LIMIT,
        ErrorKind::OVERLOADED,
        ErrorKind::SERVER,
        ErrorKind::INVALID_KEY,
        ErrorKind::INVALID_REQUEST,
        "a_kind_of_a_plugin",
    ] {
        let mut error = status_with(429, Some("odd"));
        let Error::Status {
            api_error: Some(api_error),
            ..
        } = &mut error
        else {
            panic!("a status error with a code");
        };
        api_error.error_kind = Some(ErrorKind::new(kind));
        assert_eq!(error_kind(&error).as_str(), kind);
    }
}

#[test]
fn only_the_thinking_code_says_that_thinking_was_rejected() {
    assert!(status_with(400, Some("invalid_thinking")).is_thinking_rejected());
    assert!(!status_with(400, Some("context_length_exceeded")).is_thinking_rejected());
    assert!(!status_with(400, None).is_thinking_rejected());
    assert!(!Error::Other("invalid_thinking".to_owned()).is_thinking_rejected());
}
