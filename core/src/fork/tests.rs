use servo_agent_plugin_sdk::{
    BlobRef, CallId, CommittedPayload, ContentPart, FinishReason, MsgId, QueueId, ReqId, ToolCall,
    TurnId, Usage,
};

use super::*;

/// The id of the message that waited last in `shape`.
fn waits(shape: &str) -> QueueId {
    QueueId::from(format!("queue_{}", shape.matches('q').count()))
}

/// A log built from shorthand: `u` a user message, `d` a developer message,
/// `s` a turn started, `f`
/// a turn finished (`completed`), `i` one interrupted, `m` a model change, `q` a message
/// that waits, `w` a user message that is the one that waited last.
/// Turns are named in order, so `s` and `f` pair up the way a session
/// writes them.
fn log(shape: &str) -> Vec<Event> {
    let mut turn = 0;
    shape
        .chars()
        .enumerate()
        .map(|(index, kind)| {
            let payload = match kind {
                'u' | 'w' => CommittedPayload::UserMessage {
                    keyed: Vec::new(),
                    typed: None,
                    drafted: false,
                    msg_id: MsgId::from(format!("msg_{index}")),
                    content: vec![ContentPart::Text {
                        text: "hello".to_owned(),
                    }],
                    steered: false,
                    queue_id: (kind == 'w').then(|| waits(&shape[..index])),
                },
                'q' => CommittedPayload::MessageQueued {
                    keyed: Vec::new(),
                    reader: None,
                    typed: None,
                    queue_id: waits(&shape[..=index]),
                    text: "hello".to_owned(),
                    attachments: Vec::new(),
                    expand: Vec::new(),
                    excerpts: Vec::new(),
                    beside: Vec::new(),
                    steering: false,
                    front: false,
                    from: None,
                },
                'o' => CommittedPayload::OutsideMessage {
                    msg_id: MsgId::from(format!("msg_{index}")),
                    content: Vec::new(),
                    from: "acme/app#7".to_owned(),
                    steered: false,
                    queue_id: None,
                },
                'd' => CommittedPayload::DeveloperMessage {
                    prompt_changes: Vec::new(),
                    msg_id: MsgId::from(format!("msg_{index}")),
                    content: "wake".to_owned(),
                    trigger: None,
                    steered: false,
                    quiet: false,
                },
                's' => {
                    turn += 1;
                    CommittedPayload::TurnStarted {
                        turn_id: TurnId::from(format!("turn_{turn}")),
                    }
                }
                'f' | 'i' => CommittedPayload::TurnFinished {
                    turn_id: TurnId::from(format!("turn_{turn}")),
                    reason: if kind == 'f' {
                        TurnReason::Completed
                    } else {
                        TurnReason::Interrupted
                    },
                    stopped_by: None,
                },
                'm' => CommittedPayload::ModelChanged {
                    provider: "p".to_owned(),
                    model: "other".to_owned(),
                    api: "chat_completions".to_owned(),
                    reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
                    from: None,
                    error_kind: None,
                },
                'r' => CommittedPayload::SessionRenamed {
                    title: "a chosen name".to_owned(),
                    generated: false,
                },
                other => panic!("no record is spelled {other:?}"),
            };
            Event::committed(index as u64 + 1, "2026-12-18T10:00:00.000Z", payload)
        })
        .collect()
}

#[test]
fn the_latest_finished_turn_is_the_default_and_keeps_the_whole_log() {
    let events = log("usfusfm");
    let cut = cut(&events, None).expect("a cut");
    assert_eq!(
        cut,
        Cut {
            end: events.len(),
            turn: 2,
            reason: TurnReason::Completed,
        },
        "the model change after the last turn is how the session stands now"
    );
}

#[test]
fn an_earlier_turn_keeps_what_came_after_it_until_the_next_question() {
    let events = log("usfmusf");
    let cut = cut(&events, Some(1)).expect("a cut");
    assert_eq!(cut.turn, 1);
    assert_eq!(
        cut.end, 4,
        "the model change is kept and the next message is not"
    );
}

#[test]
fn a_developer_wake_is_the_next_turn_and_is_not_kept() {
    let events = log("usfdsf");
    let cut = cut(&events, Some(1)).expect("a cut");
    assert_eq!(cut.end, 3, "the wake is left to the fork's own turns");
}

#[test]
fn a_message_from_elsewhere_is_the_next_turn_and_is_not_kept() {
    let events = log("usfosf");
    let cut = cut(&events, Some(1)).expect("a cut");
    assert_eq!(cut.end, 3);
}

/// Over a connection every message is written down before its turn begins.
#[test]
fn a_message_that_waited_is_the_next_turn_from_where_it_was_asked() {
    for (shape, end) in [("usfqwsf", 3), ("usfmqmwsf", 4), ("usfqdwsf", 3)] {
        let cut = cut(&log(shape), Some(1)).expect("a cut");
        assert_eq!(cut.end, end, "{shape}");
    }
}

/// It never became a question, so what was chosen after it is how the session stands.
#[test]
fn a_message_that_nobody_read_does_not_end_what_is_kept() {
    let cut = cut(&log("usfqm"), None).expect("a cut");
    assert_eq!(cut.end, 5);
}

#[test]
fn a_rename_after_a_turn_is_kept_with_the_turn_it_followed() {
    let events = log("usfrusf");
    let cut = cut(&events, Some(1)).expect("a cut");
    assert_eq!(cut.end, 4, "the rename is kept and the next message is not");
}

#[test]
fn only_a_request_names_a_prompt_by_its_hash() {
    let events = log("r");
    assert!(
        cited_prompt(&events[0].payload).is_none(),
        "a rename names none"
    );
}

#[test]
fn a_rename_cites_nothing() {
    assert!(log("r")[0].payload.cited_blobs().is_empty());
}

#[test]
fn a_turn_that_is_running_is_passed_over_by_default_and_refused_by_number() {
    let events = log("usfus");
    let cut = cut(&events, None).expect("the turn before the running one");
    assert_eq!((cut.turn, cut.end), (1, 3));
    assert!(matches!(
        super::cut(&events, Some(2)),
        Err(ForkRefusal::Unfinished { turn: 2 })
    ));
}

#[test]
fn an_interrupted_turn_is_a_branch_point() {
    let events = log("usiusf");
    let cut = cut(&events, Some(1)).expect("a cut");
    assert_eq!(cut.reason, TurnReason::Interrupted);
    assert_eq!(cut.end, 3);
}

#[test]
fn a_turn_the_log_does_not_have_is_refused_with_the_count() {
    let events = log("usfusf");
    for asked in [0, 3] {
        match cut(&events, Some(asked)) {
            Err(ForkRefusal::NoSuchTurn { asked: got, turns }) => {
                assert_eq!((got, turns), (asked, 2));
            }
            other => panic!("turn {asked}: {other:?}"),
        }
    }
}

#[test]
fn a_log_with_no_finished_turn_has_nothing_to_fork() {
    for shape in ["", "u", "us"] {
        assert!(
            matches!(cut(&log(shape), None), Err(ForkRefusal::NoFinishedTurn)),
            "{shape:?}"
        );
    }
    assert!(matches!(
        cut(&log("u"), Some(1)),
        Err(ForkRefusal::NoFinishedTurn)
    ));
}

#[test]
fn a_finish_for_a_turn_that_never_started_is_ignored() {
    let mut events = log("usf");
    events.insert(
        0,
        Event::committed(
            0,
            "2026-12-18T10:00:00.000Z",
            CommittedPayload::TurnFinished {
                turn_id: TurnId::from("turn_9"),
                reason: TurnReason::Error,
                stopped_by: None,
            },
        ),
    );
    let cut = cut(&events, None).expect("a cut");
    assert_eq!((cut.turn, cut.reason), (1, TurnReason::Completed));
}

#[test]
fn refusals_say_what_is_wrong() {
    let said = |refusal: ForkRefusal| refusal.to_string();
    assert_eq!(
        said(ForkRefusal::NoFinishedTurn),
        "it has no finished turn to fork"
    );
    assert_eq!(
        said(ForkRefusal::NoSuchTurn { asked: 3, turns: 1 }),
        "it has no turn 3: its log holds 1 turn"
    );
    assert_eq!(
        said(ForkRefusal::NoSuchTurn { asked: 3, turns: 2 }),
        "it has no turn 3: its log holds 2 turns"
    );
    assert_eq!(
        said(ForkRefusal::Unfinished { turn: 2 }),
        "turn 2 has not finished"
    );
    assert!(said(ForkRefusal::Child).contains("only a session a person started"));
    let spill = said(ForkRefusal::AbsoluteSpill {
        path: PathBuf::from("/s/outputs/call_1.txt"),
    });
    assert!(spill.contains("/s/outputs/call_1.txt"), "{spill}");
    assert!(spill.contains("full path"), "{spill}");
    assert_eq!(
        said(ForkRefusal::Missing {
            path: PathBuf::from("/s/blobs/x")
        }),
        "/s/blobs/x is missing"
    );
}

#[test]
fn every_blob_a_record_cites_is_named() {
    let blob = |name: &str| BlobRef::new(format!("sha256:{name}"));
    let request: EventPayload = serde_json::from_value(serde_json::json!({
        "type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1,
        "provider": "p", "api": "chat_completions", "encoder_version": 4, "model": "m",
        "message_ids": [], "messages_blob": "sha256:messages", "tools_blob": "sha256:tools",
        "params": {}, "system_prompt_sha256": "abc", "body_sha256": "def", "body_len": 1
    }))
    .expect("a request");
    assert_eq!(
        request.cited_blobs(),
        vec![&blob("messages"), &blob("tools")]
    );
    let bare: EventPayload = serde_json::from_value(serde_json::json!({
        "type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1,
        "provider": "p", "api": "chat_completions", "encoder_version": 4, "model": "m",
        "message_ids": [], "params": {}, "system_prompt_sha256": "abc",
        "body_sha256": "def", "body_len": 1
    }))
    .expect("a request");
    assert!(bare.cited_blobs().is_empty());
    let resumed: EventPayload = serde_json::from_value(serde_json::json!({
        "type": "session.resumed", "recovered_events": 1, "dropped_bytes": 0,
        "servo_version": "0", "system_prompt_sha256": "abc",
        "system_prompt_blob": "sha256:prompt"
    }))
    .expect("a resume");
    assert_eq!(resumed.cited_blobs(), vec![&blob("prompt")]);
    assert!(log("u")[0].payload.cited_blobs().is_empty());
}

fn blob(name: &str) -> BlobRef {
    BlobRef::new(format!("sha256:{name}"))
}

fn user(content: Vec<ContentPart>) -> EventPayload {
    EventPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg_1"),
        content,
        steered: false,
        queue_id: None,
    }
}

/// The files a person attached are cited by the message and nowhere else, so
/// a fork that did not copy them would hold a record it cannot read.
#[test]
fn a_user_message_cites_every_file_attached_to_it_in_order() {
    let message = user(vec![
        ContentPart::Image {
            media_type: "image/png".to_owned(),
            blob: blob("img"),
            name: Some("shot.png".to_owned()),
        },
        ContentPart::Document {
            media_type: "application/pdf".to_owned(),
            blob: blob("pdf"),
            name: "spec.pdf".to_owned(),
        },
        ContentPart::Text {
            text: "look".to_owned(),
        },
    ]);
    assert_eq!(message.cited_blobs(), vec![&blob("img"), &blob("pdf")]);
}

#[test]
fn an_audio_attachment_is_cited_like_the_other_files() {
    let message = user(vec![
        ContentPart::Audio {
            media_type: "audio/wav".to_owned(),
            blob: blob("aud"),
            name: "memo.wav".to_owned(),
        },
        ContentPart::Text {
            text: "listen".to_owned(),
        },
    ]);
    assert_eq!(message.cited_blobs(), vec![&blob("aud")]);
}

#[test]
fn a_message_from_elsewhere_cites_every_file_attached_to_it() {
    let message = EventPayload::OutsideMessage {
        msg_id: MsgId::from("msg_1"),
        content: vec![ContentPart::Image {
            media_type: "image/png".to_owned(),
            blob: blob("img"),
            name: Some("shot.png".to_owned()),
        }],
        from: "acme/app#7".to_owned(),
        steered: false,
        queue_id: None,
    };
    assert_eq!(message.cited_blobs(), vec![&blob("img")]);
}

/// The message may be read only after a restart, and its files are nowhere else until
/// then.
#[test]
fn a_queued_message_cites_every_file_attached_to_it() {
    let queued = |attachments| EventPayload::MessageQueued {
        keyed: Vec::new(),
        reader: None,
        typed: None,
        queue_id: "queue_1".into(),
        text: "look".to_owned(),
        attachments,
        expand: Vec::new(),
        excerpts: Vec::new(),
        beside: Vec::new(),
        steering: false,
        front: false,
        from: None,
    };
    let message = queued(vec![
        ContentPart::Image {
            media_type: "image/png".to_owned(),
            blob: blob("img"),
            name: Some("shot.png".to_owned()),
        },
        ContentPart::Document {
            media_type: "application/pdf".to_owned(),
            blob: blob("pdf"),
            name: "spec.pdf".to_owned(),
        },
    ]);
    assert_eq!(message.cited_blobs(), vec![&blob("img"), &blob("pdf")]);
    assert!(queued(Vec::new()).cited_blobs().is_empty());
    let withdrawn = EventPayload::MessageWithdrawn {
        queue_id: "queue_1".into(),
        why: servo_agent_plugin_sdk::Withdrawal::Taken,
    };
    assert!(withdrawn.cited_blobs().is_empty());
}

#[test]
fn a_user_message_of_text_alone_cites_nothing() {
    let message = user(vec![ContentPart::Text {
        text: "hi".to_owned(),
    }]);
    assert!(message.cited_blobs().is_empty());
    assert!(user(Vec::new()).cited_blobs().is_empty());
}
/// A log written call by call, for the cases a shorthand cannot name: each
/// payload is numbered in the order it is given, the way a session commits.
fn numbered(payloads: Vec<CommittedPayload>) -> Vec<Event> {
    payloads
        .into_iter()
        .enumerate()
        .map(|(index, payload)| {
            Event::committed(index as u64 + 1, "2026-12-18T10:00:00.000Z", payload)
        })
        .collect()
}

fn asked() -> CommittedPayload {
    CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg_1"),
        content: vec![ContentPart::Text {
            text: "hello".to_owned(),
        }],
        steered: false,
        queue_id: None,
    }
}

fn steered() -> CommittedPayload {
    CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg_steered"),
        content: vec![ContentPart::Text {
            text: "use the v2 api".to_owned(),
        }],
        steered: true,
        queue_id: None,
    }
}

fn opened() -> CommittedPayload {
    CommittedPayload::TurnStarted {
        turn_id: TurnId::from("turn_1"),
    }
}

fn closed(reason: TurnReason) -> CommittedPayload {
    CommittedPayload::TurnFinished {
        turn_id: TurnId::from("turn_1"),
        reason,
        stopped_by: None,
    }
}

/// A reply that announces `calls`, which is none for a reply that only talks.
fn said(calls: &[&str]) -> CommittedPayload {
    CommittedPayload::ModelResponse {
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_reply"),
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = String::new();
            if !text.is_empty() {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
            }
            blocks.extend(
                (calls
                    .iter()
                    .map(|call| {
                        ToolCall::new(CallId::from(*call), "bash".to_owned(), "{}".to_owned())
                    })
                    .collect::<Vec<_>>())
                .into_iter()
                .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        thought_ms: None,
        finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
        usage: Usage::default(),
        latency_ms: 0,
        reply_blob: Some(blob("reply")),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    }
}

fn running(call: &str) -> CommittedPayload {
    CommittedPayload::ToolStarted {
        call_id: CallId::from(call),
        description: "check".to_owned(),
        command: "true".to_owned(),
        timeout_s: 120,
        shell: None,
        allowed: None,
    }
}

fn answered(call: &str) -> CommittedPayload {
    CommittedPayload::ToolFinished {
        call_id: CallId::from(call),
        shell_reset: false,
        shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
        cwd: None,
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(1, String::new())
            .with_exit_code(Some(0))
            .with_signal(None)
            .with_timed_out(false)
            .with_interrupted(false)
            .with_output_path(None)
            .with_output_bytes(0)
            .with_output_lines(0)
            .with_binary(false),
        parts: Vec::new(),
        annotations: Vec::new(),
    }
}

fn refused(call: &str) -> CommittedPayload {
    CommittedPayload::ToolVetoed {
        call_id: CallId::from(call),
        plugin: "guard".to_owned(),
        reason: "not here".to_owned(),
        content: None,
    }
}

#[test]
fn a_log_with_nothing_in_it_has_nothing_settled() {
    assert_eq!(settled(&[]), 0);
}

#[test]
fn a_log_whose_every_call_has_its_result_is_settled_to_its_end() {
    let events = numbered(vec![
        asked(),
        opened(),
        said(&["call_1"]),
        running("call_1"),
        answered("call_1"),
        said(&[]),
        closed(TurnReason::Completed),
    ]);
    assert_eq!(settled(&events), events.len());
}

#[test]
fn a_reply_whose_call_is_still_running_is_left_out_with_its_call() {
    let events = numbered(vec![
        asked(),
        opened(),
        said(&["call_1"]),
        running("call_1"),
    ]);
    assert_eq!(
        settled(&events),
        2,
        "the question stays and the reply that announced the call does not"
    );
}

#[test]
fn a_reply_with_one_call_unanswered_is_left_out_whole() {
    let events = numbered(vec![
        asked(),
        opened(),
        said(&["call_1", "call_2"]),
        running("call_1"),
        answered("call_1"),
    ]);
    assert_eq!(
        settled(&events),
        2,
        "a transcript ending in a reply with a call unanswered is not valid"
    );
}

#[test]
fn a_call_a_plugin_refused_counts_as_answered() {
    let events = numbered(vec![
        asked(),
        opened(),
        said(&["call_1"]),
        refused("call_1"),
    ]);
    assert_eq!(settled(&events), events.len());
}

#[test]
fn a_call_id_a_provider_reused_is_answered_once_per_occurrence() {
    let reused = numbered(vec![
        asked(),
        opened(),
        said(&["call_1"]),
        answered("call_1"),
        said(&["call_1"]),
    ]);
    assert_eq!(
        settled(&reused),
        4,
        "the earlier result does not answer the later call"
    );

    let both = numbered(vec![
        asked(),
        opened(),
        said(&["call_1"]),
        answered("call_1"),
        said(&["call_1"]),
        answered("call_1"),
    ]);
    assert_eq!(settled(&both), both.len());
}

#[test]
fn input_steered_in_after_the_results_is_kept() {
    let events = numbered(vec![
        asked(),
        opened(),
        said(&["call_1"]),
        answered("call_1"),
        steered(),
        said(&["call_2"]),
    ]);
    assert_eq!(
        settled(&events),
        5,
        "the next request carries the steered words, so the copy does too"
    );
}

#[test]
fn an_interrupted_turn_that_answered_every_call_is_settled_whole() {
    let mut skipped = answered("call_2");
    if let CommittedPayload::ToolFinished {
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { interrupted, .. },
        ..
    } = &mut skipped
    {
        *interrupted = true;
    }
    let events = numbered(vec![
        asked(),
        opened(),
        said(&["call_1", "call_2"]),
        answered("call_1"),
        skipped,
        closed(TurnReason::Interrupted),
    ]);
    assert_eq!(settled(&events), events.len());
}

#[test]
fn a_turn_still_open_is_settled_once_every_call_is_answered() {
    let events = numbered(vec![
        asked(),
        opened(),
        said(&["call_1"]),
        answered("call_1"),
    ]);
    assert_eq!(
        settled(&events),
        events.len(),
        "the copy's own resume closes the turn the parent has not"
    );
}

fn shell_started(command: &str) -> CommittedPayload {
    CommittedPayload::ShellStarted {
        shell_id: CallId::from("shell_1"),
        command: command.to_owned(),
        timeout_s: 120,
    }
}

fn shell_finished(command: &str) -> CommittedPayload {
    CommittedPayload::ShellFinished {
        shell_id: CallId::from("shell_1"),
        msg_id: MsgId::from("msg_9"),
        command: command.to_owned(),
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(1, "ok".to_owned())
            .with_exit_code(Some(0))
            .with_signal(None)
            .with_timed_out(false)
            .with_interrupted(false)
            .with_output_path(None)
            .with_output_bytes(2)
            .with_output_lines(1)
            .with_binary(false),
    }
}

#[test]
fn a_command_a_person_is_still_running_is_left_out_of_the_copy() {
    let events = numbered(vec![
        asked(),
        opened(),
        said(&[]),
        closed(TurnReason::Completed),
        shell_started("make"),
    ]);
    assert_eq!(
        settled(&events),
        4,
        "the next request does not carry the command until it has finished"
    );
}

#[test]
fn a_command_a_person_ran_to_its_end_is_settled_whole() {
    let events = numbered(vec![
        asked(),
        opened(),
        said(&[]),
        closed(TurnReason::Completed),
        shell_started("make"),
        shell_finished("make"),
    ]);
    assert_eq!(settled(&events), events.len());
}

#[test]
fn a_result_for_a_call_nobody_announced_moves_nothing() {
    let events = numbered(vec![asked(), answered("call_9")]);
    assert_eq!(settled(&events), events.len());
}

/// A fork copies the blobs that `cited_blobs` names, so a blob that an event cites under any
/// field has to be among them.
#[test]
fn every_blob_that_an_event_cites_is_named() {
    fn cited(value: &serde_json::Value, found: &mut usize) {
        match value {
            serde_json::Value::String(text) if text.starts_with("sha256:") => *found += 1,
            serde_json::Value::Array(items) => items.iter().for_each(|item| cited(item, found)),
            serde_json::Value::Object(fields) => {
                fields.values().for_each(|field| cited(field, found));
            }
            _ => {}
        }
    }
    for event in crate::observation::every_event() {
        let mut found = 0;
        cited(&event, &mut found);
        let payload: CommittedPayload = serde_json::from_value(event.clone()).expect("a payload");
        assert_eq!(
            EventPayload::from(payload).cited_blobs().len(),
            found,
            "{event}"
        );
    }
}
