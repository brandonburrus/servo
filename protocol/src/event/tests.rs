use super::*;
use crate::SystemRole;

fn warning() -> CommittedPayload {
    CommittedPayload::Warning {
        code: "truncated".to_owned(),
        message: "reply hit the token limit".to_owned(),
        hint: Some("raise providers.<name>.max_output".to_owned()),
    }
}

/// The log is one flat object per line: `seq` and `ts` sit beside the
/// fields, not under a nested payload.
#[test]
fn committed_events_are_flat_lines() {
    let event = Event::committed(7, "2026-12-09T10:00:00.000Z", warning());
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "seq": 7,
            "ts": "2026-12-09T10:00:00.000Z",
            "type": "session.warning",
            "code": "truncated",
            "message": "reply hit the token limit",
            "hint": "raise providers.<name>.max_output"
        })
    );
    assert_eq!(serde_json::from_value::<Event>(json).unwrap(), event);
}

/// The spec names types with dots; `snake_case` would silently produce
/// `user_message` and break every existing log.
#[test]
fn type_names_are_dotted() {
    let payload = CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg_1"),
        content: vec![ContentPart::Text {
            text: "hello".to_owned(),
        }],
        steered: false,
        queue_id: None,
    };
    let line =
        serde_json::to_string(&Event::committed(1, "2026-12-09T10:00:00.000Z", payload)).unwrap();
    assert_eq!(
        line,
        r#"{"seq":1,"ts":"2026-12-09T10:00:00.000Z","type":"user.message","msg_id":"msg_1","content":[{"type":"text","text":"hello"}]}"#
    );
}

/// A message that opened its turn writes exactly the line it always did, so
/// a log from before steering reads back unchanged.
#[test]
fn a_user_message_that_opened_its_turn_is_not_steered() {
    let line =
        r#"{"type":"user.message","msg_id":"msg_1","content":[{"type":"text","text":"hello"}]}"#;
    let EventPayload::UserMessage { steered, .. } = serde_json::from_str(line).unwrap() else {
        panic!("a user message");
    };
    assert!(!steered, "an absent flag is a message that opened a turn");
}

#[test]
fn a_developer_message_round_trips_as_its_own_event() {
    let payload = EventPayload::DeveloperMessage {
        prompt_changes: Vec::new(),
        msg_id: MsgId::from("msg_2"),
        content: "a job settled".to_owned(),
        trigger: None,
        steered: false,
        quiet: false,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "type": "developer.message",
            "msg_id": "msg_2",
            "content": "a job settled"
        })
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload.clone()
    );
}

#[test]
fn a_wake_trigger_round_trips_and_is_absent_when_none() {
    let payload = EventPayload::DeveloperMessage {
        prompt_changes: Vec::new(),
        msg_id: MsgId::from("msg_3"),
        content: "the job settled".to_owned(),
        trigger: Some(WakeTrigger::BackgroundJobs { count: 2 }),
        steered: false,
        quiet: false,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(
        json["trigger"],
        serde_json::json!({"kind": "background_jobs", "count": 2})
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
    let plain = EventPayload::DeveloperMessage {
        prompt_changes: Vec::new(),
        msg_id: MsgId::from("msg_4"),
        content: "not a wake".to_owned(),
        trigger: None,
        steered: false,
        quiet: false,
    };
    let json = serde_json::to_value(&plain).unwrap();
    assert!(json.get("trigger").is_none());
}

#[test]
fn a_background_jobs_wake_trigger_keeps_its_wire_shape() {
    let trigger = WakeTrigger::BackgroundJobs { count: 2 };
    assert_eq!(
        serde_json::to_string(&trigger).unwrap(),
        r#"{"kind":"background_jobs","count":2}"#
    );
    assert_eq!(
        serde_json::from_str::<WakeTrigger>(r#"{"kind":"background_jobs","count":2}"#).unwrap(),
        trigger
    );
    assert_eq!(
        serde_json::from_str::<WakeTrigger>(
            r#"{"kind":"background_jobs","count":2,"from_a_newer_build":true}"#
        )
        .unwrap(),
        trigger,
        "extra fields on a known trigger stay ignored as before"
    );
}

#[test]
fn an_unknown_wake_trigger_keeps_its_kind_and_metadata() {
    let raw = r#"{"kind":"future_trigger","zeta":1,"alpha":{"nested":[true,"x"]},"label":"new"}"#;
    let trigger = serde_json::from_str::<WakeTrigger>(raw).expect("unknown trigger is readable");
    let WakeTrigger::Unknown {
        ref kind,
        ref fields,
    } = trigger
    else {
        panic!("an unknown kind does not become a known trigger");
    };
    assert_eq!(kind, "future_trigger");
    assert_eq!(fields.get("label"), Some(&Value::String("new".to_owned())));
    assert_eq!(fields.get("zeta"), Some(&Value::from(1)));
    assert_eq!(
        fields.get("alpha"),
        Some(&serde_json::json!({"nested": [true, "x"]}))
    );
    let rewritten = serde_json::to_string(&trigger).unwrap();
    assert_eq!(
        rewritten,
        r#"{"kind":"future_trigger","alpha":{"nested":[true,"x"]},"label":"new","zeta":1}"#
    );
    assert_eq!(
        serde_json::from_str::<WakeTrigger>(&rewritten).unwrap(),
        trigger
    );
    assert_eq!(
        serde_json::to_string(&trigger).unwrap(),
        rewritten,
        "rewriting an unknown trigger is deterministic"
    );

    let payload = EventPayload::DeveloperMessage {
        prompt_changes: Vec::new(),
        msg_id: MsgId::from("msg_5"),
        content: "a newer trigger spoke".to_owned(),
        steered: false,
        trigger: Some(trigger),
        quiet: false,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(
        json["trigger"],
        serde_json::json!({
            "kind": "future_trigger",
            "alpha": {"nested": [true, "x"]},
            "label": "new",
            "zeta": 1
        })
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

#[test]
fn an_unknown_wake_trigger_may_carry_no_extra_fields() {
    let trigger = serde_json::from_str::<WakeTrigger>(r#"{"kind":"bare_future"}"#).unwrap();
    assert_eq!(
        trigger,
        WakeTrigger::Unknown {
            kind: "bare_future".to_owned(),
            fields: BTreeMap::new(),
        }
    );
    assert_eq!(
        serde_json::to_string(&trigger).unwrap(),
        r#"{"kind":"bare_future"}"#
    );
}

#[test]
fn a_wake_trigger_without_a_valid_kind_or_count_is_refused() {
    for raw in [
        r#"{"count":2}"#,
        r#"{"kind":4}"#,
        r#"{"kind":null}"#,
        r#"{"kind":"background_jobs"}"#,
        r#"{"kind":"background_jobs","count":"two"}"#,
        r#"{"kind":"background_jobs","count":-1}"#,
    ] {
        assert!(
            serde_json::from_str::<WakeTrigger>(raw).is_err(),
            "{raw} is not a valid wake trigger"
        );
    }
}

/// The flag is written only when set, and survives a round trip.
#[test]
fn a_steered_user_message_says_so_and_round_trips() {
    let payload = CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg_2"),
        content: vec![ContentPart::Text {
            text: "use the v2 api".to_owned(),
        }],
        steered: true,
        queue_id: None,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["steered"], true);
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        EventPayload::from(payload)
    );
}

/// What a record reads as and is written back as.
fn rewritten(line: &serde_json::Value) -> serde_json::Value {
    let record: CommittedPayload = serde_json::from_value(line.clone()).expect("a known record");
    serde_json::to_value(record).unwrap()
}

/// Only what is out of the ordinary is written, and all of it survives a round trip.
#[test]
fn a_queued_message_is_a_flat_dotted_line() {
    let plain = serde_json::json!({
        "type": "message.queued", "queue_id": "queue_1", "text": "and the docs",
    });
    assert_eq!(rewritten(&plain), plain);
    let full = serde_json::json!({
        "type": "message.queued", "queue_id": "queue_2", "text": "like this",
        "attachments": [{
            "type": "image", "media_type": "image/png", "blob": "sha256:ab", "name": "shot.png",
        }],
        "expand": [{"start": 0, "end": 4}],
        "steering": true, "front": true,
    });
    assert_eq!(rewritten(&full), full);
}

#[test]
fn a_withdrawn_message_says_why_it_left_the_queue() {
    for why in ["taken", "dropped", "refused", "interrupted"] {
        let line = serde_json::json!({
            "type": "message.withdrawn", "queue_id": "queue_1", "why": why,
        });
        assert_eq!(rewritten(&line), line);
    }
}

#[test]
fn a_withdrawal_for_a_reason_nobody_wrote_is_not_read() {
    let line = serde_json::json!({
        "type": "message.withdrawn", "queue_id": "queue_1", "why": "bored",
    });
    assert!(serde_json::from_value::<EventPayload>(line).is_err());
}

/// Delivery and "no longer queued" are one record, so a crash cannot come between them.
#[test]
fn a_message_that_waited_names_what_it_was_queued_as() {
    let line = serde_json::json!({
        "type": "user.message", "msg_id": "msg_2",
        "content": [{"type": "text", "text": "and the docs"}], "queue_id": "queue_1",
    });
    assert_eq!(rewritten(&line), line);
}

/// Words from somewhere else are a record of their own, so that nothing that looks for
/// the owner's finds them.
#[test]
fn a_message_from_elsewhere_names_where_and_what_it_waited_as() {
    let words = serde_json::json!([{"type": "text", "text": "it crashes"}]);
    let line = serde_json::json!({
        "type": "outside.message", "msg_id": "msg_2", "content": words, "from": "acme/app#7",
    });
    assert_eq!(rewritten(&line), line);
    let line = serde_json::json!({
        "type": "outside.message", "msg_id": "msg_2", "content": words, "from": "acme/app#7",
        "steered": true, "queue_id": "queue_1",
    });
    assert_eq!(rewritten(&line), line);
    let queued = serde_json::json!({
        "type": "message.queued", "queue_id": "queue_1", "text": "it crashes",
        "from": "acme/app#7",
    });
    assert_eq!(rewritten(&queued), queued);
}

#[test]
fn a_message_from_elsewhere_that_does_not_say_where_is_not_read() {
    let line = serde_json::json!({
        "type": "outside.message", "msg_id": "msg_2",
        "content": [{"type": "text", "text": "it crashes"}],
    });
    assert!(serde_json::from_value::<EventPayload>(line).is_err());
}

/// An edit is a flat `context.edit` line whose op is lower-case, and a `drop`
/// carries no text: an absent field must not appear as `null`.
#[test]
fn a_context_edit_is_a_flat_dotted_line() {
    let drop = EventPayload::ContextEdit {
        edit: crate::ContextEdit {
            op: ContextOp::Drop,
            msg_ids: vec![MsgId::from("msg_1"), MsgId::from("msg_3")],
            text: None,
            owner: None,
        },
    };
    let json = serde_json::to_value(&drop).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "context.edit", "op": "drop", "msg_ids": ["msg_1", "msg_3"]})
    );
    assert_eq!(serde_json::from_value::<EventPayload>(json).unwrap(), drop);

    let summarize = EventPayload::ContextEdit {
        edit: crate::ContextEdit {
            op: ContextOp::Summarize,
            msg_ids: vec![MsgId::from("msg_1")],
            text: Some("the build was fixed".to_owned()),
            owner: None,
        },
    };
    let json = serde_json::to_value(&summarize).unwrap();
    assert_eq!(json["op"], "summarize");
    assert_eq!(json["text"], "the build was fixed");
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        summarize
    );
}

/// A reader must refuse an op it does not know rather than guess what the
/// edit meant: the view is derived from these lines.
#[test]
fn an_unknown_context_op_is_not_read() {
    let line = serde_json::json!({"type": "context.edit", "op": "shuffle", "msg_ids": []});
    assert!(serde_json::from_value::<EventPayload>(line).is_err());
}

/// Transient events are broadcast only, so they carry no `seq`.
#[test]
fn transient_events_omit_seq_and_ts() {
    let payload = TransientPayload::ToolOutput {
        call_id: CallId::from("call_1"),
        data: "out".to_owned(),
    };
    assert!(!Event::transient(payload.clone()).is_committed());
    let json = serde_json::to_value(Event::transient(payload.clone())).unwrap();
    assert!(json.get("seq").is_none());
    assert!(json.get("ts").is_none());
    assert_eq!(json["type"], "tool.output");
    let read: Event = serde_json::from_value(json).unwrap();
    assert_eq!(read.payload, EventPayload::Transient(payload));
    assert!(!read.is_committed());
}

/// A committed event's number and time travel together, and a transient one has
/// neither.
#[test]
fn a_committed_event_carries_one_stamp() {
    let event = Event::committed(7, "2026-12-09T10:00:00.000Z", warning());
    let stamp = event.stamp.as_ref().unwrap();
    assert_eq!(
        (stamp.seq, stamp.ts.as_str()),
        (7, "2026-12-09T10:00:00.000Z")
    );
    assert_eq!(event.seq(), Some(7));
    assert_eq!(event.ts(), Some("2026-12-09T10:00:00.000Z"));
    assert_eq!(
        serde_json::to_string(&event).unwrap(),
        r#"{"seq":7,"ts":"2026-12-09T10:00:00.000Z","type":"session.warning","code":"truncated","message":"reply hit the token limit","hint":"raise providers.<name>.max_output"}"#
    );

    let transient = Event::transient(TransientPayload::ToolOutput {
        call_id: CallId::from("call_1"),
        data: "out".to_owned(),
    });
    assert_eq!(transient.stamp, None);
    assert_eq!((transient.seq(), transient.ts()), (None, None));
}

#[test]
fn a_line_without_a_time_loads_with_an_empty_one_and_writes_back_unchanged() {
    let line = r#"{"seq":3,"type":"session.warning","code":"c","message":"m"}"#;
    let event: Event = serde_json::from_str(line).unwrap();
    assert_eq!(event.stamp.as_ref().unwrap().ts, "");
    assert_eq!((event.seq(), event.ts()), (Some(3), None));
    assert_eq!(serde_json::to_string(&event).unwrap(), line);
}

/// A damaged envelope is corruption to report, not an event without a stamp.
#[test]
fn a_line_with_a_malformed_stamp_is_refused() {
    for envelope in [r#""seq":"3""#, r#""seq":-1"#, r#""seq":3,"ts":5"#] {
        let line = format!(r#"{{{envelope},"type":"session.warning","code":"c","message":"m"}}"#);
        assert!(serde_json::from_str::<Event>(&line).is_err(), "{line}");
    }
}

/// The committed and transient vocabularies are disjoint on the wire too: a
/// payload the log may keep never decodes as one the broadcast alone carries,
/// and the reverse.
#[test]
fn committed_and_transient_payloads_do_not_cross() {
    let delta = serde_json::json!({
        "type": "model.delta",
        "req_id": "req_1",
        "text": "hi",
    });
    assert!(serde_json::from_value::<CommittedPayload>(delta).is_err());
    let warning = serde_json::json!({
        "type": "session.warning",
        "code": "test",
        "message": "careful",
    });
    assert!(serde_json::from_value::<TransientPayload>(warning).is_err());
}

#[test]
fn optional_fields_are_omitted() {
    let payload = EventPayload::ModelRetry {
        req_id: ReqId::from("req_1"),
        attempt: 1,
        max_attempts: None,
        error_kind: ErrorKind::new(ErrorKind::CONNECT),
        status: None,
        retry_in_ms: 1000,
        message: None,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert!(json.get("status").is_none());
    assert!(json.get("max_attempts").is_none());
    assert!(json.get("message").is_none());
    assert_eq!(json["type"], "model.retry");
    assert_eq!(json["error_kind"], "connect");
}

/// A log written before a retry said its reason or its limit still reads.
#[test]
fn a_retry_with_no_reason_or_limit_reads() {
    let old = serde_json::json!({
        "type": "model.retry",
        "req_id": "req_3",
        "attempt": 1,
        "error_kind": "http_status",
        "status": 429,
        "retry_in_ms": 60000,
    });
    let payload: CommittedPayload = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(
        &payload,
        CommittedPayload::ModelRetry {
            max_attempts: None,
            message: None,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(&payload).unwrap(), old);
}

/// Reasoning is its own field rather than more `text`: a surface that draws
/// one and not the other has to be able to tell them apart.
#[test]
fn a_delta_of_thought_carries_no_text() {
    let payload = TransientPayload::ModelDelta {
        req_id: ReqId::from("req_1"),
        block: None,
        reasoning: Some("weighing it".to_owned()),
        text: None,
        tool_call_delta: None,
        opaque: None,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["reasoning"], "weighing it");
    assert!(json.get("text").is_none());
    assert_eq!(
        serde_json::from_value::<TransientPayload>(json).unwrap(),
        payload
    );
}

/// A reply that thought says so and says how long the wait was; one that did
/// not carries neither field, so an endpoint that never reasons reads as it
/// always did.
#[test]
fn a_reply_records_its_reasoning_and_the_wait_for_it() {
    let payload = EventPayload::ModelResponse {
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_1"),
        blocks: vec![
            AssistantBlock::reasoning("counting", None),
            AssistantBlock::text("done"),
        ],
        finish_reason: FinishReason::new(FinishReason::STOP),
        usage: Usage::default(),
        latency_ms: 900,
        thought_ms: Some(6400),
        reply_blob: Some(BlobRef::new("sha256:raw")),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["blocks"][0]["type"], "reasoning");
    assert_eq!(json["blocks"][0]["text"], "counting");
    assert_eq!(json["thought_ms"], 6400);
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );

    let quiet = EventPayload::ModelResponse {
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_1"),
        blocks: vec![AssistantBlock::text("done")],
        finish_reason: FinishReason::new(FinishReason::STOP),
        usage: Usage::default(),
        latency_ms: 900,
        thought_ms: None,
        reply_blob: Some(BlobRef::new("sha256:raw")),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    };
    let json = serde_json::to_value(&quiet).unwrap();
    assert_eq!(json["blocks"].as_array().unwrap().len(), 1);
    assert!(json.get("thought_ms").is_none());
}

/// The two outcomes are not the same shape: a stopped group has nothing to
/// explain, and an unverified one does.
#[test]
fn a_reaped_command_round_trips() {
    let stopped = EventPayload::CommandReaped {
        pid: 4711,
        outcome: ReapOutcome::Stopped,
        reason: None,
        session_id: None,
    };
    let json = serde_json::to_value(&stopped).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "command.reaped", "pid": 4711, "outcome": "stopped"})
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        stopped
    );

    let unverified = EventPayload::CommandReaped {
        pid: 4711,
        outcome: ReapOutcome::Unverified,
        reason: Some("the group started 3600s away from the record".to_owned()),
        session_id: None,
    };
    let json = serde_json::to_value(&unverified).unwrap();
    assert_eq!(json["type"], "command.reaped");
    assert_eq!(json["outcome"], "unverified");
    assert!(
        json["reason"].as_str().unwrap().contains("3600s"),
        "the reason is part of the record"
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        unverified
    );
}

/// A resumed session that settles a descendant's group records whose it was,
/// and the id survives a write and a read of the log.
#[test]
fn a_reaped_descendants_command_names_its_session() {
    let json = serde_json::json!({
        "type": "command.reaped",
        "pid": 4711,
        "outcome": "stopped",
        "session_id": "ses_child"
    });
    let payload: EventPayload = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&payload).unwrap(),
        json,
        "the session the group belonged to is part of the record"
    );
}

/// Logs written before the field existed hold records without it. They must
/// still read, and reading then writing one must not add a key, so a log
/// rewritten by a newer reader is the log an older one wrote.
#[test]
fn a_reaped_record_without_a_session_reads_and_writes_back_unchanged() {
    for old in [
        r#"{"type":"command.reaped","pid":4711,"outcome":"stopped"}"#,
        r#"{"type":"command.reaped","pid":4711,"outcome":"unverified","reason":"gone"}"#,
    ] {
        let payload: EventPayload = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&payload).unwrap(), old);
    }
    let explicit_null: EventPayload = serde_json::from_str(
        r#"{"type":"command.reaped","pid":4711,"outcome":"stopped","session_id":null}"#,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_string(&explicit_null).unwrap(),
        r#"{"type":"command.reaped","pid":4711,"outcome":"stopped"}"#,
        "a null reads as absent and is not written back"
    );
}

/// An id is a string: a record that names the session some other way is
/// refused rather than read as the session's own command.
#[test]
fn a_reaped_record_with_a_session_that_is_not_an_id_is_refused() {
    let wrong = r#"{"type":"command.reaped","pid":4711,"outcome":"stopped","session_id":7}"#;
    assert!(serde_json::from_str::<EventPayload>(wrong).is_err());
}

/// A resume before anything was recovered, and without a model override, is
/// the common shape: the two optional fields must not appear as `null`.
#[test]
fn a_resume_event_round_trips() {
    let payload = EventPayload::SessionResumed {
        system_prompt_layout: None,
        schema_version: EVENT_SCHEMA_VERSION,
        recovered_events: 12,
        dropped_bytes: 0,
        servo_version: "0.1.0".to_owned(),
        system_prompt_sha256: Sha256Hex::new("abc"),
        system_prompt_blob: BlobRef::new("sha256:abc"),
        model: None,
        provider: None,
        reasoning_effort: None,
        executor: None,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["type"], "session.resumed");
    assert_eq!(json["schema_version"], EVENT_SCHEMA_VERSION);
    assert!(json.get("model").is_none());
    assert!(json.get("provider").is_none());
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload.clone()
    );

    // A record written before `session.resumed` carried the version reads
    // as the only schema this build knows.
    let mut legacy = serde_json::to_value(&payload).unwrap();
    legacy.as_object_mut().unwrap().remove("schema_version");
    assert_eq!(
        serde_json::from_value::<EventPayload>(legacy).unwrap(),
        payload
    );
}

#[test]
fn reasoning_effort_events_round_trip_and_omit_when_unset() {
    let changed = EventPayload::ReasoningChanged {
        reasoning_effort: Some(ReasoningEffort::parse("high").unwrap()),
    };
    let json = serde_json::to_value(&changed).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "reasoning.changed", "reasoning_effort": "high"})
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        changed
    );
    let cleared = EventPayload::ReasoningChanged {
        reasoning_effort: None,
    };
    let json = serde_json::to_value(&cleared).unwrap();
    assert_eq!(json, serde_json::json!({"type": "reasoning.changed"}));
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        cleared
    );
}

#[test]
fn resume_records_an_effort_override_and_model_request_records_effort() {
    let resume = EventPayload::SessionResumed {
        system_prompt_layout: None,
        schema_version: EVENT_SCHEMA_VERSION,
        recovered_events: 0,
        dropped_bytes: 0,
        servo_version: "0.1.0".to_owned(),
        system_prompt_sha256: Sha256Hex::new("abc"),
        system_prompt_blob: BlobRef::new("sha256:abc"),
        model: None,
        provider: None,
        reasoning_effort: Some(ReasoningEffort::parse("low").unwrap()),
        executor: None,
    };
    let json = serde_json::to_value(&resume).unwrap();
    assert_eq!(json["reasoning_effort"], "low");
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        resume
    );

    let request = EventPayload::ModelRequest {
        shared_prompt: None,
        cache_ttl: None,
        cache_key: None,
        max_output_tokens: None,
        thinking_digest: None,
        turn_id: TurnId::from("turn_1"),
        req_id: ReqId::from("req_1"),
        attempt: 1,
        provider: "local".to_owned(),
        api: "chat_completions".to_owned(),
        encoder_version: 4,
        model: "gpt-5".to_owned(),
        reasoning_effort: Some(ReasoningEffort::parse("high").unwrap()),
        message_ids: Vec::new(),
        message_count: 0,
        message_ids_hash: 0,
        context_policy: None,
        context_edits: 0,
        messages_blob: None,
        tools_blob: None,
        params: Map::new(),
        system_prompt_sha256: Sha256Hex::new("abc"),
        body_sha256: Sha256Hex::new("def"),
        body_len: 12,
        cache_markers: false,
        dialect: Default::default(),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["reasoning_effort"], "high");
    // Off is absent, so a log written before the field existed reads back the
    // same and its recorded fingerprint still verifies.
    assert!(json.get("cache_markers").is_none(), "{json}");
    assert_eq!(
        serde_json::from_value::<EventPayload>(json.clone()).unwrap(),
        request
    );
    let mut marked = json;
    marked["cache_markers"] = true.into();
    let EventPayload::ModelRequest { cache_markers, .. } =
        serde_json::from_value::<EventPayload>(marked).unwrap()
    else {
        panic!("a request reads back as a request");
    };
    assert!(cache_markers);
}

/// `-m` on a resume has to be readable from the log, or a reader cannot tell
/// which model produced the turns that follow.
#[test]
fn a_resume_event_keeps_the_model_override() {
    let payload = EventPayload::SessionResumed {
        system_prompt_layout: None,
        schema_version: EVENT_SCHEMA_VERSION,
        recovered_events: 3,
        dropped_bytes: 17,
        servo_version: "0.1.0".to_owned(),
        system_prompt_sha256: Sha256Hex::new("abc"),
        system_prompt_blob: BlobRef::new("sha256:abc"),
        model: Some("gpt-5".to_owned()),
        provider: Some("local".to_owned()),
        reasoning_effort: None,
        executor: None,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["model"], "gpt-5");
    assert_eq!(json["dropped_bytes"], 17);
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

/// A switch names all three parts, because the model alone does not say which
/// endpoint served it or which encoder wrote the bytes.
#[test]
fn a_model_change_round_trips() {
    let payload = EventPayload::ModelChanged {
        provider: "local".to_owned(),
        model: "gpt-5".to_owned(),
        api: "chat_completions".to_owned(),
        reason: crate::ModelChangeReason::Owner,
        from: None,
        error_kind: None,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["type"], "model.changed");
    assert_eq!(json["model"], "gpt-5");
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

/// A refused steer names the turn it left; there is no message to fold.
#[test]
fn a_refused_steer_names_its_turn_and_round_trips() {
    let payload = EventPayload::SteerRefused {
        turn_id: TurnId::from("t1".to_owned()),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "steer.refused", "turn_id": "t1"})
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

/// A rename is one flat line, and the only field is the name.
#[test]
fn a_rename_is_a_flat_dotted_line() {
    let payload = EventPayload::SessionRenamed {
        title: "fix the parser".to_owned(),
        generated: false,
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "session.renamed", "title": "fix the parser"})
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
    let missing = serde_json::json!({"type": "session.renamed"});
    assert!(serde_json::from_value::<EventPayload>(missing).is_err());

    let generated = EventPayload::SessionRenamed {
        title: "Fix the parser".to_owned(),
        generated: true,
    };
    let json = serde_json::to_value(&generated).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "session.renamed", "title": "Fix the parser", "generated": true})
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        generated
    );
}

#[test]
fn ids_are_transparent_strings() {
    assert_eq!(
        serde_json::to_value(CallId::from("call_1")).unwrap(),
        serde_json::json!("call_1")
    );
    assert_eq!(CallId::from("call_1").as_str(), "call_1");
}

/// A command a person ran is three flat dotted lines: its start, its live
/// output, and its end. The end is the `tool.finished` fields plus the message
/// it became and the command itself, and an absent exit code or signal is
/// omitted rather than written as `null`.
#[test]
fn a_persons_command_is_flat_dotted_lines_that_round_trip() {
    let started = EventPayload::ShellStarted {
        shell_id: CallId::from("shell_3"),
        command: "ls -la".to_owned(),
        timeout_s: 120,
    };
    let json = serde_json::to_value(&started).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "type": "shell.started",
            "shell_id": "shell_3",
            "command": "ls -la",
            "timeout_s": 120,
        })
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        started
    );

    let output = TransientPayload::ShellOutput {
        shell_id: CallId::from("shell_3"),
        data: "total 0\n".to_owned(),
    };
    let json = serde_json::to_value(&output).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "shell.output", "shell_id": "shell_3", "data": "total 0\n"})
    );
    assert_eq!(
        serde_json::from_value::<TransientPayload>(json).unwrap(),
        output
    );

    let finished = EventPayload::ShellFinished {
        shell_id: CallId::from("shell_3"),
        msg_id: MsgId::from("msg_4"),
        command: "ls -la".to_owned(),
        outcome: ExecOutcome {
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 12,
            output_inline: "total 0\n".to_owned(),
            output_path: None,
            output_bytes: 8,
            output_lines: 1,
            binary: false,
            job: None,
        },
    };
    let json = serde_json::to_value(&finished).unwrap();
    assert_eq!(json["type"], "shell.finished");
    assert_eq!(json["msg_id"], "msg_4");
    assert_eq!(json["command"], "ls -la");
    assert!(json.get("signal").is_none(), "an absent signal is omitted");
    assert!(json.get("output_path").is_none());
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        finished
    );
}

/// A result with every optional field set reads back whole, so a command a
/// signal killed and a spilled output survive a resume.
#[test]
fn a_persons_command_that_was_killed_keeps_its_signal_and_spill() {
    let finished = EventPayload::ShellFinished {
        shell_id: CallId::from("shell_9"),
        msg_id: MsgId::from("msg_10"),
        command: "sleep 99".to_owned(),
        outcome: ExecOutcome {
            exit_code: None,
            signal: Some(15),
            timed_out: true,
            interrupted: false,
            duration_ms: 30_000,
            output_inline: "[output omitted]".to_owned(),
            output_path: Some("/s/outputs/bash-2.txt".to_owned()),
            output_bytes: 900_000,
            output_lines: 20_000,
            binary: false,
            job: None,
        },
    };
    let json = serde_json::to_value(&finished).unwrap();
    assert_eq!(json["signal"], 15);
    assert_eq!(json["output_path"], "/s/outputs/bash-2.txt");
    assert!(json.get("exit_code").is_none());
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        finished
    );
}

/// Events a newer build wrote must survive a read and a write instead of
/// turning the line into a corrupt record or dropping fields.
#[test]
fn an_unknown_event_type_keeps_its_payload_verbatim() {
    let line =
        r#"{"seq":4,"ts":"2026-08-01T00:00:00Z","type":"future.happened","detail":{"b":2,"a":1}}"#;
    let event: Event = serde_json::from_str(line).unwrap();
    let EventPayload::Unknown { r#type, raw } = &event.payload else {
        panic!("expected an unknown payload");
    };
    assert_eq!(r#type, "future.happened");
    assert_eq!(
        serde_json::from_str::<Value>(raw.get()).unwrap(),
        serde_json::json!({"type": "future.happened", "detail": {"b": 2, "a": 1}})
    );
    let written = serde_json::to_string(&event).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&written).unwrap(),
        serde_json::json!({
            "seq": 4,
            "ts": "2026-08-01T00:00:00Z",
            "type": "future.happened",
            "detail": {"b": 2, "a": 1},
        })
    );
    assert_eq!(serde_json::from_str::<Event>(&written).unwrap(), event);
}

#[test]
fn logged_keeps_an_unknown_record_typed_and_migrates_v1_known_records() {
    let unknown_line =
        r#"{"seq":9,"ts":"2026-08-01T00:00:09Z","type":"future.happened","detail":{"b":2,"a":1}}"#;
    let record = Logged::parse_line(unknown_line.as_bytes()).unwrap();
    let Logged::Unknown {
        seq: Some(9),
        ts: Some(ts),
        r#type,
        raw,
    } = &record
    else {
        panic!("expected an unknown logged record, got {record:?}");
    };
    assert_eq!(ts, "2026-08-01T00:00:09Z");
    assert_eq!(r#type, "future.happened");
    assert_eq!(
        serde_json::from_str::<Value>(raw.get()).unwrap(),
        serde_json::json!({"type": "future.happened", "detail": {"b": 2, "a": 1}})
    );
    assert_eq!(record.event_type(), "future.happened");
    assert!(matches!(
        record.into_event().payload,
        EventPayload::Unknown { .. }
    ));

    let warning = br#"{"seq":2,"ts":"2026-08-01T00:00:02Z","type":"warning","code":"truncated","message":"reply hit the token limit"}"#;
    let record = Logged::parse_line(warning).unwrap();
    assert!(matches!(record, Logged::Known(_)));
    assert_eq!(record.event_type(), "session.warning");
    assert_eq!(
        record.into_event().payload,
        EventPayload::Warning {
            code: "truncated".to_owned(),
            message: "reply hit the token limit".to_owned(),
            hint: None,
        }
    );
}

#[test]
fn the_header_names_the_schema_and_writer_of_a_log() {
    let line = br#"{"seq":1,"ts":"2026-09-01T10:00:00Z","type":"session.created","schema_version":2,"servo_version":"9.9.9"}"#;
    assert_eq!(
        log_schema(line).unwrap(),
        Some(LogSchema {
            version: 2,
            written_by: Some("9.9.9".to_owned()),
        })
    );
    let without_writer = br#"{"type":"session.created","schema_version":1}"#;
    assert_eq!(
        log_schema(without_writer).unwrap(),
        Some(LogSchema {
            version: 1,
            written_by: None,
        })
    );
    let resumed =
        br#"{"seq":9,"type":"session.resumed","schema_version":3,"servo_version":"9.9.9"}"#;
    let by = log_schema(resumed).unwrap().expect("a header");
    assert_eq!((by.version, by.written_by.as_deref()), (3, Some("9.9.9")));
}

#[test]
fn a_record_mentioning_session_created_is_not_a_header() {
    let line = br#"{"seq":2,"type":"user.message","msg_id":"m1","content":[{"type":"text","text":"session.created"}],"steered":false}"#;
    assert_eq!(log_schema(line).unwrap(), None);
    let malformed_header = br#"{"type":"session.created","schema_version":"two"}"#;
    assert_eq!(log_schema(malformed_header).unwrap(), None);
}

/// A known tag with the wrong shape is still corrupt: the fallback is only
/// for a type this build does not know.
#[test]
fn a_known_type_still_validates_its_fields() {
    let line = r#"{"type":"session.renamed","title":7}"#;
    assert!(serde_json::from_str::<EventPayload>(line).is_err());
}

/// The message a result became is how the model's view of it is edited, so a
/// result with no `msg_id` is a corrupt line, not a message with a missing id.
#[test]
fn a_persons_command_result_without_its_message_id_is_not_read() {
    let line = serde_json::json!({
        "type": "shell.finished", "shell_id": "shell_1", "command": "true",
        "timed_out": false, "interrupted": false, "duration_ms": 1,
        "output_inline": "", "output_bytes": 0, "output_lines": 0, "binary": false,
    });
    assert!(serde_json::from_value::<EventPayload>(line).is_err());
}

/// A hosted invocation nests in the tool call's log: `call_id` when a bash
/// call ran the shim, absent when no bash call hosted the invocation.
#[test]
fn a_command_invocation_records_where_it_came_from() {
    let hosted = EventPayload::CommandInvoked {
        call_id: Some(CallId::from("call_1")),
        invocation_id: InvocationId::from("inv_1"),
        name: "hello".to_owned(),
        argv: vec!["world".to_owned()],
    };
    assert_eq!(
        serde_json::to_value(&hosted).unwrap(),
        serde_json::json!({
            "type": "command.invoked",
            "call_id": "call_1",
            "invocation_id": "inv_1",
            "name": "hello",
            "argv": ["world"],
        })
    );
    let solo = EventPayload::CommandInvoked {
        call_id: None,
        invocation_id: InvocationId::from("inv_1"),
        name: "hello".to_owned(),
        argv: Vec::new(),
    };
    assert_eq!(
        serde_json::to_value(&solo).unwrap()["call_id"],
        serde_json::Value::Null
    );

    let finished = EventPayload::CommandFinished {
        invocation_id: InvocationId::from("inv_1"),
        exit_code: 2,
        duration_ms: 7,
    };
    let json = serde_json::to_value(&finished).unwrap();
    assert_eq!(json["type"], "command.finished");
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        finished
    );
}

fn reply_with(served: Option<ServedBy>, reasoning_details: Option<Vec<Value>>) -> EventPayload {
    EventPayload::ModelResponse {
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_1"),
        reasoning_details,
        served,
        blocks: vec![AssistantBlock::text("done")],
        finish_reason: FinishReason::new(FinishReason::STOP),
        usage: Usage {
            reasoning_tokens: Some(0),
            ..Usage::default()
        },
        latency_ms: 900,
        thought_ms: None,
        reply_blob: Some(BlobRef::new("sha256:raw")),
        reply_sha256: None,
        interrupted: false,
        reasoning_field: None,
    }
}

/// Who served a reply and the structured thought are recorded only when the
/// endpoint sent them, so every earlier log reads back as it always did.
#[test]
fn a_reply_records_who_served_it_and_its_reasoning_details() {
    let details = vec![serde_json::json!({"type": "reasoning.text", "text": "a"})];
    let payload = reply_with(
        Some(ServedBy {
            model: Some("gpt-5-2025-08-07".to_owned()),
            system_fingerprint: Some("fp_1".to_owned()),
            service_tier: None,
            routed: None,
        }),
        Some(details.clone()),
    );
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["served"]["model"], "gpt-5-2025-08-07");
    assert_eq!(json["served"]["system_fingerprint"], "fp_1");
    assert!(json["served"].get("service_tier").is_none(), "{json}");
    assert_eq!(json["reasoning_details"], serde_json::json!(details));
    assert_eq!(json["usage"]["reasoning_tokens"], 0);
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

#[test]
fn a_reply_without_either_field_serializes_without_them_and_reads_old_logs() {
    let json = serde_json::to_value(reply_with(None, None)).unwrap();
    assert!(json.get("served").is_none(), "{json}");
    assert!(json.get("reasoning_details").is_none(), "{json}");

    let mut legacy = json;
    legacy["usage"] = serde_json::json!({"input_tokens": 1, "output_tokens": 2});
    let EventPayload::ModelResponse {
        served,
        reasoning_details,
        usage,
        ..
    } = serde_json::from_value::<EventPayload>(legacy).unwrap()
    else {
        panic!("a reply reads back as a reply");
    };
    assert_eq!(served, None);
    assert_eq!(reasoning_details, None);
    assert_eq!(usage.reasoning_tokens, None);
}

#[test]
fn a_request_records_a_dialect_only_when_it_is_not_the_default() {
    let request = |dialect| EventPayload::ModelRequest {
        shared_prompt: None,
        cache_ttl: None,
        cache_key: None,
        max_output_tokens: None,
        thinking_digest: None,
        turn_id: TurnId::from("turn_1"),
        req_id: ReqId::from("req_1"),
        attempt: 1,
        provider: "local".to_owned(),
        api: "chat_completions".to_owned(),
        encoder_version: 4,
        model: "gpt-5".to_owned(),
        reasoning_effort: None,
        cache_markers: false,
        dialect,
        message_ids: Vec::new(),
        message_count: 0,
        message_ids_hash: 0,
        context_policy: None,
        context_edits: 0,
        messages_blob: None,
        tools_blob: None,
        params: Map::new(),
        system_prompt_sha256: Sha256Hex::new("abc"),
        body_sha256: Sha256Hex::new("def"),
        body_len: 12,
    };
    let plain = serde_json::to_value(request(Dialect::default())).unwrap();
    assert!(plain.get("dialect").is_none(), "{plain}");
    let EventPayload::ModelRequest { dialect, .. } =
        serde_json::from_value::<EventPayload>(plain).unwrap()
    else {
        panic!("a request reads back as a request");
    };
    assert!(dialect.is_default());

    let developer = Dialect {
        system_role: SystemRole::Developer,
        ..Dialect::default()
    };
    let json = serde_json::to_value(request(developer)).unwrap();
    assert_eq!(json["dialect"]["system_role"], "developer");
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        request(developer)
    );
}

#[test]
fn quota_and_context_length_are_error_kinds_of_their_own() {
    assert_eq!(ErrorKind::new(ErrorKind::QUOTA).as_str(), "quota");
    assert_eq!(
        ErrorKind::new(ErrorKind::CONTEXT_LENGTH).as_str(),
        "context_length"
    );
    assert_eq!(
        serde_json::to_value(ErrorKind::new(ErrorKind::QUOTA)).unwrap(),
        serde_json::json!("quota")
    );
}

#[test]
fn a_stop_kind_is_a_bare_string_and_open_to_new_values() {
    assert_eq!(
        serde_json::to_value(StopKind::new(StopKind::LIMIT)).unwrap(),
        serde_json::json!("limit")
    );
    assert_eq!(StopKind::new(StopKind::HOOK_FAULT).as_str(), "hook_fault");
    let unknown: StopKind = serde_json::from_value(serde_json::json!("curfew")).unwrap();
    assert_eq!(unknown.as_str(), "curfew");
}

#[test]
fn a_stop_writes_its_kind_and_hint_only_when_it_has_them() {
    let mut stop = StoppedBy::new("guard".to_owned(), "no".to_owned());
    let bare = serde_json::json!({ "plugin": "guard", "reason": "no" });
    assert_eq!(serde_json::to_value(&stop).unwrap(), bare);
    // A log written before the fields existed reads them as absent.
    assert_eq!(serde_json::from_value::<StoppedBy>(bare).unwrap(), stop);

    stop.kind = Some(StopKind::new(StopKind::LIMIT));
    stop.hint = Some("raise it".to_owned());
    let line = serde_json::json!({
        "plugin": "guard", "reason": "no", "kind": "limit", "hint": "raise it"
    });
    assert_eq!(serde_json::to_value(&stop).unwrap(), line);
    assert_eq!(serde_json::from_value::<StoppedBy>(line).unwrap(), stop);
}

#[test]
fn a_stop_kind_that_is_not_a_string_is_refused() {
    let line = serde_json::json!({ "plugin": "guard", "reason": "no", "kind": 4 });
    assert!(serde_json::from_value::<StoppedBy>(line).is_err());
}

/// `tool.finished` carries a result's annotations, and a line written before
/// they existed reads and writes without the key.
#[test]
fn a_finished_tool_keeps_its_annotations_and_an_old_record_has_none() {
    let old = serde_json::json!({
        "type": "tool.finished",
        "call_id": "call_1",
        "duration_ms": 1,
        "exit_code": 0,
        "timed_out": false,
        "interrupted": false,
        "output_inline": "out",
        "output_bytes": 3,
        "output_lines": 1,
        "binary": false,
        "shell_reset": false
    });
    let mut annotated = old.clone();
    annotated["annotations"] =
        serde_json::json!([{ "plugin": "p", "kind": "attached", "data": { "paths": ["a.md"] } }]);

    for json in [old, annotated] {
        let payload: EventPayload = serde_json::from_value(json.clone()).unwrap();
        let committed = CommittedPayload::known(&payload).unwrap();
        assert_eq!(serde_json::to_value(&committed).unwrap(), json);
    }
}

#[test]
fn a_notice_keeps_an_unknown_kind_verbatim() {
    assert_eq!(NoticeKind::new("compaction"), NoticeKind::Compaction);
    assert_eq!(NoticeKind::new("feedback"), NoticeKind::Feedback);
    assert_eq!(NoticeKind::Feedback.as_str(), "feedback");
    for note in GoalNote::ALL {
        let kind = NoticeKind::Goal(note);
        assert_eq!(NoticeKind::new(kind.as_str()), kind);
        assert!(note.head().starts_with("Goal "));
    }
    assert_eq!(
        NoticeKind::new("future"),
        NoticeKind::Other("future".to_owned())
    );
    let event = Event::committed(
        8,
        "2026-12-09T10:00:00.000Z",
        CommittedPayload::Notice {
            kind: NoticeKind::Other("future".to_owned()),
            message: "noted".to_owned(),
            models: Vec::new(),
        },
    );
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(json["type"], "session.notice");
    assert_eq!(json["kind"], "future");
    assert_eq!(serde_json::from_value::<Event>(json).unwrap(), event);
}

#[test]
fn an_old_warning_without_a_hint_decodes_with_none() {
    let line = br#"{"seq":3,"ts":"2026-08-01T00:00:03Z","type":"session.warning","code":"c","message":"m"}"#;
    assert_eq!(
        serde_json::from_slice::<Event>(line).unwrap().payload,
        EventPayload::Warning {
            code: "c".to_owned(),
            message: "m".to_owned(),
            hint: None,
        }
    );
}

/// The fields only some APIs need are absent from every
/// other request, so a log that never used one is unchanged.
#[test]
fn a_request_records_its_limit_lifetime_key_and_digest_only_when_set() {
    let bare = serde_json::json!({
        "type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1,
        "provider": "anthropic", "api": "messages", "encoder_version": 1, "model": "claude",
        "message_ids_hash": 0, "params": {}, "system_prompt_sha256": "abc",
        "body_sha256": "def", "body_len": 12,
    });
    let read: EventPayload = serde_json::from_value(bare.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), bare);

    let mut full = bare;
    full["max_output_tokens"] = serde_json::json!(8192);
    full["cache_ttl"] = serde_json::json!("1h");
    full["cache_key"] = serde_json::json!("ses_1");
    full["thinking_digest"] = serde_json::json!("fed");
    let read: EventPayload = serde_json::from_value(full.clone()).unwrap();
    let EventPayload::ModelRequest { cache_ttl, .. } = &read else {
        panic!("a request reads back as a request");
    };
    assert_eq!(*cache_ttl, Some(CacheTtl::OneHour));
    assert_eq!(serde_json::to_value(&read).unwrap(), full);

    full["cache_ttl"] = serde_json::json!("2h");
    assert!(serde_json::from_value::<EventPayload>(full).is_err());
}

#[test]
fn dropped_thinking_names_the_request_and_the_last_reply_it_covers() {
    let payload = EventPayload::ThinkingDropped {
        req_id: ReqId::from("req_2"),
        through: MsgId::from("msg_9"),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "thinking.dropped", "req_id": "req_2", "through": "msg_9"})
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

/// A surface that knows nothing of unsent messages reads the line it always has.
#[test]
fn the_list_of_what_waits_names_unsent_messages_only_when_there_are_some() {
    let changed = |unsent| {
        EventPayload::Transient(TransientPayload::QueueChanged {
            queue: Vec::new(),
            unsent,
        })
    };
    let plain = serde_json::to_value(changed(Vec::new())).expect("it is written");
    assert_eq!(
        plain,
        serde_json::json!({"type": "queue.changed", "queue": []})
    );
    let typed = 0..2;
    let unsent = UnsentInput::new(QueueId::new("queue_1"), "@a later")
        .with_attachments(vec!["a.png".to_owned()])
        .with_expand(vec![typed]);
    let line = serde_json::to_value(changed(vec![unsent.clone()])).expect("it is written");
    assert_eq!(
        line["unsent"],
        serde_json::json!([{
            "id": "queue_1", "text": "@a later", "attachments": ["a.png"],
            "expand": [{"start": 0, "end": 2}],
        }])
    );
    let read: EventPayload = serde_json::from_value(line).expect("it is read");
    assert_eq!(read, changed(vec![unsent]));
}

/// A log written before backups reads as the owner's choice, and one of theirs is written
/// as it was then.
#[test]
fn a_model_change_says_why_only_when_it_was_not_the_owner() {
    let owners = serde_json::json!({
        "type": "model.changed", "provider": "a", "model": "m", "api": "messages",
    });
    let read: CommittedPayload = serde_json::from_value(owners.clone()).expect("an older log");
    let CommittedPayload::ModelChanged { reason, .. } = &read else {
        panic!("{read:?}");
    };
    assert!(reason.is_owner());
    assert_eq!(serde_json::to_value(&read).expect("json"), owners);
    assert_eq!(
        EventPayload::from(read).backup_note(None, &crate::ModelNames::default()),
        None
    );

    let backup = serde_json::json!({
        "type": "model.changed", "provider": "b", "model": "n", "api": "messages",
        "reason": "backup", "from": {"provider": "a", "model": "m"}, "error_kind": "overloaded",
    });
    let read: CommittedPayload = serde_json::from_value(backup.clone()).expect("it reads");
    assert_eq!(serde_json::to_value(&read).expect("json"), backup);
    let read = EventPayload::from(read);
    assert_eq!(
        read.backup_note(Some("a/m"), &crate::ModelNames::default())
            .as_deref(),
        Some("a/m is not answering, using b/n as your backup for now")
    );
    assert_eq!(
        read.backup_note(Some("b/n"), &crate::ModelNames::default())
            .as_deref(),
        Some("a/m is not answering, back on b/n")
    );
}

#[test]
fn a_time_limit_wake_trigger_keeps_its_wire_shape() {
    let trigger = WakeTrigger::WakeTime { count: 2 };
    let written = r#"{"kind":"wake_time","count":2}"#;
    assert_eq!(serde_json::to_string(&trigger).unwrap(), written);
    assert_eq!(
        serde_json::from_str::<WakeTrigger>(written).unwrap(),
        trigger
    );
    assert!(serde_json::from_str::<WakeTrigger>(r#"{"kind":"wake_time"}"#).is_err());
}

#[test]
fn an_output_wake_trigger_keeps_its_wire_shape() {
    let trigger = WakeTrigger::JobOutput {
        job: "3".to_owned(),
    };
    let written = r#"{"kind":"job_output","job":"3"}"#;
    assert_eq!(serde_json::to_string(&trigger).unwrap(), written);
    assert_eq!(
        serde_json::from_str::<WakeTrigger>(written).unwrap(),
        trigger
    );
    assert!(serde_json::from_str::<WakeTrigger>(r#"{"kind":"job_output"}"#).is_err());
    assert!(serde_json::from_str::<WakeTrigger>(r#"{"kind":"job_output","job":3}"#).is_err());
}

#[test]
fn a_timer_trigger_says_how_long_it_waited() {
    let trigger = WakeTrigger::Timer { seconds: 600 };
    let written = r#"{"kind":"timer","seconds":600}"#;
    assert_eq!(serde_json::to_string(&trigger).unwrap(), written);
    assert_eq!(
        serde_json::from_str::<WakeTrigger>(written).unwrap(),
        trigger
    );
    assert!(serde_json::from_str::<WakeTrigger>(r#"{"kind":"timer"}"#).is_err());
}

const PROMPT: &str = "You are servo.\n\nCommands:\n- bash";

#[test]
fn a_prompt_is_cut_before_each_section() {
    let sections = [
        PromptSection::new("core.base", 0, 14),
        PromptSection::new("core.index", 16, 32),
    ];
    assert_eq!(
        PromptSection::pieces(PROMPT, &sections),
        [
            (Some("core.base"), "You are servo.\n"),
            (Some("core.index"), "Commands:\n- bash"),
        ]
    );
}

/// No sections, or ones that do not each begin a line of the text in order, name nothing.
#[test]
fn a_prompt_with_no_sections_to_trust_is_one_unnamed_piece() {
    let cases = [
        Vec::new(),
        vec![PromptSection::new("core.base", 3, 5)],
        vec![
            PromptSection::new("core.index", 16, 32),
            PromptSection::new("core.base", 0, 14),
        ],
        vec![PromptSection::new("core.base", 999, 1_000)],
    ];
    for sections in cases {
        assert_eq!(
            PromptSection::pieces(PROMPT, &sections),
            [(None, PROMPT)],
            "{sections:?}"
        );
    }
}

#[test]
fn what_the_owner_asked_for_with_a_button_stays_with_the_turn() {
    for raw in [
        r#"{"kind":"plugin","plugin":"p","cause":"c","asked":"Open it"}"#,
        r#"{"kind":"plugin","plugin":"p","cause":"c"}"#,
    ] {
        let trigger = serde_json::from_str::<WakeTrigger>(raw).unwrap();
        assert_eq!(serde_json::to_string(&trigger).unwrap(), raw);
    }
}
