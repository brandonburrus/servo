//! What a client that misbehaves cannot do to its host, nor to itself.

use servo_agent_plugin_sdk::protocol::connection::Complete;

use super::completing::picking;
use super::*;

/// The most calls one client can have waiting for their answers.
const CALLS: u64 = 256;

fn send(id: u64) -> String {
    let params = serde_json::json!({"text": format!("message {id}")});
    serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "send", "params": params}).to_string()
}

/// Every call that waits is kept by the host, with all that is in it.
#[tokio::test]
async fn a_client_has_only_so_many_calls_waiting_and_can_still_stop_them() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let locked = host.model.key.lock().await;
    let waiting = 2..2 + CALLS;
    for id in waiting.clone() {
        raw.write(&send(id)).await;
    }

    for id in [1_000, 1_001] {
        raw.write(&send(id)).await;
        let refused = raw.answer(id).await;
        let why = refused["error"]["message"].as_str().expect("a reason");
        assert!(why.contains("256 calls"), "{why}");
    }
    // Another client has calls of its own.
    let other = host.join().await;
    other.client.call(History::new(1)).await.expect("it reads");

    let interrupt = serde_json::json!({
        "jsonrpc": "2.0", "id": 1_002, "method": "interrupt", "params": {},
    });
    raw.write(&interrupt.to_string()).await;
    let mut left: std::collections::BTreeSet<u64> = waiting.chain([1_002]).collect();
    while !left.is_empty() {
        let said = raw.message().await.expect("the host goes on");
        if let Some(id) = said["id"].as_u64() {
            assert!(left.remove(&id), "{said}");
            assert_eq!(said.get("error").is_none(), id == 1_002, "{said}");
        }
    }
    drop(locked);
    let read = raw
        .call(1_003, "history", serde_json::json!({"before": 1}))
        .await;
    assert!(read.get("error").is_none(), "{read}");
}

/// One client that has calls which never end, and agents that cannot be listed, is told of
/// the ending all the same, and before its host stops waiting for all of them together.
#[tokio::test]
async fn everything_that_is_slow_at_the_end_has_one_deadline() {
    let (host, asked, _dropped) = picking();
    let mut surface = host.join().await;
    surface.open().await;
    let client = surface.client.clone();
    let _never =
        tokio::spawn(async move { client.call(Complete::arguments("pick", "wait")).await });
    asked.notified().await;
    surface.until(|state| state.agents.is_some()).await;
    let _held = host.listing.lock().await;
    // Until a look at the agents is held up.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let ending = tokio::time::Instant::now();
    let other = host.join().await;
    other.client.call(Stop::default()).await.expect("it stops");
    // The log is written by a thread that a paused clock would not wait for. After the last
    // record nothing is left but the deadline.
    soon("the session ends", async {
        while !host.session.activity().ended {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    tokio::time::pause();

    surface
        .until(|state| Surface::phase(state) == Some(Phase::Ended))
        .await;

    let took = ending.elapsed();
    assert!(took < Duration::from_secs(6), "it took {took:?}");
    assert_eq!(surface.left.await.unwrap(), Left::Ended);
}
