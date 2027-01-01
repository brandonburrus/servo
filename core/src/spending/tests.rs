use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{LimitSource, PriceTable, Pricing, SpendCap};

use super::*;
use crate::child::ChildRequest;
use crate::session::Session;

fn id(name: &str) -> SessionId {
    SessionId::from(name)
}

/// Stored logs, and how often each was read. One that is `None` cannot be.
#[derive(Default)]
struct Logs {
    logs: HashMap<String, Option<Vec<Event>>>,
    read: Mutex<Vec<String>>,
}

#[async_trait]
impl ChildHost for Logs {
    async fn build(self: Arc<Self>, _: ChildRequest<'_>) -> Result<Session> {
        Err(Error::Other("this host builds nothing".to_owned()))
    }

    fn stored(&self, session: &SessionId) -> Result<Vec<Event>> {
        self.read
            .lock()
            .expect("read")
            .push(session.as_str().to_owned());
        self.logs
            .get(session.as_str())
            .cloned()
            .flatten()
            .ok_or_else(|| Error::Other("line 2 is torn".to_owned()))
    }
}

/// Records as a log holds them, `seq` from 1.
fn log(records: Vec<Value>) -> Vec<Event> {
    records
        .into_iter()
        .enumerate()
        .map(|(index, mut record)| {
            record["seq"] = json!(index + 1);
            record["ts"] = json!("2026-12-23T10:00:00.000Z");
            serde_json::from_value(record).expect("a record")
        })
        .collect()
}

fn created(forked_from: Option<Value>) -> Value {
    let mut record = json!({"type": "session.created", "schema_version": 1,
        "session_id": "sess", "depth": 0, "cwd": "/work", "model": "small",
        "provider": "mock", "api": "chat_completions", "executor": "none",
        "servo_version": "0.0.0", "plugins": [], "system_prompt_sha256": "abc",
        "system_prompt_blob": "sha256:abc"});
    if let Some(from) = forked_from {
        record["forked_from"] = from;
    }
    record
}

fn request(model: &str, attempt: u32) -> Value {
    json!({"type": "model.request", "turn_id": "turn_1", "req_id": "req_1",
        "attempt": attempt, "provider": "mock", "api": "chat_completions",
        "encoder_version": 1, "model": model, "message_ids": [], "params": {},
        "system_prompt_sha256": "abc", "body_sha256": "def", "body_len": 10})
}

fn reply(input: u64) -> Value {
    json!({"type": "model.response", "req_id": "req_1", "msg_id": "msg_1", "text": "ok",
        "tool_calls": [], "finish_reason": "stop",
        "usage": {"input_tokens": input, "output_tokens": 0},
        "latency_ms": 1, "reply_blob": "sha256:abc", "interrupted": false})
}

fn spawned(child: &str, limits: Value) -> Value {
    json!({"type": "child.spawned", "child_id": child, "kind": "child",
        "spec": {"task": "go", "limits": limits}})
}

/// A tree whose top session may send `requests`, with `top`'s log counted.
fn tree(host: &Arc<Logs>, requests: Option<u64>, top: &[Event]) -> Tree {
    let tree = Tree::new();
    let price = |usd| Pricing::per_mtok(usd, usd).expect("a price");
    let prices = PriceTable::new()
        .with_model("mock", "small", price(1.0))
        .with_model("mock", "large", price(10.0));
    tree.configure(&id("top"), SpendCap::new(requests, None, None), prices);
    let host: Arc<dyn ChildHost> = host.clone();
    count(&tree, &host, &id("top"), top);
    tree
}

/// A retry is the same request, and each reply is priced by the model that wrote it.
#[test]
fn a_log_counts_each_round_once_at_the_price_of_its_model() {
    let host = Arc::new(Logs::default());
    let top = log(vec![
        created(None),
        request("small", 1),
        request("small", 2),
        reply(1_000_000),
        request("large", 1),
        reply(1_000_000),
        request("large", 1),
    ]);
    let used = tree(&host, None, &top).used(&id("top"));

    // The last request was out when the process was killed, and ten bytes were sent. They are
    // scaled by what the reply before it was, at most four times.
    assert_eq!((used.requests, used.tokens), (3, 2_000_008));
    assert_eq!(used.cost_micros, Some(11_000_080));
}

/// A compaction summary is a request of its session, by whichever model wrote it.
#[test]
fn a_request_beside_the_conversation_is_counted_too() {
    let host = Arc::new(Logs::default());
    let top = log(vec![
        created(None),
        request("small", 1),
        json!({"type": "model.side_request", "req_id": "side_1", "purpose": "compaction",
            "provider": "mock", "model": "large", "finish_reason": "stop",
            "usage": {"input_tokens": 1_000_000, "output_tokens": 0}, "latency_ms": 1}),
        reply(1_000_000),
    ]);
    let used = tree(&host, None, &top).used(&id("top"));

    assert_eq!((used.requests, used.tokens), (2, 2_000_000));
    assert_eq!(used.cost_micros, Some(11_000_000));
}

/// The session a fork was copied from paid for what the copy holds, and started the
/// agents it names.
#[test]
fn what_a_fork_copied_is_neither_its_spending_nor_its_children() {
    let host = Arc::new(Logs::default());
    let top = log(vec![
        created(Some(json!({"session_id": "source", "turn": 1, "seq": 4}))),
        request("small", 1),
        reply(5),
        spawned("sources", json!({})),
        request("small", 1),
        reply(7),
        spawned("own", json!({"requests": 3})),
    ]);
    let tree = tree(&host, None, &top);

    let used = tree.used(&id("top"));
    assert_eq!((used.requests, used.tokens), (1, 7));
    assert_eq!(tree.unread(&id("top")), [id("own")]);
    assert_eq!(tree.limits(&id("own"))[0].cap.requests, Some(3));
}

#[tokio::test]
async fn a_limit_reads_every_log_below_it_once_and_no_limit_reads_none() {
    let mut logs = Logs::default();
    let one = |more: Vec<Value>| {
        let mut records = vec![created(None), request("small", 1), reply(1)];
        records.extend(more);
        Some(log(records))
    };
    logs.logs
        .insert("agent".to_owned(), one(vec![spawned("below", json!({}))]));
    logs.logs.insert("below".to_owned(), one(Vec::new()));
    let host = Arc::new(logs);
    let top = log(vec![created(None), spawned("agent", json!({}))]);

    let free = tree(&host, None, &top);
    let spending = SessionSpending::new(free.clone(), id("top"));
    spending.restore().await.expect("nothing to do");
    assert!(host.read.lock().expect("read").is_empty());
    assert_eq!(spending.limits(), Vec::new());

    let limited = tree(&host, Some(2), &top);
    // It asks from below the limit, and what counts is all that the limit covers.
    let spending = SessionSpending::new(limited, id("agent"));
    spending.restore().await.expect("read");
    spending.restore().await.expect("read already");
    assert_eq!(*host.read.lock().expect("read"), ["agent", "below"]);
    let reached = spending.reached().expect("two were sent");
    assert_eq!(
        reached.to_string(),
        "2 of 2 requests, the limit on session top above"
    );
    assert_eq!(spending.reserve(None), Some(reached));
    assert!(format!("{spending:?}").contains("agent"));
}

/// The others are counted all the same, and the error stands until the log reads.
#[tokio::test]
async fn a_log_that_cannot_be_read_is_an_error_that_names_its_session() {
    let mut logs = Logs::default();
    logs.logs.insert("torn".to_owned(), None);
    logs.logs.insert(
        "whole".to_owned(),
        Some(log(vec![created(None), request("small", 1), reply(1)])),
    );
    let host = Arc::new(logs);
    let top = log(vec![
        created(None),
        spawned("torn", json!({})),
        spawned("whole", json!({})),
    ]);
    let tree = tree(&host, Some(9), &top);
    let spending = SessionSpending::new(tree.clone(), id("top"));

    for _ in 0..2 {
        let error = spending.restore().await.expect_err("one is torn");
        assert_eq!(
            error.to_string(),
            "could not read what session torn used: line 2 is torn"
        );
    }
    assert_eq!(tree.used(&id("top")).requests, 1);
    assert_eq!(tree.unread(&id("top")), [id("torn")]);
}

/// Its own limit covers an agent and what is below it, so a log beside it is none of
/// its concern.
#[tokio::test]
async fn an_agents_own_limit_does_not_depend_on_the_logs_beside_it() {
    let mut logs = Logs::default();
    logs.logs.insert("torn".to_owned(), None);
    logs.logs.insert(
        "agent".to_owned(),
        Some(log(vec![created(None), request("small", 1), reply(1)])),
    );
    let host = Arc::new(logs);
    let top = log(vec![
        created(None),
        spawned("torn", json!({})),
        spawned("agent", json!({"requests": 1})),
    ]);
    let tree = tree(&host, None, &top);

    count_limited(&tree, &id("agent"))
        .await
        .expect("its own reads");
    assert!(
        tree.limit_reached(&id("agent"))
            .is_some_and(|reached| reached.source == LimitSource::Given)
    );
}

/// What an old agent used is not the run's, so there is no reason to read its log, and
/// one that is torn stops nothing.
#[tokio::test]
async fn a_limit_on_the_run_alone_reads_no_log() {
    let mut logs = Logs::default();
    logs.logs.insert("torn".to_owned(), None);
    let host = Arc::new(logs);
    let top = log(vec![
        created(None),
        request("small", 1),
        reply(1),
        spawned("torn", json!({})),
    ]);
    let tree = tree(&host, None, &top);
    tree.limit_run(&id("top"), SpendCap::new(Some(1), None, None));
    tree.join(&id("agent"), Some(&id("top")), SpendCap::default());

    for session in ["top", "agent"] {
        let spending = SessionSpending::new(tree.clone(), id(session));
        spending.restore().await.expect("there is nothing to read");
        assert_eq!(
            spending.reached(),
            None,
            "the log's request is not the run's"
        );
    }
    assert!(host.read.lock().expect("read").is_empty());
    assert_eq!(tree.unread(&id("top")), [id("torn")]);
}

#[tokio::test]
async fn a_limit_of_another_kind_beside_the_runs_reads_as_far_up_as_it_reaches() {
    let mut logs = Logs::default();
    logs.logs.insert("torn".to_owned(), None);
    logs.logs.insert(
        "agent".to_owned(),
        Some(log(vec![created(None), request("small", 1), reply(1)])),
    );
    let host = Arc::new(logs);
    let top = log(vec![
        created(None),
        spawned("torn", json!({})),
        spawned("agent", json!({"requests": 9})),
    ]);
    let run = SpendCap::new(Some(1), None, None);

    // The agent's own limit covers its log and not the torn one beside it.
    let own = tree(&host, None, &top);
    own.limit_run(&id("top"), run);
    count_limited(&own, &id("agent")).await.expect("its own");
    assert_eq!(*host.read.lock().expect("read"), ["agent"]);
    assert_eq!(own.limit_reached(&id("agent")), None);

    // The config's on the top session covers both.
    let above = tree(&host, Some(9), &top);
    above.limit_run(&id("top"), run);
    let error = count_limited(&above, &id("agent"))
        .await
        .expect_err("one is torn");
    assert!(error.to_string().contains("session torn"), "{error}");
}

/// The log of a session that this process has open holds what the run spent too. It is
/// read again when its agent is continued or looked at, and none of that may move what
/// the run spent to what was used before it.
#[tokio::test]
async fn what_the_run_spent_stays_the_runs_however_often_the_logs_are_read_again() {
    let round = || vec![request("small", 1), reply(10)];
    let agents_log = |rounds: usize| {
        let mut records = vec![created(None)];
        records.extend((0..rounds).flat_map(|_| round()));
        log(records)
    };
    let mut logs = Logs::default();
    // Both as they are once the run has sent two requests from each.
    logs.logs.insert("new".to_owned(), Some(agents_log(2)));
    logs.logs.insert("old".to_owned(), Some(agents_log(3)));
    let host = Arc::new(logs);
    let tree = tree(&host, Some(99), &log(vec![created(None)]));
    let reader: Arc<dyn ChildHost> = host.clone();
    tree.limit_run(&id("top"), SpendCap::new(Some(4), None, None));

    // Opened as an agent is: with the log as it was then, before its first request.
    for (agent, rounds) in [("new", 0), ("old", 1)] {
        tree.join(&id(agent), Some(&id("top")), SpendCap::default());
        count(&tree, &reader, &id(agent), &agents_log(rounds));
        for _ in 0..2 {
            let id = id(agent);
            let request = tree.request(&id);
            assert_eq!(tree.reserve(&id, None), None, "{agent}");
            request.sent();
            request.answered(Bill {
                model: ModelRef::new("mock", "small"),
                usage: servo_agent_plugin_sdk::Usage::new(10, 0, None, None),
                cache_ttl: None,
            });
        }
    }
    let top = log(vec![
        created(None),
        spawned("new", json!({})),
        spawned("old", json!({})),
    ]);
    count(&tree, &reader, &id("top"), &top);
    count(&tree, &reader, &id("new"), &agents_log(2));
    count(&tree, &reader, &id("old"), &agents_log(3));
    count_unread(&tree, &id("top")).await.expect("nothing left");

    assert!(host.read.lock().expect("read").is_empty());
    let used = tree.used(&id("top"));
    assert_eq!((used.requests, used.tokens), (5, 50));
    let reached = tree.limit_reached(&id("top")).expect("the run sent four");
    assert_eq!(
        reached.to_string(),
        "4 of 4 requests, the limit on this run"
    );
}
