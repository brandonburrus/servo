use serde_json::{Value, json};
use servo_agent_plugin_sdk::{CacheRates, Pricing};

use super::*;
use crate::ledger::fixtures::{Log as Written, created_record, request_record};

const TOP: &str = "sess_1";

/// Sessions on disk, and what is asked about the first of them.
struct Home {
    dir: tempfile::TempDir,
    config: Config,
    kept: Mutex<Kept>,
}

impl Home {
    fn new(limits: Limits) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // $2 in, $0.2 from the cache, $2.5 into it, $10 out.
        let rates = CacheRates::per_mtok(Some(0.2), Some(2.5)).unwrap();
        let price = Pricing::per_mtok(2.0, 10.0)
            .unwrap()
            .with_cache_rates(rates);
        let prices = servo_agent_plugin_sdk::PriceTable::new().with_provider("openai", price);
        let config = Config {
            generation: 1,
            limits,
            predictive_stopping: false,
            prices,
            servo_home: Some(dir.path().to_owned()),
        };
        Self {
            dir,
            config,
            kept: Mutex::default(),
        }
    }

    fn write(&self, session: &str, log: &Written) {
        let path = ledger::log_path(self.dir.path(), session);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, log.text()).unwrap();
    }

    fn report(&self) -> SpendingReport {
        report(&SessionId::from(TOP), &self.config, &self.kept).expect("the report")
    }
}

fn said(id: &str, text: &str) -> Value {
    json!({"type": "user.message", "msg_id": id, "content": [{"type": "text", "text": text}]})
}

fn at(time: &str, mut record: Value) -> Value {
    record["ts"] = json!(format!("2026-12-18T{time}.000Z"));
    record
}

fn queued(id: &str, label: &str, task: &str, limits: Value) -> Value {
    json!({"type": "agent.queued", "id": id, "label": label,
        "spec": {"task": task, "limits": limits}})
}

fn spawned(child: &str, agent: Option<&str>) -> Value {
    let mut record = json!({"type": "child.spawned", "child_id": child, "kind": "child",
        "spec": {"task": "look around"}});
    if let Some(agent) = agent {
        record["agent_id"] = json!(agent);
    }
    record
}

fn side(purpose: &str, provider: &str, model: &str, input: u64) -> Value {
    json!({"type": "model.side_request", "req_id": format!("side_{input}"), "purpose": purpose,
        "provider": provider, "model": model, "finish_reason": "stop",
        "usage": {"input_tokens": input, "output_tokens": 0}, "latency_ms": 1})
}

fn messages(report: &SpendingReport) -> Vec<(&str, Option<&str>, u64)> {
    let entries = report.entries.iter();
    entries
        .map(|entry| {
            let message = entry.message.as_ref().map(MsgId::as_str);
            (entry.session.as_str(), message, entry.requests)
        })
        .collect()
}

fn limit(session: &str, kind: SpendingLimitKind, used: Option<u64>, limit: u64) -> SpendingLimit {
    SpendingLimit::new(SessionId::from(session), kind, used, limit)
}

#[test]
fn each_message_model_and_purpose_has_an_entry_with_its_cost_by_part() {
    let home = Home::new(Limits::default());
    let log = Written::default()
        .created()
        .push(said("msg_1", "Find out why"))
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply_with_cache("req_1", 1_000, 100, None, Some(1_000))
        .request("turn_1", "req_2", 1)
        .reply_with_cache("req_2", 3_000, 100, Some(1_000), Some(1_000))
        .push(side("review", "openai", "gpt-5-mini", 500))
        .finished("turn_1")
        .push(said("msg_2", "Fix it"))
        .turn("turn_2")
        .request("turn_2", "req_3", 1)
        .request("turn_2", "req_4", 2)
        .reply("req_4", 10, 1)
        .push(said("msg_3", "Not asked about yet"));
    home.write(TOP, &log);

    let report = home.report();

    assert_eq!(
        messages(&report),
        [
            (TOP, Some("msg_1"), 2),
            (TOP, Some("msg_1"), 1),
            (TOP, Some("msg_2"), 1),
        ],
        "a retry is no request of its own"
    );
    let first = &report.entries[0];
    assert_eq!(first.usage.input_tokens, 4_000);
    assert_eq!(first.usage.cached_tokens, Some(1_000));
    assert_eq!(first.usage.cache_write_tokens, Some(2_000));
    let micros = |cents: u64| cents * UNITS_PER_MICRO;
    let cost = first.cost.expect("a price");
    assert_eq!(cost.input, micros(2_000));
    assert_eq!(cost.cache_reads, micros(200));
    assert_eq!(cost.cache_writes, micros(5_000));
    assert_eq!(cost.output, micros(2_000));
    // 3,000 at $2 would have been 6,000, and it was 5,200.
    assert_eq!(cost.saved, i64::try_from(micros(800)).unwrap());
    assert_eq!(report.entries[1].purpose.as_deref(), Some("review"));
    assert_eq!(report.entries[1].model, "openai/gpt-5-mini");
    let texts: Vec<&str> = report
        .messages
        .iter()
        .map(|one| one.text.as_str())
        .collect();
    assert_eq!(texts, ["Find out why", "Fix it"]);
}

#[test]
fn an_agent_is_counted_for_the_message_it_was_told_to_work_for() {
    let home = Home::new(Limits::default());
    let log = Written::default()
        .created()
        .push(at("10:00:00", said("msg_1", "Find out why")))
        .push(at(
            "10:00:01",
            queued("1", "call-sites", "Find them", json!({})),
        ))
        .push(at("10:00:02", spawned("sess_2", Some("1"))))
        .push(at("10:10:00", said("msg_2", "Go on")))
        .push(at(
            "10:10:01",
            queued("1", "call-sites", "Find more", json!({})),
        ))
        .push(at("10:10:02", spawned("sess_4", None)));
    home.write(TOP, &log);
    let request = |turn: &str, req: &str| request_record(turn, req, 1, "openai", "gpt-5");
    let agent = Written::default()
        .created()
        .push(at("10:00:03", said("msg_a", "Find them")))
        .push(at("10:00:04", request("turn_1", "req_1")))
        .push(at("10:00:05", queued("1", "helper", "Read one", json!({}))))
        .push(at("10:00:06", spawned("sess_3", Some("1"))))
        // It still works on the first message when the second is sent.
        .push(at("10:10:00", request("turn_1", "req_2")))
        .push(at("10:10:03", said("msg_b", "Find more")))
        .push(at("10:10:04", request("turn_2", "req_3")));
    home.write("sess_2", &agent);
    let helper = Written::default()
        .created()
        .push(at("10:11:00", request("turn_1", "req_1")));
    home.write("sess_3", &helper);
    home.write("sess_4", &helper);

    let report = home.report();

    assert_eq!(
        messages(&report),
        [
            ("sess_2", Some("msg_1"), 2),
            ("sess_2", Some("msg_2"), 1),
            ("sess_3", Some("msg_1"), 1),
            ("sess_4", Some("msg_2"), 1),
        ]
    );
    let sessions: Vec<_> = report
        .sessions
        .iter()
        .map(|one| {
            let above = one.above.as_ref().map(SessionId::as_str);
            (
                one.id.as_str(),
                above,
                one.label.as_str(),
                one.task.as_str(),
            )
        })
        .collect();
    assert_eq!(
        sessions,
        [
            (TOP, None, "", ""),
            ("sess_2", Some(TOP), "call-sites", "Find them"),
            ("sess_3", Some("sess_2"), "helper", "Read one"),
            ("sess_4", Some(TOP), "", "look around"),
        ]
    );
    let ids: Vec<&str> = report.messages.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(
        ids,
        ["msg_1", "msg_2"],
        "what an agent is told is not the person's"
    );
}

#[test]
fn a_limit_counts_what_is_below_it_and_a_turn_only_its_own_session() {
    let home = Home::new(Limits {
        turns: Some(5),
        requests: Some(40),
        tokens: Some(9_000),
        cost: Some(1.0),
    });
    let limits = json!({"requests": 4, "cost_micros": 500});
    let log = Written::default()
        .created()
        .push(said("msg_1", "Find out why"))
        .push(queued("1", "call-sites", "Find them", limits))
        .push(spawned("sess_2", Some("1")))
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 1_000, 0)
        .push(side("review", "openai", "gpt-5", 7));
    home.write(TOP, &log);
    let agent = Written::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 100, 0)
        .turn("turn_2")
        .request("turn_2", "req_2", 1);
    home.write("sess_2", &agent);

    use SpendingLimitKind::{Cost, Requests, Tokens, Turns};
    let dollars = 1_000_000 * UNITS_PER_MICRO;
    assert_eq!(
        home.report().limits,
        [
            limit(TOP, Cost, Some(1_107 * 2 * UNITS_PER_MICRO), dollars),
            limit(TOP, Requests, Some(3), 40),
            limit(TOP, Tokens, Some(1_107), 9_000),
            limit(TOP, Turns, Some(1), 5),
            limit(
                "sess_2",
                Cost,
                Some(200 * UNITS_PER_MICRO),
                500 * UNITS_PER_MICRO
            ),
            limit("sess_2", Requests, Some(2), 4),
        ],
        "a review costs, and is no request"
    );
}

#[test]
fn with_a_model_that_has_no_price_the_cost_of_everything_above_it_is_unknown() {
    let home = Home::new(Limits {
        cost: Some(1.0),
        requests: Some(9),
        ..Limits::default()
    });
    let log = Written::default()
        .created()
        .push(said("msg_1", "Find out why"))
        .push(queued("1", "locale", "Check", json!({"cost_micros": 500})))
        .push(spawned("sess_2", Some("1")))
        .request("turn_1", "req_1", 1)
        .reply("req_1", 1_000, 0);
    home.write(TOP, &log);
    let agent = Written::default()
        .created()
        .push(request_record("turn_1", "req_1", 1, "local", "team"))
        .reply("req_1", 100, 5);
    home.write("sess_2", &agent);

    let report = home.report();

    assert_eq!(report.unpriced_models, ["local/team"]);
    assert!(report.entries[0].cost.is_some());
    assert_eq!(report.entries[1].cost, None);
    assert_eq!(report.entries[1].usage.input_tokens, 100);
    let used: Vec<Option<u64>> = report.limits.iter().map(|limit| limit.used).collect();
    assert_eq!(used, [None, Some(2), None]);
}

#[test]
fn a_log_that_cannot_be_read_is_named_and_the_rest_is_still_told() {
    let home = Home::new(Limits {
        requests: Some(9),
        ..Limits::default()
    });
    let log = Written::default()
        .created()
        .push(said("msg_1", "Find out why"))
        .push(spawned("sess_2", None))
        .push(spawned("sess_3", None))
        // A log that names one above it is read once.
        .push(spawned(TOP, None))
        .request("turn_1", "req_1", 1);
    home.write(TOP, &log);
    let path = ledger::log_path(home.dir.path(), "sess_2");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "nonsense\n").unwrap();

    let report = home.report();

    assert_eq!(report.unreadable, [SessionId::from("sess_2")]);
    assert_eq!(
        report.sessions.len(),
        3,
        "one with no log yet has used nothing"
    );
    assert_eq!(messages(&report), [(TOP, Some("msg_1"), 1)]);
    assert_eq!(report.limits[0].used, None);

    std::fs::write(ledger::log_path(home.dir.path(), TOP), "nonsense\n").unwrap();
    let refused = super::report(&SessionId::from(TOP), &home.config, &home.kept).unwrap_err();
    assert!(
        refused.to_string().contains("could not be read"),
        "{refused}"
    );
}

#[test]
fn what_a_fork_copied_was_paid_for_where_it_was_copied_from() {
    let home = Home::new(Limits::default());
    let from = json!({"session_id": "sess_0", "turn": 1, "seq": 5});
    let log = Written::default()
        .push(created_record(Some(from)))
        .push(said("msg_1", "Find out why"))
        .push(queued("1", "call-sites", "Find them", json!({})))
        .push(spawned("sess_2", Some("1")))
        .request("turn_1", "req_1", 1)
        .push(said("msg_2", "The other way"))
        .request("turn_2", "req_2", 1);
    home.write(TOP, &log);

    let report = home.report();

    assert_eq!(messages(&report), [(TOP, Some("msg_2"), 1)]);
    assert_eq!(report.sessions.len(), 1);
}

#[test]
fn a_log_is_read_again_once_it_grew() {
    let home = Home::new(Limits::default());
    let log = Written::default()
        .created()
        .push(said("msg_1", "Find out why"))
        .request("turn_1", "req_1", 1);
    home.write(TOP, &log);
    assert_eq!(home.report().entries[0].requests, 1);
    let kept = Arc::clone(&held(&home.kept)[&SessionId::from(TOP)].1);
    assert_eq!(home.report().entries[0].requests, 1);
    assert!(Arc::ptr_eq(
        &kept,
        &held(&home.kept)[&SessionId::from(TOP)].1
    ));

    home.write(TOP, &log.request("turn_1", "req_2", 1));
    assert_eq!(home.report().entries[0].requests, 2);
}

#[test]
fn with_nowhere_that_sessions_are_kept_there_is_nothing_to_tell() {
    let mut home = Home::new(Limits::default());
    home.config.servo_home = None;
    let refused = super::report(&SessionId::from(TOP), &home.config, &home.kept).unwrap_err();
    assert!(refused.to_string().contains("nowhere"), "{refused}");
}

/// The screen opens on this, so fifty agents that did a fair amount of work are read in the
/// tenth of a second that a person does not notice. This is a debug build on a machine that
/// may be busy, so it has several times that.
#[test]
fn fifty_agents_are_read_at_once() {
    let home = Home::new(Limits::default());
    let mut top = Written::default().created().push(said("msg_1", "Look"));
    for agent in 0..50 {
        let (id, session) = (agent.to_string(), format!("agent_{agent}"));
        top = top
            .push(queued(&id, "reader", "Read", json!({})))
            .push(spawned(&session, Some(&id)));
        let mut log = Written::default().created();
        for request in 0..40 {
            log = log.request("turn_1", &format!("req_{request}"), 1);
        }
        home.write(&session, &log);
    }
    home.write(TOP, &top);

    let began = std::time::Instant::now();
    let report = home.report();
    let took = began.elapsed();

    assert_eq!(report.sessions.len(), 51);
    assert_eq!(
        report.entries.iter().map(|one| one.requests).sum::<u64>(),
        2000
    );
    assert!(took.as_millis() < 500, "{took:?}");
}

#[test]
fn what_a_provider_says_it_charged_is_the_cost_without_a_price() {
    let home = Home::new(Limits::default());
    let log = Written::default()
        .created()
        .push(said("msg_1", "Find out why"))
        // One that failed before it was answered cost nothing.
        .push(request_record("turn_1", "req_1", 1, "copilot", "fusion"))
        .push(request_record("turn_1", "req_2", 1, "copilot", "fusion"))
        .push(json!({"type": "model.response", "req_id": "req_2", "msg_id": "msg_9",
            "text": "ok", "tool_calls": [], "finish_reason": "stop",
            "usage": {"input_tokens": 100, "output_tokens": 5, "charged_nano_usd": 70},
            "latency_ms": 1, "reply_blob": "sha256:abc", "interrupted": false}));
    home.write(TOP, &log);

    let report = home.report();

    assert!(report.unpriced_models.is_empty());
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].cost, Some(SpendingCost::charged(70_000)));
    assert_eq!(
        report.entries[0].cost.map(|cost| cost.total()),
        Some(70_000)
    );
}
