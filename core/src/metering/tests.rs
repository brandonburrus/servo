use std::sync::Mutex;

use servo_agent_plugin_sdk::{
    Event, EventSink, PriceTable, Pricing, ReasoningDelta, SpendCap, TextDelta,
};

use super::*;

#[derive(Default)]
struct Log(Mutex<Vec<EventPayload>>);

impl EventSink for Log {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().unwrap().push(event.payload);
        Ok(())
    }
}

impl Log {
    /// What each try that was cut off is said to have used.
    fn estimates(&self) -> Vec<Usage> {
        let log = self.0.lock().unwrap();
        let estimates = log.iter().filter_map(|event| match event {
            EventPayload::ModelUnfinished { usage, .. } => Some(*usage),
            _ => None,
        });
        estimates.collect()
    }
}

fn model() -> ModelRef {
    ModelRef::new("mock", "m")
}

fn sending(req_id: &str, bytes: usize) -> Sending {
    Sending {
        req_id: ReqId::from(req_id),
        purpose: None,
        model: model(),
        cache_ttl: None,
        bytes,
        text: None,
    }
}

fn meter() -> (Meter, Arc<Log>) {
    let log = Arc::new(Log::default());
    (Meter::alone(log.clone()), log)
}

fn text(said: &str) -> ModelDelta {
    ModelDelta::Text(TextDelta::new(said.to_owned()))
}

fn request(req_id: &str, bytes: u64) -> EventPayload {
    serde_json::from_value(serde_json::json!({
        "type": "model.request", "turn_id": "turn_1", "req_id": req_id, "attempt": 1,
        "provider": "mock", "api": "chat_completions", "encoder_version": 1, "model": "m",
        "message_ids": [], "params": {}, "system_prompt_sha256": "abc", "body_sha256": "def",
        "body_len": bytes,
    }))
    .expect("a request")
}

fn response(req_id: &str, usage: Usage) -> EventPayload {
    serde_json::from_value(serde_json::json!({
        "type": "model.response", "req_id": req_id, "msg_id": "msg_1", "text": "ok",
        "tool_calls": [], "finish_reason": "stop", "usage": usage, "latency_ms": 1,
        "reply_blob": "sha256:abc", "interrupted": false,
    }))
    .expect("a reply")
}

#[test]
fn a_try_that_is_dropped_before_the_first_word_used_a_quarter_of_its_bytes() {
    let (meter, log) = meter();
    drop(meter.follow(sending("req_1", 4_000)));
    assert_eq!(log.estimates(), [Usage::new(1_000, 0, None, None)]);
}

#[test]
fn text_thinking_and_tool_calls_that_arrived_are_the_output() {
    let (meter, log) = meter();
    let sent = meter.follow(sending("req_1", 400));
    sent.heard(&text("12345678"));
    sent.heard(&ModelDelta::Reasoning(ReasoningDelta::new(
        "1234".to_owned(),
    )));
    sent.heard(&ModelDelta::ToolCall {
        index: 0,
        id: None,
        name: None,
        arguments: Some("1234".to_owned()),
        opaque: None,
    });
    drop(sent);
    assert_eq!(log.estimates(), [Usage::new(100, 4, None, None)]);
}

#[test]
fn what_the_provider_said_first_is_better_than_an_estimate() {
    let (meter, log) = meter();
    let sent = meter.follow(sending("req_1", 400));
    let said = Usage::new(77, 1, Some(60), Some(5));
    sent.heard(&ModelDelta::Usage(said));
    sent.heard(&text("123456789012"));
    drop(sent);
    assert_eq!(log.estimates(), [Usage::new(77, 3, Some(60), Some(5))]);
}

#[test]
fn a_finished_reply_and_one_that_never_reached_the_provider_leave_nothing() {
    let (meter, log) = meter();
    assert!(meter.follow(sending("req_1", 400)).finished());
    let refused = [
        Error::Connect("refused".to_owned()),
        Error::Status {
            status: 429,
            message: "slow down".to_owned(),
            retry_after_ms: None,
            api_error: None,
        },
    ];
    for error in refused {
        meter.follow(sending("req_2", 400)).failed(&error);
    }
    assert!(log.estimates().is_empty());
}

#[test]
fn a_time_limit_and_an_error_after_the_first_word_leave_an_estimate() {
    let (meter, log) = meter();
    let slow = meter.follow(sending("req_1", 400));
    slow.failed(&Error::Timeout("too long".to_owned()));
    drop(slow);
    let broken = meter.follow(sending("req_2", 400));
    broken.heard(&text("1234"));
    broken.failed(&Error::Connect("reset".to_owned()));
    drop(broken);
    assert_eq!(log.estimates().len(), 2);
}

#[test]
fn the_last_reply_of_the_model_corrects_the_next_estimate() {
    let (meter, log) = meter();
    // It counted twice as many tokens as a quarter of the bytes, and used its cache.
    meter.emitter().gauge().note(&request("req_1", 400));
    let usage = Usage::new(200, 5, Some(150), None);
    meter.emitter().gauge().note(&response("req_1", usage));

    drop(meter.follow(sending("req_2", 800)));
    drop(meter.follow(Sending {
        purpose: Some("title".to_owned()),
        ..sending("side_1", 800)
    }));
    drop(meter.follow(Sending {
        model: ModelRef::new("mock", "other"),
        ..sending("req_3", 800)
    }));

    let expected = [
        Usage::new(400, 0, Some(200), None),
        Usage::new(400, 0, None, None),
        Usage::new(200, 0, None, None),
    ];
    assert_eq!(log.estimates(), expected);
}

#[test]
fn tries_that_are_cut_off_reach_a_limit_and_are_no_requests() {
    let log = Arc::new(Log::default());
    let price = Pricing::per_mtok(1.0, 1.0).expect("a price");
    let prices = PriceTable::new().with_model("mock", "m", price);
    let meter = Meter::limited(log, SpendCap::new(Some(1), Some(250), None), prices);
    for _ in 0..2 {
        drop(meter.follow(sending("req_1", 400)));
        assert_eq!(meter.tree.limit_reached(&meter.session), None);
    }
    drop(meter.follow(sending("req_1", 400)));
    let reached = meter.tree.limit_reached(&meter.session).expect("a limit");
    assert_eq!(reached.kind, servo_agent_plugin_sdk::SpendKind::Tokens);
}

#[test]
fn a_session_that_ends_records_what_is_out_once() {
    let (meter, log) = meter();
    let sent = meter.follow(sending("req_1", 400));
    let closing = meter.closing();
    meter.emitter().outstanding().close();
    assert!(closing.is_cancelled());
    assert_eq!(log.estimates().len(), 1);
    assert!(!sent.finished(), "it is recorded already");
    drop(sent);
    assert_eq!(log.estimates().len(), 1);
}

#[test]
fn a_killed_process_left_out_the_request_that_nothing_answered() {
    let events = |payloads: Vec<EventPayload>| -> Vec<Event> {
        let event = |payload| {
            let mut line = serde_json::to_value(payload).expect("JSON");
            line["seq"] = 1.into();
            line["ts"] = "2026-12-27T10:00:00.000Z".into();
            serde_json::from_value(line).expect("an event")
        };
        payloads.into_iter().map(event).collect()
    };
    let first = || {
        let usage = Usage::new(200, 5, None, None);
        vec![request("req_1", 400), response("req_1", usage)]
    };
    assert_eq!(left_out(&events(first())), None);

    let mut open = first();
    open.push(request("req_2", 800));
    let Some(CommittedPayload::ModelUnfinished { req_id, usage, .. }) =
        left_out(&events(open.clone()))
    else {
        panic!("one was out");
    };
    assert_eq!(req_id.as_str(), "req_2");
    assert_eq!(usage, Usage::new(400, 0, None, None));

    open.push(EventPayload::ModelUnfinished {
        req_id: ReqId::from("req_2"),
        purpose: None,
        provider: "mock".to_owned(),
        model: "m".to_owned(),
        usage,
        cache_ttl: None,
    });
    assert_eq!(left_out(&events(open)), None);
}
