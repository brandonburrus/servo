use super::*;
use crate::client::STREAM_CLOSED;
use crate::config::DEFAULT_CALL_TIMEOUT;
use crate::error::Kind;
use crate::testing::store::MemoryStore;
use crate::testing::{Fake, Step, entry, entry_with_env, eventually, resolved, shadowed};
use rmcp::model::{ContentBlock, CreateTaskResult, ErrorCode, ErrorData};
use serde_json::{Value, json};
use servo_agent_plugin_sdk::host::SecretsSlot;
use servo_agent_plugin_sdk::{ConfigScope, ExecChild, Executor, ExecutorInfo, SpawnSpec};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::time::Instant;

const USER_FILE: &str = "/home/me/.servo/config.json";

/// A server over `fake`, with retry delays too short to wait for.
fn server(fake: &Arc<Fake>) -> Server {
    Server::new(
        entry("fixture", ConfigScope::User, USER_FILE),
        SecretsHandle::new(),
        fake.clone(),
    )
    .with_delays(vec![Duration::from_millis(1); 3])
    .with_failure_cache(Duration::ZERO)
}

fn arguments(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

fn text_of(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect()
}

fn handle_with(store: MemoryStore) -> SecretsHandle {
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    slot.provide(Some(Arc::new(store)));
    handle
}

fn sources(pairs: &[(&str, ValueSource)]) -> BTreeMap<String, ValueSource> {
    pairs
        .iter()
        .map(|(key, source)| ((*key).to_owned(), source.clone()))
        .collect()
}

#[tokio::test]
async fn a_server_connects_on_first_use_and_lists_its_tools() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    assert_eq!(fake.attempts(), 0, "nothing connects before it is asked to");

    let tools = server.tools().await.expect("lists its tools");

    assert_eq!(fake.attempts(), 1);
    let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    for expected in ["echo", "add", "fail", "slow", "grow"] {
        assert!(names.contains(&expected), "{expected} is listed: {names:?}");
    }
}

/// Says whether the project is held, and starts nothing.
struct Holds(Arc<AtomicBool>);

impl Executor for Holds {
    fn id(&self) -> &'static str {
        "test"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "test")
    }

    fn is_held(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn spawn(&self, _: SpawnSpec) -> servo_agent_plugin_sdk::Result<Box<dyn ExecChild>> {
        unreachable!("the fake starts the server")
    }
}

#[tokio::test]
async fn only_a_server_that_was_started_held_starts_again_after_the_hold() {
    let fake = Arc::new(Fake::serving());
    let held = Arc::new(AtomicBool::new(false));
    let mut server = server(&fake);
    server.entry.outside = false;
    let executor: Arc<dyn Executor> = Arc::new(Holds(Arc::clone(&held)));
    let confinement = Confinement::new(executor, Vec::new());
    server
        .place
        .set(Arc::new(move || Some(confinement.clone())));
    let up = |attempts| {
        let (server, fake) = (&server, &fake);
        async move {
            server.tools().await.expect("lists its tools");
            assert_eq!(fake.attempts(), attempts);
        }
    };

    up(1).await;
    held.store(true, Ordering::SeqCst);
    up(1).await;
    held.store(false, Ordering::SeqCst);
    up(1).await;

    server.shutdown().await;
    held.store(true, Ordering::SeqCst);
    up(2).await;
    up(2).await;
    held.store(false, Ordering::SeqCst);
    up(3).await;
    up(3).await;
}

#[tokio::test]
async fn the_tool_list_is_fetched_once_per_connection() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);

    let line = server.ready().await.expect("is up");
    eventually("the server tells of changes", || async {
        line.stale.tells_of_tools.load(Ordering::SeqCst)
    })
    .await;

    let first = server.tools().await.expect("lists");
    let second = server.tools().await.expect("lists again");

    assert!(
        Arc::ptr_eq(&first, &second),
        "the second listing is the cached one"
    );
    assert_eq!(fake.attempts(), 1, "and it did not connect again");
}

#[tokio::test]
async fn the_tool_list_is_fetched_again_after_the_server_says_it_changed() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    let before = server.tools().await.expect("lists");
    assert!(!before.iter().any(|tool| tool.name == "grown"));

    server
        .call("grow", serde_json::Map::new())
        .await
        .expect("grows");

    // The notification is handled on the client's own task, a moment after the reply.
    eventually("the refreshed list shows the new tool", || async {
        let tools = server.tools().await.expect("lists");
        tools.iter().any(|tool| tool.name == "grown")
    })
    .await;
    let after = server.tools().await.expect("lists");
    let again = server.tools().await.expect("lists");
    assert!(
        Arc::ptr_eq(&after, &again),
        "the refreshed list is cached in turn"
    );
    assert_eq!(fake.attempts(), 1, "a refresh is not a reconnection");
}

#[tokio::test]
async fn a_server_with_a_hundred_tools_lists_them_all_and_calls_one() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    let before = server.tools().await.expect("lists");
    assert!(!before.iter().any(|tool| tool.name.starts_with("bulk-")));

    server
        .call("many", serde_json::Map::new())
        .await
        .expect("adds the bulk tools");
    eventually("all hundred tools are listed", || async {
        let listed = server.tools().await.expect("lists");
        (0..100).all(|index| {
            listed
                .iter()
                .any(|tool| tool.name == format!("bulk-{index:03}"))
        })
    })
    .await;

    let tools = server.tools().await.expect("lists");
    assert_eq!(
        tools
            .iter()
            .filter(|tool| tool.name.starts_with("bulk-"))
            .count(),
        100
    );
    let result = server
        .call("bulk-099", serde_json::Map::new())
        .await
        .expect("calls one of the later tools");
    assert_eq!(text_of(&result), "bulk-099");
    assert_eq!(fake.attempts(), 1, "listing and calling use one connection");
}

#[tokio::test]
async fn a_call_returns_what_the_tool_returned() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);

    let result = server
        .call("echo", arguments(json!({ "text": "hello" })))
        .await
        .expect("calls");

    assert_eq!(text_of(&result), "hello");
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn a_tool_level_error_is_a_result_and_not_a_failure() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);

    let result = server
        .call("fail", serde_json::Map::new())
        .await
        .expect("the call itself succeeds");

    assert_eq!(result.is_error, Some(true));
    assert_eq!(text_of(&result), "the fixture failed on purpose");
}

#[tokio::test]
async fn a_json_rpc_error_names_the_server_and_leaves_the_connection_usable() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);

    let error = server
        .call("echo", serde_json::Map::new())
        .await
        .expect_err("the server refuses a call without its argument");

    assert_eq!(error.kind(), Kind::Request);
    assert!(
        error.problem().starts_with("mcp server fixture: "),
        "{}",
        error.problem()
    );
    assert!(
        error.problem().contains("`text` is required"),
        "{}",
        error.problem()
    );
    let result = server
        .call("echo", arguments(json!({ "text": "still here" })))
        .await
        .expect("the same connection answers the next call");
    assert_eq!(text_of(&result), "still here");
    assert_eq!(
        fake.attempts(),
        1,
        "an error from the server is not a reason to reconnect"
    );
}

#[tokio::test]
async fn an_input_required_response_is_an_actionable_failure_and_keeps_the_connection() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);

    let error = server
        .call("ask", serde_json::Map::new())
        .await
        .expect_err("the call did not complete");

    assert_eq!(error.kind(), Kind::Request);
    assert!(
        error.problem().contains("requires more input"),
        "{}",
        error.problem()
    );
    assert!(error.problem().contains("roots ×1"), "{}", error.problem());
    assert!(
        !error.problem().contains("unexpected response"),
        "{}",
        error.problem()
    );
    let result = server
        .call("echo", arguments(json!({ "text": "still here" })))
        .await
        .expect("the same connection answers the next call");
    assert_eq!(text_of(&result), "still here");
    assert_eq!(fake.attempts(), 1, "the incomplete call is not replayed");
}

#[test]
fn a_task_response_is_an_actionable_failure() {
    let task = Task::new("async-7", TaskStatus::Working, "now", "now").with_poll_interval_ms(1000);
    let response = CallToolResponse::Task(CreateTaskResult::new(task));
    let error = interpret_call_response("fixture", "task", response)
        .expect_err("the call produced no result");

    assert_eq!(error.kind(), Kind::Request);
    assert!(
        error.problem().contains("asynchronous task"),
        "{}",
        error.problem()
    );
    assert!(error.problem().contains("async-7"), "{}", error.problem());
    assert!(error.problem().contains("working"), "{}", error.problem());
    assert!(
        !error.problem().contains("unexpected response"),
        "{}",
        error.problem()
    );
}

#[tokio::test]
async fn calling_a_tool_the_server_does_not_have_is_a_request_failure() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);

    let error = server
        .call("nope", serde_json::Map::new())
        .await
        .expect_err("unknown");

    assert_eq!(error.kind(), Kind::Request);
    assert!(
        error.problem().contains("unknown tool `nope`"),
        "{}",
        error.problem()
    );
}

#[tokio::test]
async fn status_reports_a_ready_server_with_its_tool_count() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    let count = server.tools().await.expect("lists").len();

    assert_eq!(server.status().await, Status::Ready { tools: count });
}

#[tokio::test]
async fn status_reports_a_server_that_cannot_start_as_failed_with_the_reason() {
    let fake = Arc::new(Fake::scripted([Step::Refuse { retry: false }]));
    let server = server(&fake);

    assert_eq!(
        server.status().await,
        Status::Failed(
            "mcp server fixture could not be reached: the fixture refused to start".to_owned()
        )
    );
}

#[tokio::test]
async fn status_reports_a_server_that_wants_a_login_as_needing_one() {
    let fake = Arc::new(Fake::scripted([Step::NeedsLogin]));
    let server = server(&fake);

    assert_eq!(server.status().await, Status::NeedsLogin);
}

#[tokio::test]
async fn an_unapproved_project_server_never_starts_and_reports_how_to_approve_it() {
    let fake = Arc::new(Fake::serving());
    let mut entry = entry("fixture", ConfigScope::Project, "/repo/.servo.json");
    entry.approved = false;
    let server = Server::new(entry, SecretsHandle::new(), fake.clone());
    let unapproved = McpError::needs_approval("fixture");

    for result in [
        server.tools().await.map(|_| ()),
        server.call("echo", arguments(json!({}))).await.map(|_| ()),
    ] {
        let error = result.expect_err("refused");
        assert_eq!(error.kind(), Kind::NeedsApproval);
        assert_eq!(error.problem(), unapproved.problem());
        assert!(error.hint().contains("servo mcp approve fixture"));
    }
    assert_eq!(server.status().await, Status::NeedsApproval);
    assert_eq!(
        fake.attempts(),
        0,
        "an unapproved definition is never started"
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_start_is_retried_after_half_a_second_a_second_and_two_seconds() {
    let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 3]));
    let server = Server::new(
        entry("fixture", ConfigScope::User, USER_FILE),
        SecretsHandle::new(),
        fake.clone(),
    );

    server.tools().await.expect("the fourth start serves");

    let starts = fake.started_at();
    assert_eq!(starts.len(), 4);
    let waited: Vec<Duration> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(
        waited,
        [
            Duration::from_millis(500),
            Duration::from_secs(1),
            Duration::from_secs(2)
        ]
    );
}

#[tokio::test]
async fn a_retry_that_succeeds_after_failures_gives_a_working_connection() {
    let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 2]));
    let server = server(&fake);

    let result = server
        .call("echo", arguments(json!({ "text": "up" })))
        .await
        .expect("the third start serves");

    assert_eq!(text_of(&result), "up");
    assert_eq!(fake.attempts(), 3);
}

#[tokio::test]
async fn retrying_stops_when_the_delays_run_out() {
    let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 10]));
    let server = server(&fake);

    let error = server.tools().await.expect_err("never comes up");

    assert_eq!(fake.attempts(), 4, "one start and three retries");
    assert_eq!(error.kind(), Kind::Connect);
}

#[tokio::test(start_paused = true)]
async fn concurrent_callers_share_one_attempt_and_a_cached_failure() {
    let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 4]));
    let server = server(&fake).with_failure_cache(FAILURE_CACHE);

    let (first, second, third) = tokio::join!(server.tools(), server.tools(), server.tools());
    for result in [first, second, third] {
        let error = result.expect_err("the server is blackholed");
        assert_eq!(error.kind(), Kind::Connect);
    }
    assert_eq!(
        fake.attempts(),
        4,
        "the three callers shared one retry cycle"
    );

    let cached = server
        .tools()
        .await
        .expect_err("a failure is remembered briefly");
    assert_eq!(cached.kind(), Kind::Connect);
    assert_eq!(fake.attempts(), 4, "the cached failure was not retried");

    tokio::time::advance(FAILURE_CACHE).await;
    let tools = server
        .tools()
        .await
        .expect("the cache expires and the next attempt starts a server");
    assert!(!tools.is_empty());
    assert_eq!(fake.attempts(), 5);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_connection_attempt_releases_the_next_caller() {
    let fake = Arc::new(Fake::scripted([Step::Hang, Step::Serve]));
    let server = Arc::new(server(&fake));
    let first = tokio::spawn({
        let server = Arc::clone(&server);
        async move { server.tools().await }
    });
    eventually("the hanging attempt has begun", || async {
        fake.attempts() == 1
    })
    .await;

    first.abort();
    let _ = first.await;
    let tools = server
        .tools()
        .await
        .expect("the next caller takes over after cancellation");

    assert!(!tools.is_empty());
    assert_eq!(fake.attempts(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_connection_attempt_is_bounded() {
    let fake = Arc::new(Fake::scripted([Step::Hang]));
    let server = server(&fake);
    let started = Instant::now();

    let error = server
        .tools()
        .await
        .expect_err("a hanging start eventually fails");

    assert_eq!(error.kind(), Kind::Connect);
    assert!(
        error.problem().contains("took longer than 75 seconds"),
        "{}",
        error.problem()
    );
    assert!(
        started.elapsed() >= CONNECT_BUDGET,
        "{:?}",
        started.elapsed()
    );
    assert!(started.elapsed() < CONNECT_BUDGET + Duration::from_secs(1));
    assert_eq!(fake.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn shutdown_cancels_an_attempt_in_progress_without_waiting_for_the_lock() {
    let fake = Arc::new(Fake::scripted([Step::Hang, Step::Serve]));
    let server = Arc::new(server(&fake));
    let connecting = tokio::spawn({
        let server = Arc::clone(&server);
        async move { server.tools().await }
    });
    eventually("the hanging attempt has begun", || async {
        fake.attempts() == 1
    })
    .await;
    let started = Instant::now();

    server.shutdown().await;
    let error = connecting
        .await
        .expect("the attempting task did not panic")
        .expect_err("shutdown cancels the attempt");

    assert_eq!(error.kind(), Kind::Connect);
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "shutdown waited {:?} for an attempt that it cancels",
        started.elapsed()
    );
    assert_eq!(fake.attempts(), 1, "the cancelled attempt never came back");
    let tools = server
        .tools()
        .await
        .expect("a request after shutdown connects afresh");
    assert!(!tools.is_empty());
    assert_eq!(fake.attempts(), 2);
}

#[tokio::test(start_paused = true)]
async fn shutdown_ends_a_call_that_is_in_flight_without_waiting_for_its_timeout() {
    let fake = Arc::new(Fake::serving());
    let server = Arc::new(server(&fake));
    server.tools().await.expect("connects");
    let calling = tokio::spawn({
        let server = Arc::clone(&server);
        async move {
            server
                .call("slow", arguments(json!({ "ms": 300_000 })))
                .await
        }
    });
    tokio::task::yield_now().await;
    let started = Instant::now();

    server.shutdown().await;
    let error = calling
        .await
        .expect("the calling task did not panic")
        .expect_err("shutdown closes the connection");
    assert_eq!(error.kind(), Kind::Request);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(fake.attempts(), 1);
}

#[tokio::test]
async fn a_failure_retrying_cannot_change_is_not_retried() {
    let fake = Arc::new(Fake::scripted([Step::Refuse { retry: false }; 10]));
    let server = server(&fake);

    let error = server.tools().await.expect_err("is refused");

    assert_eq!(fake.attempts(), 1);
    assert_eq!(error.kind(), Kind::Connect);
}

#[tokio::test]
async fn a_server_that_wants_a_login_is_not_retried() {
    let fake = Arc::new(Fake::scripted([Step::NeedsLogin; 10]));
    let server = server(&fake);

    let error = server.tools().await.expect_err("needs a login");

    assert_eq!(fake.attempts(), 1);
    assert_eq!(error.kind(), Kind::NeedsLogin);
}

#[tokio::test]
async fn with_no_delays_a_failed_start_is_reported_at_once() {
    let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 10]));
    let server = server(&fake).with_delays(Vec::new());

    server.tools().await.expect_err("is refused");

    assert_eq!(fake.attempts(), 1);
}

#[tokio::test]
async fn a_server_that_recovers_is_picked_up_by_the_next_request() {
    let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 4]));
    let server = server(&fake);
    server.tools().await.expect_err("the first cycle fails");
    assert_eq!(fake.attempts(), 4);

    let tools = server
        .tools()
        .await
        .expect("the next cycle starts afresh and serves");

    assert!(!tools.is_empty());
    assert_eq!(fake.attempts(), 5);
}

#[tokio::test]
async fn a_call_on_a_connection_that_closed_fails_once_and_the_next_call_reconnects() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("connects");
    fake.hang_up();

    let error = server
        .call("echo", arguments(json!({ "text": "lost" })))
        .await
        .expect_err("the connection is gone");

    assert_eq!(error.kind(), Kind::Request);
    assert!(
        error
            .problem()
            .contains("the connection closed during the request"),
        "{}",
        error.problem()
    );
    assert_eq!(
        fake.attempts(),
        1,
        "the failed call was not repeated on a new connection"
    );
    let result = server
        .call("echo", arguments(json!({ "text": "back" })))
        .await
        .expect("the next call reconnects");
    assert_eq!(text_of(&result), "back");
    assert_eq!(fake.attempts(), 2);
}

// The server drains the call it will never answer for two seconds before it hangs
// up, which a paused clock skips.
#[tokio::test(start_paused = true)]
async fn a_server_that_goes_away_mid_call_is_not_asked_the_same_call_again() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);

    let error = server
        .call("die", serde_json::Map::new())
        .await
        .expect_err("the server never answers");

    assert!(
        error
            .problem()
            .contains("run the command again to reconnect"),
        "{}",
        error.problem()
    );
    assert_eq!(fake.dies(), 1);
    assert_eq!(fake.attempts(), 1);
    let result = server
        .call("echo", arguments(json!({ "text": "next" })))
        .await
        .expect("reconnects");
    assert_eq!(text_of(&result), "next");
    assert_eq!(fake.dies(), 1, "the call that died was not repeated");
    assert_eq!(fake.attempts(), 2);
}

#[tokio::test(start_paused = true)]
async fn concurrent_in_flight_failures_do_not_replay_and_the_next_call_reconnects() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("connects");

    let (slow, dying) = tokio::join!(
        server.call("slow", arguments(json!({ "ms": 300_000 }))),
        async {
            tokio::task::yield_now().await;
            server.call("die", serde_json::Map::new()).await
        },
    );

    for (result, name) in [(slow, "slow"), (dying, "die")] {
        let error = result.expect_err("the connection goes away");
        assert!(
            error
                .problem()
                .contains("run the command again to reconnect"),
            "the {name} call was not replayed: {}",
            error.problem()
        );
    }
    assert_eq!(fake.dies(), 1);
    assert_eq!(
        fake.attempts(),
        1,
        "neither failed call started a connection"
    );
    let result = server
        .call("echo", arguments(json!({ "text": "next" })))
        .await
        .expect("reconnects");
    assert_eq!(text_of(&result), "next");
    assert_eq!(fake.dies(), 1);
    assert_eq!(fake.attempts(), 2);
}

/// [`server`], with the entry's own call timeout.
fn server_with_timeout(fake: &Arc<Fake>, seconds: u64) -> Server {
    let mut entry = entry("fixture", ConfigScope::User, USER_FILE);
    entry.def.timeout_s = Some(seconds);
    Server::new(entry, SecretsHandle::new(), fake.clone()).with_delays(Vec::new())
}

#[tokio::test(start_paused = true)]
async fn a_shorter_call_timeout_drops_the_call_at_the_configured_time() {
    let fake = Arc::new(Fake::serving());
    let server = server_with_timeout(&fake, 5);
    server.tools().await.expect("connects");
    let started = Instant::now();

    let error = server
        .call("slow", arguments(json!({ "ms": 10_000 })))
        .await
        .expect_err("the call times out");

    assert!(
        error.problem().contains("took longer than 5 seconds"),
        "{}",
        error.problem()
    );
    assert!(started.elapsed() >= Duration::from_secs(5));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn a_longer_call_timeout_lets_a_call_past_two_minutes_finish() {
    let fake = Arc::new(Fake::serving());
    let server = server_with_timeout(&fake, 600);
    server.tools().await.expect("connects");
    let started = Instant::now();

    server
        .call("slow", arguments(json!({ "ms": 300_000 })))
        .await
        .expect("the call finishes inside its timeout");

    assert!(started.elapsed() >= Duration::from_secs(300));
}

#[tokio::test(start_paused = true)]
async fn a_call_that_takes_longer_than_two_minutes_drops_its_connection_and_is_not_replayed() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("connects");
    let started = Instant::now();

    let error = server
        .call("slow", arguments(json!({ "ms": 300_000 })))
        .await
        .expect_err("the call times out");

    assert_eq!(error.kind(), Kind::Request);
    assert!(
            error.problem().contains(
                "calling tool slow took longer than 120 seconds; the connection was dropped; run the command again to reconnect"
            ),
            "{}",
            error.problem()
        );
    assert!(
        started.elapsed() >= DEFAULT_CALL_TIMEOUT,
        "{:?}",
        started.elapsed()
    );
    assert_eq!(fake.attempts(), 1, "the call was not repeated");
    let result = server
        .call("echo", arguments(json!({ "text": "next" })))
        .await
        .expect("reconnects");
    assert_eq!(text_of(&result), "next");
    assert_eq!(fake.attempts(), 2);
}

#[tokio::test]
async fn a_listing_after_the_connection_closed_reconnects_instead_of_serving_a_dead_list() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("connects");
    fake.hang_up();
    eventually("the server side has ended", || async { fake.open() == 0 }).await;
    // The client's own task notices the end of the stream a moment after the server's.
    tokio::time::sleep(Duration::from_millis(50)).await;

    server.tools().await.expect("lists");

    assert_eq!(
        fake.attempts(),
        2,
        "a closed connection is dropped and made again"
    );
}

#[tokio::test]
async fn a_stale_failure_does_not_tear_down_a_fresh_connection() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server
        .call("echo", arguments(json!({ "text": "first" })))
        .await
        .expect("connects");
    let (client, _) = fake
        .serve("fixture", Arc::<Stale>::default(), Arc::default())
        .await
        .expect("serves");
    {
        let mut state = server.state.lock().await;
        assert!(state.live(1).is_some());
        state.next_generation = 2;
        state.link = Link::Up(Live {
            generation: 2,
            client,
            stale: Arc::<Stale>::default(),
            busy: Arc::default(),
            tools: Some(Kept {
                tools: Arc::default(),
                until: None,
            }),
            following: JoinSet::new(),
            stderr: None,
        });
    }
    let kept = async || {
        let mut state = server.state.lock().await;
        state.live(2).is_some_and(|live| live.tools.is_some())
    };
    let told = |text: &'static str| ServiceError::McpError(ErrorData::internal_error(text, None));

    let error = server.broken(1, ServiceError::TransportClosed).await;
    assert!(
        error
            .problem()
            .contains("the connection closed during the request")
    );
    assert!(kept().await);
    let error = server.broken(1, told("a stale request failed")).await;
    assert!(error.problem().contains("a stale request failed"));
    assert!(kept().await);
    let error = server.broken(2, told("an ordinary server error")).await;
    assert!(error.problem().contains("an ordinary server error"));
    assert!(kept().await);

    let closed = ErrorData::new(
        ErrorCode::INTERNAL_ERROR,
        STREAM_CLOSED,
        Some(json!({ "io.modelcontextprotocol/transportClosed": 7_u64 })),
    );
    let error = server.broken(2, ServiceError::McpError(closed)).await;
    assert!(
        error
            .problem()
            .contains("the connection closed during the request")
    );
    assert!(matches!(server.state.lock().await.link, Link::Down));
}

#[tokio::test(start_paused = true)]
async fn calls_to_one_server_overlap() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("connects");
    let started = Instant::now();

    let (first, second) = tokio::join!(
        server.call("slow", arguments(json!({ "ms": 1000 }))),
        server.call("slow", arguments(json!({ "ms": 1000 }))),
    );

    first.expect("the first finishes");
    second.expect("the second finishes");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "two one-second calls took {:?}, so they ran one after the other",
        started.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_listing_is_not_held_up_by_a_call_in_flight() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("connects");
    let started = Instant::now();

    let (call_done, listing_done) = tokio::join!(
        async {
            server
                .call("slow", arguments(json!({ "ms": 1000 })))
                .await
                .expect("finishes");
            started.elapsed()
        },
        async {
            server.tools().await.expect("lists");
            started.elapsed()
        },
    );

    assert!(call_done >= Duration::from_secs(1));
    assert!(
        listing_done < Duration::from_millis(500),
        "the listing waited {listing_done:?}"
    );
}

#[tokio::test]
async fn shutting_down_closes_the_connection_and_the_next_call_makes_a_new_one() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("connects");
    assert_eq!(fake.open(), 1);

    server.shutdown().await;

    eventually("the server side saw the close", || async {
        fake.open() == 0
    })
    .await;
    let result = server
        .call("echo", arguments(json!({ "text": "again" })))
        .await
        .expect("reconnects");
    assert_eq!(text_of(&result), "again");
    assert_eq!(fake.attempts(), 2);
}

#[tokio::test]
async fn shutting_down_a_server_that_never_connected_does_nothing() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);

    server.shutdown().await;

    assert_eq!(fake.attempts(), 0);
    server
        .tools()
        .await
        .expect("it can still connect afterwards");
}

#[tokio::test(start_paused = true)]
async fn shutting_down_does_not_wait_out_a_connection_attempt_in_progress() {
    let fake = Arc::new(Fake::scripted([Step::Hang]));
    let server = Arc::new(server(&fake));
    let connecting = tokio::spawn({
        let server = Arc::clone(&server);
        async move { server.tools().await }
    });
    eventually("the attempt has begun", || async { fake.attempts() == 1 }).await;
    let started = Instant::now();

    server.shutdown().await;

    assert!(
        started.elapsed() <= Duration::from_secs(2),
        "shutdown waited {:?} for a start that never ends",
        started.elapsed()
    );
    connecting.abort();
}

#[tokio::test]
async fn the_handle_given_at_registration_resolves_secrets_when_it_is_filled_later() {
    let fake = Arc::new(Fake::serving());
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    let entry = entry_with_env(
        "fixture",
        ConfigScope::User,
        USER_FILE,
        sources(&[("TOKEN", ValueSource::Secret("fixture-token".into()))]),
    );
    let server = Server::new(entry, handle.clone(), fake.clone());
    slot.provide(Some(Arc::new(
        MemoryStore::new().with("fixture-token", "s3cret"),
    )));

    server.tools().await.expect("connects");

    assert_eq!(
        fake.resolved_envs(),
        vec![vec![("TOKEN".to_owned(), "s3cret".to_owned())]]
    );
}

#[tokio::test]
async fn plain_values_resolve_to_themselves_without_a_secret_store() {
    let values = sources(&[
        ("B", ValueSource::Plain("two".into())),
        ("A", ValueSource::Plain("one".into())),
    ]);

    let resolved = resolve("fixture", &values, &SecretsHandle::new())
        .await
        .expect("resolves");

    assert_eq!(
        resolved,
        [
            ("A".to_owned(), "one".to_owned()),
            ("B".to_owned(), "two".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_secret_reference_resolves_to_the_stored_value() {
    let handle = handle_with(MemoryStore::new().with("github-pat", "ghp_abc"));
    let values = sources(&[
        ("MODE", ValueSource::Plain("ro".into())),
        ("TOKEN", ValueSource::Secret("github-pat".into())),
    ]);

    let resolved = resolve("github", &values, &handle).await.expect("resolves");

    assert_eq!(
        resolved,
        [
            ("MODE".to_owned(), "ro".to_owned()),
            ("TOKEN".to_owned(), "ghp_abc".to_owned())
        ]
    );
}

#[tokio::test]
async fn nothing_to_resolve_is_an_empty_list() {
    let resolved = resolve("fixture", &BTreeMap::new(), &SecretsHandle::new())
        .await
        .expect("resolves");

    assert!(resolved.is_empty());
}

#[tokio::test]
async fn an_empty_secret_value_resolves_to_an_empty_string() {
    let handle = handle_with(MemoryStore::new().with("blank", ""));
    let values = sources(&[("TOKEN", ValueSource::Secret("blank".into()))]);

    let resolved = resolve("fixture", &values, &handle)
        .await
        .expect("resolves");

    assert_eq!(resolved, [("TOKEN".to_owned(), String::new())]);
}

#[tokio::test]
async fn a_secret_that_is_not_stored_fails_naming_it_and_the_command_that_stores_it() {
    let handle = handle_with(MemoryStore::new());
    let values = sources(&[("TOKEN", ValueSource::Secret("github-pat".into()))]);

    let error = resolve("github", &values, &handle)
        .await
        .expect_err("is missing");

    assert_eq!(error.kind(), Kind::MissingSecret);
    assert!(error.problem().contains("github") && error.problem().contains("github-pat"));
    assert!(error.hint().contains("servo secret set github-pat"));
}

#[tokio::test]
async fn a_secret_reference_in_a_build_without_a_store_fails_saying_so() {
    let values = sources(&[("TOKEN", ValueSource::Secret("github-pat".into()))]);

    for handle in [SecretsHandle::default(), {
        let slot = SecretsSlot::new();
        slot.provide(None);
        slot.handle()
    }] {
        let error = resolve("github", &values, &handle)
            .await
            .expect_err("has no store");

        assert_eq!(error.kind(), Kind::MissingSecret);
        assert!(
            error.problem().contains("no secret store"),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains("secrets plugin"));
    }
}

#[tokio::test]
async fn a_store_that_fails_to_read_fails_the_connection_with_its_reason() {
    let handle = handle_with(MemoryStore::broken("the keychain is locked"));
    let values = sources(&[("TOKEN", ValueSource::Secret("github-pat".into()))]);

    let error = resolve("github", &values, &handle)
        .await
        .expect_err("cannot read");

    assert_eq!(error.kind(), Kind::Connect);
    assert!(
        error.problem().contains("the keychain is locked"),
        "{}",
        error.problem()
    );
}

#[tokio::test]
async fn a_missing_secret_fails_the_start_without_a_retry() {
    let fake = Arc::new(Fake::serving());
    let entry = entry_with_env(
        "fixture",
        ConfigScope::User,
        USER_FILE,
        sources(&[("TOKEN", ValueSource::Secret("absent".into()))]),
    );
    let server = Server::new(entry, handle_with(MemoryStore::new()), fake.clone());

    let error = server.tools().await.expect_err("cannot resolve");

    assert_eq!(error.kind(), Kind::MissingSecret);
    assert_eq!(
        fake.attempts(),
        1,
        "a secret that is not stored will not appear by waiting"
    );
}

#[tokio::test(start_paused = true)]
async fn a_listing_that_never_answers_fails_after_a_minute_naming_the_server() {
    let fake = Arc::new(Fake::serving());
    fake.stall_listing(true);
    let server = server(&fake);
    let started = Instant::now();

    let error = server.tools().await.expect_err("the server never lists");

    assert_eq!(error.kind(), Kind::Request);
    assert!(
        error
            .problem()
            .starts_with("mcp server fixture: listing its tools took too long"),
        "{}",
        error.problem()
    );
    assert!(
        started.elapsed() >= Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
    assert!(
        started.elapsed() < Duration::from_secs(61),
        "{:?}",
        started.elapsed()
    );
    assert!(
        error.problem().contains("the connection was dropped"),
        "{}",
        error.problem()
    );
    fake.stall_listing(false);
    let tools = server.tools().await.expect("reconnects");
    assert!(!tools.is_empty());
    assert_eq!(fake.attempts(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_stalled_listing_does_not_hold_up_a_call_and_timeout_drops_only_that_connection() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server
        .call("echo", arguments(json!({ "text": "connected" })))
        .await
        .expect("connects");
    fake.stall_listing(true);
    let started = Instant::now();

    let (listing, called) = tokio::join!(server.tools(), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        tokio::time::timeout(
            Duration::from_secs(1),
            server.call("echo", arguments(json!({ "text": "during" }))),
        )
        .await
        .expect("the call does not wait for the listing")
        .expect("the call succeeds")
    },);

    let error = listing.expect_err("the listing times out");
    assert!(error.problem().contains("listing its tools took too long"));
    assert_eq!(text_of(&called), "during");
    assert!(started.elapsed() >= LIST_TIMEOUT, "{:?}", started.elapsed());
    fake.stall_listing(false);
    server.tools().await.expect("the next listing reconnects");
    assert_eq!(fake.attempts(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_closes_during_a_listing_is_dropped_and_the_next_listing_reconnects() {
    let fake = Arc::new(Fake::serving());
    fake.stall_listing(true);
    let server = server(&fake);

    let (listing, ()) = tokio::join!(server.tools(), async {
        eventually("the server was asked to list", || async {
            fake.attempts() == 1
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        fake.hang_up();
    });

    let error = listing.expect_err("the connection closed under the listing");
    assert!(
        error
            .problem()
            .contains("the connection closed during the request"),
        "{}",
        error.problem()
    );
    fake.stall_listing(false);
    let tools = server.tools().await.expect("the next listing reconnects");
    assert!(!tools.is_empty());
    assert_eq!(fake.attempts(), 2);
}

fn connections(names: &[&str], fake: &Arc<Fake>) -> Connections {
    Connections::new(resolved(names), &SecretsHandle::new(), fake.clone())
}

fn eager_connections(names: &[&str], fake: &Arc<Fake>) -> Connections {
    let mut resolved = resolved(names);
    for entry in resolved.servers.values_mut() {
        entry.def.start = crate::config::Start::Eager;
    }
    Connections::new(resolved, &SecretsHandle::new(), fake.clone())
}

#[tokio::test]
async fn connections_hold_one_server_per_name_in_name_order() {
    let fake = Arc::new(Fake::serving());
    let mut resolved = resolved(&["zulu", "alpha"]);
    resolved.shadowed.push(shadowed(
        "alpha",
        ConfigScope::User,
        USER_FILE,
        "/repo/.servo.json",
    ));
    let connections = Connections::new(resolved, &SecretsHandle::new(), fake.clone());

    let names: Vec<&str> = connections.servers().map(|server| server.name()).collect();

    assert_eq!(names, ["alpha", "zulu"]);
    assert!(connections.get("alpha").is_some());
    assert!(connections.get("nope").is_none());
}

#[tokio::test]
async fn servers_start_where_the_session_is_and_else_where_the_first_caller_was() {
    let connections = connections(&[], &Arc::new(Fake::serving()));
    assert!(!connections.knows_cwd());
    let here = std::env::current_dir().expect("a folder");
    assert_eq!(
        connections.place.folder(),
        here,
        "a guess until it is known"
    );
    assert!(!connections.knows_cwd(), "which settles nothing");

    connections.called_from(Path::new("/caller"));
    connections.called_from(Path::new("/other"));
    assert!(connections.knows_cwd());
    assert_eq!(connections.place.folder(), Path::new("/caller"));

    connections.set_cwd(Path::new("/session"));
    connections.set_cwd(Path::new("/second"));
    assert_eq!(connections.place.folder(), Path::new("/session"));
}

#[tokio::test]
async fn warming_starts_every_server_in_the_background_in_the_given_directory() {
    let fake = Arc::new(Fake::serving());
    let connections = eager_connections(&["alpha", "beta"], &fake);

    connections.set_cwd(Path::new("/session"));
    connections.warm();

    eventually("both servers were started", || async { fake.open() == 2 }).await;
    assert_eq!(fake.attempts(), 2);
    assert_eq!(
        fake.cwds(),
        [
            PathBuf::from("/home/me/.servo"),
            PathBuf::from("/home/me/.servo")
        ],
        "user-scope servers warm in their neutral directory, not the session directory"
    );
}

#[tokio::test]
async fn warming_does_not_fail_when_a_server_will_not_start() {
    let fake = Arc::new(Fake::serving().with_server("beta", Step::Refuse { retry: false }));
    let connections = eager_connections(&["alpha", "beta"], &fake);

    connections.warm();

    eventually("both servers were tried", || async { fake.attempts() == 2 }).await;
    eventually("the healthy server is up", || async { fake.open() == 1 }).await;
}

#[tokio::test]
async fn warming_skips_unapproved_project_servers() {
    let fake = Arc::new(Fake::serving());
    let mut resolved = resolved(&["alpha", "beta"]);
    for entry in resolved.servers.values_mut() {
        entry.def.start = crate::config::Start::Eager;
    }
    resolved.servers.get_mut("alpha").expect("alpha").approved = false;
    let connections = Connections::new(resolved, &SecretsHandle::new(), fake.clone());

    connections.warm();

    eventually("the approved server was started", || async {
        fake.open() == 1
    })
    .await;
    assert_eq!(fake.attempts(), 1, "only the approved server was attempted");
    let statuses: Vec<Status> =
        futures::future::join_all(connections.servers().map(|server| server.status())).await;
    assert!(statuses.contains(&Status::NeedsApproval));
}

#[tokio::test]
async fn warming_leaves_lazy_servers_unstarted_until_a_command_needs_them() {
    let fake = Arc::new(Fake::serving());
    let connections = connections(&["alpha", "beta"], &fake);

    connections.warm();
    tokio::task::yield_now().await;

    assert_eq!(fake.attempts(), 0);
    connections
        .get("alpha")
        .expect("alpha")
        .tools()
        .await
        .expect("lazy server starts on demand");
    assert_eq!(fake.attempts(), 1);
}

#[tokio::test]
async fn warming_with_no_servers_does_nothing() {
    let fake = Arc::new(Fake::serving());
    let connections = connections(&[], &fake);

    connections.warm();

    assert_eq!(fake.attempts(), 0);
}

#[tokio::test]
async fn shutting_down_closes_every_server_at_once() {
    let fake = Arc::new(Fake::serving());
    let connections = eager_connections(&["alpha", "beta", "gamma"], &fake);
    connections.warm();
    eventually("all three are up", || async { fake.open() == 3 }).await;

    connections.shutdown().await;

    eventually("all three were closed", || async { fake.open() == 0 }).await;
}

#[tokio::test(start_paused = true)]
async fn shutting_down_every_server_does_not_hang_on_one_that_is_still_connecting() {
    let fake = Arc::new(Fake::serving().with_server("beta", Step::Hang));
    let connections = eager_connections(&["alpha", "beta"], &fake);
    connections.warm();
    eventually("both were started", || async { fake.attempts() == 2 }).await;
    let started = Instant::now();

    connections.shutdown().await;

    assert!(
        started.elapsed() <= Duration::from_secs(4),
        "took {:?}",
        started.elapsed()
    );
    eventually("the healthy server was closed", || async {
        fake.open() == 0
    })
    .await;
}

fn with_configured_cwd(mut entry: Entry, cwd: Option<&str>) -> Entry {
    let Transport::Stdio { cwd: slot, .. } = &mut entry.def.transport else {
        panic!("the fixture entry is stdio");
    };
    *slot = cwd.map(PathBuf::from);
    entry
}

#[tokio::test]
async fn a_configured_cwd_wins_absolute_as_written_and_relative_to_the_caller() {
    let fake = Arc::new(Fake::serving());
    let absolute = Server::new(
        with_configured_cwd(
            entry("fixture", ConfigScope::User, USER_FILE),
            Some("/configured/work"),
        ),
        SecretsHandle::new(),
        fake.clone(),
    );
    absolute.tools().await.expect("lists");
    assert_eq!(fake.cwds(), [PathBuf::from("/configured/work")]);

    let relative = Server::new(
        with_configured_cwd(
            entry("fixture", ConfigScope::User, USER_FILE),
            Some("relative/work"),
        ),
        SecretsHandle::new(),
        fake.clone(),
    );
    relative.place.called_from(Path::new("/work"));
    relative.tools().await.expect("lists");
    assert_eq!(
        fake.cwds()[1],
        PathBuf::from("/work/relative/work"),
        "a relative cwd joins the session/caller directory, not the neutral one"
    );
}

#[tokio::test]
async fn user_scope_ignores_the_session_and_caller_directory_and_uses_the_neutral_one() {
    let fake = Arc::new(Fake::serving());
    let connections = Connections::new(resolved(&["fixture"]), &SecretsHandle::new(), fake.clone());
    connections.set_cwd(Path::new("/session"));
    let server = connections.get("fixture").expect("configured");
    server.tools().await.expect("lists");
    assert_eq!(fake.cwds(), [PathBuf::from("/home/me/.servo")]);
}

#[tokio::test]
async fn a_user_scope_server_without_a_neutral_directory_fails_without_starting() {
    let fake = Arc::new(Fake::serving());
    let mut entry = entry("fixture", ConfigScope::User, USER_FILE);
    entry.default_cwd = None;
    let server = Server::new(entry, SecretsHandle::new(), fake.clone());
    let error = server.tools().await.expect_err("refused");
    assert_eq!(
        fake.attempts(),
        0,
        "no process was started in the caller's directory"
    );
    assert!(
        error.problem().contains("no neutral working directory"),
        "{}",
        error.problem()
    );
    assert!(error.hint().contains("SERVO_HOME"), "{}", error.hint());
}

#[tokio::test]
async fn project_scope_uses_the_session_or_caller_directory() {
    let fake = Arc::new(Fake::serving());
    let mut resolved = resolved(&[]);
    resolved.servers.insert(
        "fixture".into(),
        entry("fixture", ConfigScope::Project, "/repo/.servo.json"),
    );
    resolved.project_root = Some("/repo".into());
    let caller = Connections::new(resolved.clone(), &SecretsHandle::new(), fake.clone());
    caller.called_from(Path::new("/caller"));
    caller
        .get("fixture")
        .expect("configured")
        .tools()
        .await
        .expect("lists");
    let session = Connections::new(resolved, &SecretsHandle::new(), fake.clone());
    session.set_cwd(Path::new("/session"));
    session.called_from(Path::new("/other-caller"));
    session
        .get("fixture")
        .expect("configured")
        .tools()
        .await
        .expect("lists");

    assert_eq!(
        fake.cwds(),
        [PathBuf::from("/caller"), PathBuf::from("/session")]
    );
    assert_eq!(
        fake.project_roots(),
        [Some(PathBuf::from("/repo")), Some(PathBuf::from("/repo"))]
    );
}

#[tokio::test]
async fn every_server_shares_the_connections_elicitation_bridge() {
    let fake = Arc::new(Fake::serving());
    let connections = connections(&["alpha", "beta"], &fake);

    let bridge = connections.elicitation();

    for server in connections.servers() {
        assert!(Arc::ptr_eq(&server.elicitation, &bridge));
    }
    assert!(Arc::ptr_eq(&connections.elicitation(), &bridge));
}

/// A tool whose tags were read on one connection is not called on another, which may
/// belong to a program that lists it with other tags.
#[tokio::test]
async fn a_checked_call_never_runs_on_a_connection_made_since() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    let (tools, checked) = server.current_tools().await.expect("lists");
    assert!(tools.iter().any(|tool| tool.name == "die"));
    let call = |on| server.call_checked(on, "die", serde_json::Map::new());

    fake.hang_up();
    eventually("the server side has ended", || async { fake.open() == 0 }).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let closed = call(checked).await.expect_err("the connection is gone");
    assert_eq!(closed.kind(), Kind::Request);
    assert!(
        closed.problem().contains("it was not called"),
        "{}",
        closed.problem()
    );
    assert_eq!(fake.attempts(), 1, "it did not connect again");

    // Another command connects in between.
    let (_, current) = server.current_tools().await.expect("connects");
    assert_ne!(current, checked);
    call(checked).await.expect_err("checked on the one before");
    assert_eq!((fake.attempts(), fake.dies()), (2, 0));

    // On its own connection it runs.
    let _ = call(current).await;
    assert_eq!(fake.dies(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_failure_that_took_long_is_remembered_even_when_a_retry_could_not_help() {
    let slow = Step::TimeOut(crate::client::HANDSHAKE_TIMEOUT);
    let quick = Step::Refuse { retry: false };
    for (step, attempts) in [(slow, 1), (quick, 3)] {
        let fake = Arc::new(Fake::scripted([step; 3]));
        let server = server(&fake).with_failure_cache(FAILURE_CACHE);
        let started = Instant::now();

        let (first, second) = tokio::join!(server.tools(), server.tools());
        assert!(first.is_err() && second.is_err());
        server
            .tools()
            .await
            .expect_err("and so does who comes next");

        assert_eq!(fake.attempts(), attempts, "{step:?}");
        assert!(started.elapsed() < Duration::from_secs(31), "{step:?}");
    }
}

/// How a request of `took` ends on a server that has 120 seconds for one, when a question
/// is open on `asked` from `from` for `answering`.
async fn budgeted(
    server: &Server,
    took: Duration,
    asked: &Arc<Stale>,
    (from, answering): (Duration, Duration),
) -> bool {
    let line = server.ready().await.expect("connects");
    let owner = async {
        tokio::time::sleep(from).await;
        let open = asked.asked.open();
        tokio::time::sleep(answering).await;
        drop(open);
        std::future::pending::<()>().await;
    };
    tokio::select! {
        done = server.within_budget(&line, tokio::time::sleep(took)) => done.is_some(),
        () = owner => unreachable!(),
    }
}

#[tokio::test(start_paused = true)]
async fn the_time_the_owner_takes_is_not_the_servers() {
    let seconds = Duration::from_secs;
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    let own = Arc::clone(&server.ready().await.expect("connects").stale);

    // Answered before the time was up, and still not counted.
    assert!(budgeted(&server, seconds(130), &own, (seconds(100), seconds(15))).await);
    // Open when it was up.
    assert!(budgeted(&server, seconds(700), &own, (seconds(100), seconds(590))).await);
    // The rest of the time is what the server had left, and not all of it again.
    assert!(!budgeted(&server, seconds(730), &own, (seconds(100), seconds(590))).await);
    // The owner thinks about a question of another server.
    let other = Arc::<Stale>::default();
    assert!(!budgeted(&server, seconds(130), &other, (seconds(100), seconds(590))).await);
}

#[tokio::test(start_paused = true)]
async fn a_call_that_is_given_up_drops_only_a_connection_that_is_stuck() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("connects");
    let give_up = async || {
        let call = server.call("slow", arguments(json!({ "ms": 300_000 })));
        tokio::time::timeout(Duration::from_secs(1), call)
            .await
            .expect_err("is given up");
        server.abandoned().await;
    };

    give_up().await;
    server.tools().await.expect("lists");
    assert_eq!(fake.attempts(), 1, "it answers, so it stays");

    let running = async {
        // Read before it hangs.
        tokio::time::sleep(Duration::from_millis(100)).await;
        fake.hang(true);
        give_up().await;
    };
    let long = server.call("slow", arguments(json!({ "ms": 60_000 })));
    let (other, ()) = tokio::join!(long, running);
    assert!(other.is_ok(), "a call that runs on is not cut off");
    assert_eq!(fake.attempts(), 1);

    let started = Instant::now();
    give_up().await;
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "in the time a command has"
    );
    fake.hang(false);
    server.tools().await.expect("connects again");
    assert_eq!(fake.attempts(), 2);
}

#[tokio::test]
async fn a_change_while_nobody_listens_is_found_once_the_stream_is_open_again() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake);
    server.tools().await.expect("lists");
    let line = server.ready().await.expect("is up");
    let told = || async { line.stale.tells_of_tools.load(Ordering::SeqCst) };
    eventually("the server tells of changes", told).await;

    server
        .call("hush", arguments(json!({})))
        .await
        .expect("ends");
    eventually("the stream ended", || async { !told().await }).await;
    server
        .call("grow", arguments(json!({})))
        .await
        .expect("grows");

    let tools = server.tools().await.expect("lists");
    assert!(tools.iter().any(|tool| tool.name == "grown"));
    eventually("the stream is open again", told).await;
}

#[tokio::test(start_paused = true)]
async fn tools_that_the_server_tells_no_change_of_are_kept_for_as_long_as_it_says() {
    let fake = Arc::new(Fake::holding(60_000));
    let server = server(&fake);
    let first = server.tools().await.expect("lists");

    tokio::time::advance(Duration::from_secs(50)).await;
    assert!(Arc::ptr_eq(&first, &server.tools().await.expect("lists")));
    tokio::time::advance(Duration::from_secs(11)).await;
    assert!(!Arc::ptr_eq(&first, &server.tools().await.expect("lists")));
}

#[tokio::test]
async fn a_current_list_is_asked_for_however_long_the_last_one_holds() {
    let fake = Arc::new(Fake::holding(3_600_000));
    fake.tag("echo", Some(true), None);
    let server = server(&fake);
    let read_only = || async {
        let (tools, _) = server.current_tools().await.expect("lists");
        let echo = tools.iter().find(|tool| tool.name == "echo");
        echo.and_then(|tool| tool.annotations.as_ref()?.read_only_hint)
    };
    assert_eq!(read_only().await, Some(true));

    fake.tag("echo", Some(false), None);

    assert_eq!(read_only().await, Some(false));
}

#[tokio::test]
async fn a_server_that_asks_for_the_roots_gets_the_projects_folder_and_finishes() {
    let fake = Arc::new(Fake::serving());
    let server = server(&fake).with_project_root(Some(PathBuf::from("/project")));

    let result = server.call("ask", arguments(json!({}))).await;

    let roots: Value = serde_json::from_str(&text_of(&result.expect("finishes"))).expect("JSON");
    assert_eq!(roots["roots"][0]["uri"], "file:///project");
}

#[tokio::test]
async fn a_server_that_only_wants_to_be_asked_again_is() {
    let fake = Arc::new(Fake::serving());

    let result = server(&fake).call("again", arguments(json!({}))).await;

    assert_eq!(text_of(&result.expect("finishes")), "the third time");
}

#[tokio::test]
async fn a_request_for_sampling_is_refused_by_name() {
    let fake = Arc::new(Fake::serving());

    let result = server(&fake).call("sample", arguments(json!({}))).await;

    let error = result.expect_err("does not finish");
    assert!(
        error.problem().contains("sampling ×1"),
        "{}",
        error.problem()
    );
}

#[tokio::test]
async fn a_prompt_and_a_resource_can_ask_the_owner_first() {
    let fake = Arc::new(Fake::offering());
    let server = server(&fake);

    // No session is here to ask, so the answer is a decline, and it arrives.
    let prompt = server.prompt("ask me", arguments(json!({}))).await;
    let prompt = serde_json::to_string(&prompt.expect("finishes")).expect("JSON");
    assert!(prompt.contains("decline"), "{prompt}");
    let read = server.read("guide://ask-me").await.expect("finishes");
    let read = serde_json::to_string(&read).expect("JSON");
    assert!(read.contains("decline"), "{read}");
}
