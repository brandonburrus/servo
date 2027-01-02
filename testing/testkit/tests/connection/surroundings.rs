//! What `state` and the greeting say about the session, and changing the mode.

use servo_agent_plugin_sdk::PermissionMode;
use servo_agent_plugin_sdk::protocol::connection::{Set, SetBudget};

use super::*;

#[tokio::test]
async fn the_mode_one_client_sets_shows_in_the_other() {
    let host = Host::start();
    let one = host.join().await;
    let mut other = host.join().await;
    let mode = |mode| {
        move |told: &State| {
            let report = told.permissions.as_ref();
            report.is_some_and(|report| report.mode == mode)
        }
    };
    other.until(mode(PermissionMode::All)).await;

    one.client
        .call(Set::Mode(PermissionMode::Manual))
        .await
        .expect("it can be set");
    other.until(mode(PermissionMode::Manual)).await;

    // The session keeps it once there is a log to keep it in.
    one.send("go").await;
    host.model.say(0, "went").await;
    other
        .until(|told| {
            let activity = told.activity.as_ref();
            activity.is_some_and(|told| told.last_turn.is_some())
        })
        .await;
    let recorded = host.sink.committed().into_iter().any(|event| {
        matches!(event.payload, EventPayload::PermissionModeChanged { mode }
            if mode == PermissionMode::Manual)
    });
    assert!(recorded, "a resume keeps it");
}

#[tokio::test]
async fn a_mode_there_is_none_of_is_refused_and_changes_nothing() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let answer = raw
        .call(2, "set", serde_json::json!({"mode": "whatever"}))
        .await;
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
    let mode = host.session.permissions().await.expect("it says").mode;
    assert_eq!(mode, PermissionMode::All);
}

#[tokio::test]
async fn only_a_persons_screens_are_counted() {
    let host = Host::start();
    let counts = |count| move |told: &State| told.surfaces == Some(count);
    let mut one = host.join().await;
    one.until(counts(1)).await;

    let mut preview = Raw::over(host.accept());
    let hello = serde_json::json!({"protocol": 10, "version": "x", "client": "preview"});
    preview.call(1, "hello", hello).await;
    // One of another protocol cannot be a screen of this session.
    let mut stranger = Raw::over(host.accept());
    let hello = serde_json::json!({"protocol": 1, "version": "x", "client": "surface"});
    stranger.call(1, "hello", hello).await;
    let mut other = host.join().await;
    other.until(counts(2)).await;
    one.until(counts(2)).await;

    // However it leaves, it is no longer there.
    drop(other);
    one.until(counts(1)).await;
}

#[tokio::test]
async fn a_turn_started_when_it_did_however_often_it_is_told() {
    let now = || {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        u64::try_from(since.unwrap().as_millis()).unwrap()
    };
    let started = |told: &State| {
        let activity = told.activity.as_ref();
        activity.and_then(|told| told.turn_started_at_ms)
    };
    let host = Host::start();
    let mut early = host.join().await;
    early.until(|told| told.activity.is_some()).await;
    assert_eq!(started(&early.state), None, "nothing runs");

    let before = now();
    early.send("go").await;
    early.until(|told| started(told).is_some()).await;
    let at = started(&early.state).unwrap();
    assert!((before..=now()).contains(&at), "{before} {at}");
    tokio::time::sleep(Duration::from_millis(250)).await;
    let mut late = host.join().await;
    late.until(|told| started(told).is_some()).await;
    assert_eq!(started(&late.state), Some(at));

    host.model.say(0, "went").await;
    let mut told = 0;
    soon("the turn ends", async {
        while started(&early.state).is_some() {
            match early.from_host.next().await.expect("the host goes on") {
                HostSaid::State(change) => {
                    told += usize::from(change.activity.is_some());
                    early.state.merge(*change);
                }
                other => panic!("no events were asked for: {other:?}"),
            }
        }
    })
    .await;
    assert_eq!(told, 1, "a turn that goes on is not news");
    let ended = early.state.activity.unwrap().last_turn.expect("it ended");
    assert_eq!(ended.reason, TurnReason::Completed);
}

#[tokio::test]
async fn a_budget_is_kept_in_the_log_and_one_that_is_no_amount_is_refused() {
    let host = Host::start();
    let surface = host.join().await;
    let refused = surface.client.call(SetBudget::new(Some(0))).await;
    let refused = refused.expect_err("nothing could be spent").to_string();
    assert!(refused.contains("above zero"), "{refused}");
    let off = surface.client.call(SetBudget::new(Some(5_000_000))).await;
    let off = off.expect_err("nothing would hold it");
    assert!(matches!(off, Error::NotAvailable(_)), "{off}");

    host.kept_to_limits();
    let set = surface.client.call(SetBudget::new(Some(5_000_000))).await;
    set.expect("it can be set");
    assert!(host.sink.committed().is_empty(), "nothing was said yet");
    surface.send("go").await;
    host.model.say(0, "went").await;
    let budgets: Vec<_> = host
        .sink
        .committed()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::BudgetChanged { cost_micros } => Some(cost_micros),
            _ => None,
        })
        .collect();
    assert_eq!(budgets, [Some(5_000_000)]);
}
