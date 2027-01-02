use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, CommittedPayload, Escalation, PermissionDecision,
    PermissionId, QueueId, ReqId, ToolCallDelta, TurnId, TurnReason, UnsentInput,
};

use super::*;

fn delta(block: Option<u32>, text: &str) -> TransientPayload {
    TransientPayload::ModelDelta {
        req_id: ReqId::new("req_1"),
        block,
        reasoning: None,
        text: Some(text.to_owned()),
        tool_call_delta: None,
        opaque: None,
    }
}

fn thought(text: &str) -> TransientPayload {
    TransientPayload::ModelDelta {
        req_id: ReqId::new("req_1"),
        block: None,
        reasoning: Some(text.to_owned()),
        text: None,
        tool_call_delta: None,
        opaque: None,
    }
}

fn call(index: u32, id: Option<&str>, arguments: &str) -> TransientPayload {
    TransientPayload::ModelDelta {
        req_id: ReqId::new("req_1"),
        block: None,
        reasoning: None,
        text: None,
        tool_call_delta: Some(ToolCallDelta::new(
            index,
            id.map(CallId::new),
            id.map(|_| "bash".to_owned()),
            Some(arguments.to_owned()),
        )),
        opaque: None,
    }
}

fn output(call: &str, data: &str) -> TransientPayload {
    TransientPayload::ToolOutput {
        call_id: CallId::new(call),
        data: data.to_owned(),
    }
}

fn after(payloads: impl IntoIterator<Item = TransientPayload>) -> Live {
    let mut live = Live::default();
    for payload in payloads {
        live.apply(&Arc::new(Event::transient(payload)));
    }
    live
}

fn commit(live: &mut Live, payload: CommittedPayload) {
    live.apply(&Arc::new(Event::committed(1, String::new(), payload)));
}

fn payloads(live: &Live) -> Vec<TransientPayload> {
    live.events()
        .into_iter()
        .map(|event| match event.payload {
            EventPayload::Transient(payload) => payload,
            other => panic!("{other:?} is not a piece"),
        })
        .collect()
}

#[test]
fn pieces_of_one_block_are_joined() {
    let live = after([
        thought("so"),
        thought(" far"),
        delta(None, "he"),
        delta(None, "llo"),
    ]);
    assert_eq!(payloads(&live), [thought("so far"), delta(None, "hello")]);
}

#[test]
fn pieces_of_two_blocks_stay_apart() {
    let live = after([
        delta(Some(1), "a"),
        delta(Some(2), "b"),
        delta(Some(2), "c"),
    ]);
    assert_eq!(payloads(&live), [delta(Some(1), "a"), delta(Some(2), "bc")]);
}

#[test]
fn a_calls_arguments_are_joined_and_the_next_call_is_not() {
    let live = after([
        call(0, Some("c0"), "{\"a\""),
        call(0, None, ":1}"),
        call(1, Some("c1"), "{}"),
    ]);
    assert_eq!(
        payloads(&live),
        [call(0, Some("c0"), "{\"a\":1}"), call(1, Some("c1"), "{}")]
    );
}

#[test]
fn a_piece_with_provider_metadata_is_kept_as_it_came() {
    let opaque = serde_json::from_value(serde_json::json!({"signature": "s"})).unwrap();
    let mut signed = delta(None, "b");
    if let TransientPayload::ModelDelta { opaque: slot, .. } = &mut signed {
        *slot = Some(opaque);
    }
    let live = after([delta(None, "a"), signed.clone(), delta(None, "c")]);
    assert_eq!(
        payloads(&live),
        [delta(None, "a"), signed, delta(None, "c")]
    );
}

#[test]
fn a_retry_drops_the_reply_it_abandoned() {
    let mut live = after([delta(None, "half")]);
    commit(
        &mut live,
        CommittedPayload::ModelRetry {
            req_id: ReqId::new("req_1"),
            attempt: 1,
            max_attempts: None,
            error_kind: servo_agent_plugin_sdk::ErrorKind::new(
                servo_agent_plugin_sdk::ErrorKind::STREAM,
            ),
            status: None,
            retry_in_ms: 1,
            message: None,
        },
    );
    assert!(live.events().is_empty());
}

#[test]
fn output_is_joined_by_command_until_the_command_ends() {
    let mut live = after([output("a", "1"), output("b", "x"), output("a", "2")]);
    assert_eq!(payloads(&live), [output("a", "12"), output("b", "x")]);
    commit(
        &mut live,
        CommittedPayload::ToolVetoed {
            call_id: CallId::new("a"),
            plugin: "p".to_owned(),
            reason: "r".to_owned(),
            content: None,
        },
    );
    assert_eq!(payloads(&live), [output("b", "x")]);
}

#[test]
fn long_output_keeps_its_end_at_a_character() {
    // Three bytes each, so the cut would land inside one.
    let live = after((0..90).map(|_| output("a", &"€".repeat(1000))));
    let [TransientPayload::ToolOutput { data, .. }] = &payloads(&live)[..] else {
        panic!("one command wrote");
    };
    assert!(data.len() <= OUTPUT_KEPT && data.len() > OUTPUT_KEPT - 3);
    assert!(data.chars().all(|c| c == '€'));
}

#[test]
fn a_persons_command_is_told_as_theirs() {
    let said = TransientPayload::ShellOutput {
        shell_id: CallId::new("shell_1"),
        data: "hi".to_owned(),
    };
    assert_eq!(payloads(&after([said.clone()])), [said]);
}

#[test]
fn the_end_of_a_turn_leaves_nothing_under_way() {
    let mut live = after([delta(None, "half"), output("a", "1")]);
    commit(
        &mut live,
        CommittedPayload::TurnFinished {
            turn_id: TurnId::new("turn_1"),
            reason: TurnReason::Interrupted,
            stopped_by: None,
        },
    );
    assert!(live.events().is_empty());
}

#[test]
fn a_request_waits_until_it_is_answered() {
    let mut live = Live::default();
    for id in ["apr_1", "apr_2"] {
        commit(
            &mut live,
            CommittedPayload::ApprovalRequested {
                approval_id: ApprovalId::new(id),
                call_id: CallId::new("c"),
                detail: Escalation::new(None, Vec::new(), None),
            },
        );
    }
    commit(
        &mut live,
        CommittedPayload::ApprovalResolved {
            approval_id: ApprovalId::new("apr_1"),
            decision: ApprovalDecision::Deny,
            by: ApprovalBy::User,
        },
    );
    let waiting = live.waiting();
    assert_eq!(waiting.len(), 1);
    assert!(matches!(
        &waiting[0].payload,
        EventPayload::ApprovalRequested { approval_id, .. } if approval_id.as_str() == "apr_2"
    ));
}

#[test]
fn a_permission_question_waits_until_it_is_answered() {
    let mut live = Live::default();
    for id in ["per_1", "per_2"] {
        commit(
            &mut live,
            CommittedPayload::PermissionRequested {
                permission_id: PermissionId::new(id),
                call_id: None,
                line: "git push".to_owned(),
                items: Vec::new(),
                unreadable: None,
                rerun: false,
                agent: None,
                shell: None,
                view: None,
            },
        );
    }
    commit(
        &mut live,
        CommittedPayload::PermissionResolved {
            keyed: Vec::new(),
            permission_id: PermissionId::new("per_1"),
            answer: PermissionDecision::Once,
            by: ApprovalBy::User,
            reason: None,
        },
    );
    let waiting = live.waiting();
    assert_eq!(waiting.len(), 1);
    assert!(matches!(
        &waiting[0].payload,
        EventPayload::PermissionRequested { permission_id, .. } if permission_id.as_str() == "per_2"
    ));
}

#[test]
fn the_queue_is_the_last_one_told() {
    let queued =
        |text: &str| QueuedInput::new(QueueId::new("queue_1"), TurnId::new("turn_2"), text);
    let unsent = |text: &str| UnsentInput::new("queue_1".into(), text);
    let live = after(["a", "b"].map(|text| TransientPayload::QueueChanged {
        queue: vec![queued(text)],
        unsent: vec![unsent(text)],
    }));
    assert_eq!(live.queue(), (vec![queued("b")], vec![unsent("b")]));
}
