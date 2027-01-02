use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, BlobRef, ContentPart, FinishReason, InvocationId,
    Message, MsgId, PermissionDecision, QuestionId, QuestionOutcome, ReqId, SessionId, Sha256Hex,
    ToolCall, Usage,
};

use super::*;

fn committed(seq: u64, payload: CommittedPayload) -> Event {
    Event::committed(seq, "2026-12-09T10:00:00.000Z", payload)
}

fn started(turn: &str) -> CommittedPayload {
    CommittedPayload::TurnStarted {
        turn_id: TurnId::from(turn),
    }
}

fn finished(turn: &str, reason: TurnReason) -> CommittedPayload {
    CommittedPayload::TurnFinished {
        turn_id: TurnId::from(turn),
        reason,
        stopped_by: None,
    }
}

fn user(msg_id: &str) -> CommittedPayload {
    CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from(msg_id),
        content: vec![ContentPart::Text {
            text: "run it".to_owned(),
        }],
        steered: false,
        queue_id: None,
    }
}

fn reply(req_id: &str, msg_id: &str, calls: &[&str]) -> CommittedPayload {
    CommittedPayload::ModelResponse {
        req_id: ReqId::from(req_id),
        msg_id: MsgId::from(msg_id),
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
                    .map(|call_id| {
                        ToolCall::new(
                            CallId::from(*call_id),
                            "bash".to_owned(),
                            r#"{"command":"ls","description":"list"}"#.to_owned(),
                        )
                    })
                    .collect::<Vec<_>>())
                .into_iter()
                .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
        usage: Usage::default(),
        latency_ms: 5,
        thought_ms: None,
        reply_blob: Some(BlobRef::new("sha256:raw")),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    }
}

fn tool_started(call_id: &str) -> CommittedPayload {
    CommittedPayload::ToolStarted {
        call_id: CallId::from(call_id),
        description: "list".to_owned(),
        command: "ls".to_owned(),
        timeout_s: 30,
        shell: None,
        allowed: None,
    }
}

fn tool_finished(call_id: &str) -> CommittedPayload {
    CommittedPayload::ToolFinished {
        call_id: CallId::from(call_id),
        shell_reset: false,
        shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
        cwd: None,
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(3, "a".to_owned())
            .with_exit_code(Some(0))
            .with_signal(None)
            .with_timed_out(false)
            .with_interrupted(false)
            .with_output_path(None)
            .with_output_bytes(1)
            .with_output_lines(1)
            .with_binary(false),
        parts: Vec::new(),
        annotations: Vec::new(),
    }
}

fn created() -> CommittedPayload {
    CommittedPayload::SessionCreated {
        system_prompt_layout: None,
        schema_version: 1,
        session_id: SessionId::from("sess_1"),
        parent_id: None,
        depth: 0,
        cwd: "/work".to_owned(),
        model: "m".to_owned(),
        provider: "p".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        system_prompt_sha256: Sha256Hex::new("abc"),
        system_prompt_blob: BlobRef::new("sha256:abc"),
        reasoning_effort: None,
        forked_from: None,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        chat: false,
    }
}

fn question_requested(question_id: &str, call_id: &str) -> CommittedPayload {
    CommittedPayload::QuestionRequested {
        question_id: QuestionId::from(question_id),
        call_id: CallId::from(call_id),
        question: "which environment?".to_owned(),
        title: None,
        choices: Vec::new(),
        multiple: false,
        allow_blank: false,
        own_words: false,
        look: servo_agent_plugin_sdk::QuestionLook::default(),
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
    }
}

#[test]
fn a_question_left_open_in_a_finished_turn_is_closed_as_cancelled() {
    let events: Vec<Event> = [
        created(),
        started("turn_1"),
        user("msg_2"),
        reply("req_3", "msg_4", &["call_1"]),
        question_requested("q_5", "call_1"),
        finished("turn_1", TurnReason::Completed),
    ]
    .into_iter()
    .enumerate()
    .map(|(seq, payload)| committed(seq as u64 + 1, payload))
    .collect();

    let repair = recovery(&events).repair;

    assert_eq!(
        repair,
        [CommittedPayload::QuestionResolved {
            question_id: QuestionId::from("q_5"),
            outcome: QuestionOutcome::Cancelled,
            said: None,
        }]
    );
}

/// An agent asks in the log of the session above it, whose next turn can start meanwhile.
#[test]
fn an_agents_question_is_closed_even_when_a_later_turn_started() {
    let mut asked = question_requested("q_5", "2/call_1");
    let CommittedPayload::QuestionRequested { agent, .. } = &mut asked else {
        unreachable!("it is a question");
    };
    *agent = Some(servo_agent_plugin_sdk::AskingAgent::new("2", "researcher"));
    let events: Vec<Event> = [
        created(),
        started("turn_1"),
        asked,
        finished("turn_1", TurnReason::Completed),
        started("turn_2"),
        finished("turn_2", TurnReason::Completed),
    ]
    .into_iter()
    .enumerate()
    .map(|(seq, payload)| committed(seq as u64 + 1, payload))
    .collect();

    assert_eq!(
        recovery(&events).repair,
        [CommittedPayload::QuestionResolved {
            question_id: QuestionId::from("q_5"),
            outcome: QuestionOutcome::Cancelled,
            said: None,
        }]
    );
}

#[test]
fn a_pending_question_closes_its_call_with_the_unanswered_note() {
    let events: Vec<Event> = [
        created(),
        started("turn_1"),
        user("msg_2"),
        reply("req_3", "msg_4", &["call_1"]),
        tool_started("call_1"),
        question_requested("q_5", "call_1"),
    ]
    .into_iter()
    .enumerate()
    .map(|(seq, payload)| committed(seq as u64 + 1, payload))
    .collect();

    let repair = recovery(&events).repair;

    assert_eq!(
        repair[0],
        CommittedPayload::QuestionResolved {
            question_id: QuestionId::from("q_5"),
            outcome: QuestionOutcome::Cancelled,
            said: None,
        }
    );
    let CommittedPayload::ToolFinished {
        outcome:
            servo_agent_plugin_sdk::protocol::ExecOutcome {
                output_inline,
                interrupted,
                ..
            },
        ..
    } = &repair[1]
    else {
        panic!("the call is closed after its question: {repair:?}");
    };
    assert_eq!(output_inline, UNANSWERED_QUESTION_NOTE);
    assert!(*interrupted);
}

#[test]
fn an_answered_question_is_not_closed_again_on_recovery() {
    let events: Vec<Event> = [
        created(),
        started("turn_1"),
        user("msg_2"),
        reply("req_3", "msg_4", &["call_1"]),
        tool_started("call_1"),
        question_requested("q_5", "call_1"),
        CommittedPayload::QuestionResolved {
            question_id: QuestionId::from("q_5"),
            outcome: QuestionOutcome::Answered,
            said: None,
        },
        finished("turn_1", TurnReason::Completed),
    ]
    .into_iter()
    .enumerate()
    .map(|(seq, payload)| committed(seq as u64 + 1, payload))
    .collect();

    let repair = recovery(&events).repair;

    assert!(
        !repair
            .iter()
            .any(|payload| matches!(payload, CommittedPayload::QuestionResolved { .. })),
        "{repair:?}"
    );
}

fn elicitation_requested(server: &str, request_id: &str, mode: &str) -> CommittedPayload {
    CommittedPayload::McpElicitationRequested {
        server: server.to_owned(),
        request_id: request_id.to_owned(),
        mode: mode.to_owned(),
        message: "Please answer".to_owned(),
    }
}

fn elicitation_resolved(server: &str, request_id: &str, mode: &str) -> CommittedPayload {
    CommittedPayload::McpElicitationResolved {
        server: server.to_owned(),
        request_id: request_id.to_owned(),
        mode: mode.to_owned(),
        action: "accept".to_owned(),
        source: "user".to_owned(),
        reason: None,
    }
}

#[test]
fn an_elicitation_left_open_is_closed_as_cancelled() {
    let events = vec![
        committed(1, created()),
        committed(2, elicitation_requested("fixture", "7", "form")),
    ];

    let repair = recovery(&events).repair;

    assert_eq!(
        repair,
        [CommittedPayload::McpElicitationResolved {
            server: "fixture".to_owned(),
            request_id: "7".to_owned(),
            mode: "form".to_owned(),
            action: "cancel".to_owned(),
            source: "cancel".to_owned(),
            reason: Some("cancelled".to_owned()),
        }]
    );
}

#[test]
fn an_answered_elicitation_is_not_closed_again_on_recovery() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, elicitation_requested("fixture", "7", "form")),
        committed(3, elicitation_resolved("fixture", "7", "form")),
        committed(4, finished("turn_1", TurnReason::Completed)),
    ];

    let repair = recovery(&events).repair;

    assert!(
        !repair
            .iter()
            .any(|payload| matches!(payload, CommittedPayload::McpElicitationResolved { .. })),
        "{repair:?}"
    );
}

#[test]
fn the_same_request_id_from_another_server_stays_open() {
    let events = vec![
        committed(1, elicitation_requested("alpha", "7", "form")),
        committed(2, elicitation_requested("beta", "7", "url")),
        committed(3, elicitation_resolved("alpha", "7", "form")),
    ];

    let repair = recovery(&events).repair;

    assert_eq!(
        repair,
        [CommittedPayload::McpElicitationResolved {
            server: "beta".to_owned(),
            request_id: "7".to_owned(),
            mode: "url".to_owned(),
            action: "cancel".to_owned(),
            source: "cancel".to_owned(),
            reason: Some("cancelled".to_owned()),
        }]
    );
}

#[test]
fn a_pending_approval_is_denied_and_its_call_says_what_happened() {
    let requested = CommittedPayload::ApprovalRequested {
        approval_id: ApprovalId::from("apr_7"),
        call_id: CallId::from("call_1"),
        detail: servo_agent_plugin_sdk::Escalation::new(Some(1), Vec::new(), None),
    };
    let events: Vec<Event> = [
        created(),
        started("turn_1"),
        user("msg_2"),
        reply("req_3", "msg_4", &["call_1"]),
        tool_started("call_1"),
        requested,
    ]
    .into_iter()
    .enumerate()
    .map(|(seq, payload)| committed(seq as u64 + 1, payload))
    .collect();

    let recovery = recovery(&events);

    assert_eq!(
        recovery.repair[0],
        CommittedPayload::ApprovalResolved {
            approval_id: ApprovalId::from("apr_7"),
            decision: ApprovalDecision::Deny,
            by: ApprovalBy::Policy,
        }
    );
    let CommittedPayload::ToolFinished {
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
        ..
    } = &recovery.repair[1]
    else {
        panic!(
            "the call is answered after the approval: {:?}",
            recovery.repair
        );
    };
    assert_eq!(output_inline, UNANSWERED_APPROVAL_NOTE);
    assert_eq!(recovery.last_counter, 7, "the id is not minted again");
}

fn permission_requested(id: &str, call_id: Option<&str>, rerun: bool) -> CommittedPayload {
    CommittedPayload::PermissionRequested {
        permission_id: PermissionId::from(id),
        call_id: call_id.map(CallId::from),
        line: "git push".to_owned(),
        items: Vec::new(),
        unreadable: None,
        rerun,
        agent: None,
        shell: None,
        view: None,
    }
}

fn permission_refused(id: &str) -> CommittedPayload {
    CommittedPayload::PermissionResolved {
        keyed: Vec::new(),
        permission_id: PermissionId::from(id),
        answer: PermissionDecision::Deny,
        by: ApprovalBy::Policy,
        reason: Some("servo ended before the user answered".to_owned()),
    }
}

fn numbered(payloads: Vec<CommittedPayload>) -> Vec<Event> {
    payloads
        .into_iter()
        .enumerate()
        .map(|(seq, payload)| committed(seq as u64 + 1, payload))
        .collect()
}

#[test]
fn a_line_that_was_waiting_for_permission_is_refused_as_never_started() {
    let events = numbered(vec![
        created(),
        started("turn_1"),
        user("msg_2"),
        reply("req_3", "msg_4", &["call_1", "call_2"]),
        permission_requested("perm_7", Some("call_1"), false),
    ]);

    let recovery = recovery(&events);

    assert_eq!(recovery.repair[0], permission_refused("perm_7"));
    assert_eq!(
        recovery.repair[1],
        CommittedPayload::ToolVetoed {
            call_id: CallId::from("call_1"),
            plugin: "permissions".to_owned(),
            reason: UNANSWERED_PERMISSION_NOTE.to_owned(),
            content: Some("Not run: servo ended before the user answered.".to_owned()),
        }
    );
    assert_eq!(
        call_ids(&recovery.repair),
        ["call_2"],
        "the next is cut short"
    );
    assert_eq!(recovery.last_counter, 7, "the id is not minted again");
}

#[test]
fn a_second_run_that_was_waiting_for_permission_says_the_first_one_happened() {
    let events = numbered(vec![
        created(),
        started("turn_1"),
        user("msg_2"),
        reply("req_3", "msg_4", &["call_1"]),
        tool_started("call_1"),
        permission_requested("perm_7", Some("call_1"), true),
    ]);

    let recovery = recovery(&events);

    assert_eq!(recovery.repair[0], permission_refused("perm_7"));
    let (note, ..) = result_of(&recovery.repair, "call_1");
    assert_eq!(note, UNANSWERED_APPROVAL_NOTE);
}

#[test]
fn a_jobs_question_is_closed_after_its_turn_is_over_and_an_answered_one_is_not() {
    let events = numbered(vec![
        created(),
        started("turn_1"),
        user("msg_2"),
        permission_requested("perm_6", None, false),
        permission_refused("perm_6"),
        finished("turn_1", TurnReason::Completed),
        permission_requested("perm_7", None, false),
    ]);

    assert_eq!(recovery(&events).repair, [permission_refused("perm_7")]);
}

#[test]
fn a_jobs_question_is_closed_even_when_a_later_turn_started() {
    let events = numbered(vec![
        created(),
        started("turn_1"),
        user("msg_2"),
        permission_requested("perm_3", None, false),
        finished("turn_1", TurnReason::Completed),
        started("turn_4"),
        user("msg_5"),
        finished("turn_4", TurnReason::Completed),
    ]);

    assert_eq!(recovery(&events).repair, [permission_refused("perm_3")]);
}

fn call_ids(repair: &[CommittedPayload]) -> Vec<String> {
    repair
        .iter()
        .filter_map(|payload| match payload {
            CommittedPayload::ToolFinished { call_id, .. } => Some(call_id.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_finished_turn_needs_nothing() {
    let events = vec![
        committed(1, created()),
        committed(2, user("msg_1")),
        committed(3, started("turn_2")),
        committed(4, reply("req_3", "msg_4", &[])),
        committed(5, finished("turn_2", TurnReason::Completed)),
    ];
    let recovery = recovery(&events);
    assert!(recovery.is_empty());
    assert_eq!(recovery.last_seq, 5);
}

#[test]
fn a_log_without_a_turn_needs_nothing() {
    let events = vec![committed(1, created()), committed(2, user("msg_1"))];
    assert!(recovery(&events).is_empty());
}

#[test]
fn an_unanswered_call_gets_an_interrupted_result() {
    let events = vec![
        committed(1, created()),
        committed(2, user("msg_1")),
        committed(3, started("turn_2")),
        committed(4, reply("req_3", "msg_4", &["call_a", "call_b"])),
        committed(5, tool_started("call_a")),
        committed(6, tool_finished("call_a")),
    ];
    let recovery = recovery(&events);

    assert!(!recovery.is_empty());
    assert_eq!(call_ids(&recovery.repair), ["call_b"]);
    assert_eq!(
        recovery.repair.last(),
        Some(&finished("turn_2", TurnReason::Interrupted))
    );
    // Every result is an interrupt, whether the command had started or not.
    for payload in &recovery.repair {
        if let CommittedPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { interrupted, .. },
            ..
        } = payload
        {
            assert!(interrupted);
        }
    }
}

/// A vetoed call is answered by its veto, so a crash after one leaves the
/// model's call accounted for and nothing to re-answer.
#[test]
fn a_vetoed_call_is_not_answered_a_second_time() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(
            3,
            CommittedPayload::ToolVetoed {
                call_id: CallId::from("call_a"),
                plugin: "guard".to_owned(),
                reason: "no".to_owned(),
                content: None,
            },
        ),
    ];
    let recovery = recovery(&events);

    // Only the turn is left open; the call itself needs no repair.
    assert_eq!(recovery.repair.len(), 1, "{:?}", recovery.repair);
    assert!(call_ids(&recovery.repair).is_empty());
    assert_eq!(
        recovery.repair.last(),
        Some(&finished("turn_1", TurnReason::Interrupted))
    );
}

/// A plugin command the dead process was hosting has a `command.invoked` and
/// no `command.finished`. Left that way, the resumed log keeps an invocation
/// open forever, and the result of the call hosting it sits above a command
/// that never ended.
#[test]
fn an_invocation_the_dead_process_was_hosting_is_closed_before_its_call() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
        committed(
            4,
            CommittedPayload::CommandInvoked {
                call_id: Some(CallId::from("call_a")),
                invocation_id: InvocationId::from("inv_1"),
                name: "hello".to_owned(),
                argv: Vec::new(),
            },
        ),
    ];
    let repair = recovery(&events).repair;

    assert_eq!(
        repair.first(),
        Some(&CommittedPayload::CommandFinished {
            invocation_id: InvocationId::from("inv_1"),
            exit_code: 1,
            duration_ms: 0,
        })
    );
    assert!(matches!(
        repair.get(1),
        Some(CommittedPayload::ToolFinished { call_id, .. }) if call_id.as_str() == "call_a"
    ));
    assert_eq!(
        repair.last(),
        Some(&finished("turn_1", TurnReason::Interrupted))
    );
}

/// A command the session ran in the background outlives the call that started
/// it, so a turn can be over while its invocation is not. A resume after that
/// has to close the invocation even though the turn needs no repair at all.
#[test]
fn an_invocation_a_finished_turn_left_open_is_closed() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
        committed(4, tool_finished("call_a")),
        committed(
            5,
            CommittedPayload::CommandInvoked {
                call_id: None,
                invocation_id: InvocationId::from("inv_1"),
                name: "hello".to_owned(),
                argv: Vec::new(),
            },
        ),
        committed(6, finished("turn_1", TurnReason::Completed)),
    ];
    let repair = recovery(&events).repair;

    // Nothing about the turn: it was finished, and a finished turn is not
    // repaired. Only the command is closed.
    assert_eq!(
        repair,
        vec![CommittedPayload::CommandFinished {
            invocation_id: InvocationId::from("inv_1"),
            exit_code: 1,
            duration_ms: 0,
        }]
    );
}

/// An invocation that did close needs nothing, and closing one twice would
/// give the log two accounts of the same command.
#[test]
fn an_invocation_that_finished_is_not_closed_again() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
        committed(
            4,
            CommittedPayload::CommandInvoked {
                call_id: Some(CallId::from("call_a")),
                invocation_id: InvocationId::from("inv_1"),
                name: "hello".to_owned(),
                argv: Vec::new(),
            },
        ),
        committed(
            5,
            CommittedPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_1"),
                exit_code: 0,
                duration_ms: 3,
            },
        ),
    ];
    let repair = recovery(&events).repair;

    assert!(
        !repair
            .iter()
            .any(|payload| matches!(payload, CommittedPayload::CommandFinished { .. })),
        "{repair:?}"
    );
    assert!(matches!(
        repair.first(),
        Some(CommittedPayload::ToolFinished { call_id, .. }) if call_id.as_str() == "call_a"
    ));
}

fn result_of(repair: &[CommittedPayload], call_id: &str) -> (String, u64, u64) {
    repair
        .iter()
        .find_map(|payload| match payload {
            CommittedPayload::ToolFinished {
                call_id: id,
                outcome:
                    servo_agent_plugin_sdk::protocol::ExecOutcome {
                        output_inline,
                        output_bytes,
                        output_lines,
                        ..
                    },
                ..
            } if id.as_str() == call_id => {
                Some((output_inline.clone(), *output_bytes, *output_lines))
            }
            _ => None,
        })
        .expect("the call has a result")
}

/// The log says the command started and never finished, and the executor
/// says it was still running: the result the resumed model reads has to say
/// so, or it will run the command a second time.
#[test]
fn the_command_that_was_still_running_says_it_was_stopped() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
    ];
    let repair = recovery_with(&events, Some(Leftover::Stopped), &[]).repair;

    let (note, bytes, lines) = result_of(&repair, "call_a");
    assert!(note.contains("was stopped"), "{note}");
    assert_eq!(bytes, note.len() as u64);
    assert_eq!(lines, 1);
}

/// A verdict that could not be settled covers a failed process-table read and
/// an exit that was never confirmed, so the note may not claim the command was
/// running or that it was deliberately left alone. It says only that the stop
/// could not be confirmed.
#[test]
fn a_command_that_could_not_be_confirmed_stopped_claims_no_more_than_that() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
    ];
    let repair = recovery_with(&events, Some(Leftover::LeftAlone), &[]).repair;

    let (note, _, _) = result_of(&repair, "call_a");
    assert!(note.contains("could not be confirmed stopped"), "{note}");
    assert!(note.contains("may still be running"), "{note}");
    assert!(!note.contains("A process that may have been"), "{note}");
    assert!(!note.contains("left alone"), "{note}");
}

/// A call the turn never started produced nothing, so there is nothing to
/// report even when a record was found.
#[test]
fn a_call_that_never_started_is_not_given_the_note() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
    ];
    let repair = recovery_with(&events, Some(Leftover::Ended), &[]).repair;

    let (note, bytes, lines) = result_of(&repair, "call_a");
    assert_eq!(note, "");
    assert_eq!((bytes, lines), (0, 0));
}

/// A record can outlive its own call: the command finished and the process
/// was killed before the record was deleted. Nothing was running, so the
/// result claims nothing.
#[test]
fn a_result_the_log_already_answered_is_not_given_the_note() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
        committed(3, tool_started("call_a")),
        committed(4, tool_finished("call_a")),
    ];
    let repair = recovery_with(&events, Some(Leftover::Ended), &[]).repair;

    let (note, _, _) = result_of(&repair, "call_b");
    assert_eq!(note, "", "the log does not say call_b started");
}

/// One reply can announce the same id twice, and the loop runs them in order,
/// so a crash during the first leaves both occurrences unanswered. The note
/// belongs to the first, which is the one that actually started.
#[test]
fn the_note_goes_to_the_first_unanswered_occurrence_of_the_running_call() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a", "call_a"])),
        committed(3, tool_started("call_a")),
    ];
    let repair = recovery_with(&events, Some(Leftover::Stopped), &[]).repair;

    let notes: Vec<String> = repair
        .iter()
        .filter_map(|payload| match payload {
            CommittedPayload::ToolFinished {
                call_id,
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
                ..
            } if call_id.as_str() == "call_a" => Some(output_inline.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(notes.len(), 2);
    assert!(notes[0].contains("was stopped"), "{}", notes[0]);
    assert_eq!(notes[1], "", "the second occurrence never started");
}

/// The log says the command started, and nothing that outlived the process
/// says what became of it: no record was written, or the record could not be
/// reconciled. The result has to admit that rather than read as "nothing ran".
#[test]
fn a_started_call_with_no_verdict_says_its_outcome_is_unknown() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
        committed(3, tool_started("call_a")),
    ];
    let repair = recovery(&events).repair;

    let (note, bytes, lines) = result_of(&repair, "call_a");
    assert!(note.contains("outcome is unknown"), "{note}");
    assert!(note.contains("check before running it again"), "{note}");
    assert_eq!(bytes, note.len() as u64);
    assert_eq!(lines, 1);

    let (unstarted, bytes, lines) = result_of(&repair, "call_b");
    assert_eq!(unstarted, "", "a call that never started claims nothing");
    assert_eq!((bytes, lines), (0, 0));
}

/// A verdict still wins over the no-verdict note: the note is only for the
/// case where nobody could settle the call.
#[test]
fn a_verdict_is_preferred_to_the_no_verdict_note() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
    ];
    let repair = recovery_with(&events, Some(Leftover::Ended), &[]).repair;

    let (note, _, _) = result_of(&repair, "call_a");
    assert!(note.contains("may have finished"), "{note}");
    assert!(!note.contains("outcome is"), "{note}");
}

#[test]
fn a_reused_call_id_gets_one_result_per_unanswered_occurrence() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_finished("call_a")),
        // A second reply in the same turn that reuses the id and asks for
        // one more call before the process died.
        committed(4, reply("req_4", "msg_5", &["call_a", "call_b"])),
    ];
    let recovery = recovery(&events);
    // The earlier result answers only the earlier occurrence of `call_a`.
    assert_eq!(call_ids(&recovery.repair), ["call_a", "call_b"]);
}

#[test]
fn a_reused_call_id_answered_each_time_needs_no_result() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_finished("call_a")),
        committed(4, reply("req_4", "msg_5", &["call_a"])),
        committed(5, tool_finished("call_a")),
    ];
    let repair = recovery(&events).repair;
    assert_eq!(repair, vec![finished("turn_1", TurnReason::Interrupted)]);
}

#[test]
fn a_reused_call_id_is_consumed_one_result_at_a_time() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_finished("call_a")),
        committed(4, reply("req_4", "msg_5", &["call_a"])),
        committed(5, tool_finished("call_a")),
        // A third reuse that never got a result.
        committed(6, reply("req_6", "msg_7", &["call_a"])),
    ];
    let recovery = recovery(&events);
    assert_eq!(call_ids(&recovery.repair), ["call_a"]);
}

#[test]
fn only_the_last_turn_is_repaired() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, started("turn_4")),
        committed(4, reply("req_5", "msg_6", &[])),
    ];
    let repair = recovery(&events).repair;
    assert!(call_ids(&repair).is_empty());
    assert_eq!(
        repair,
        vec![finished("turn_4", TurnReason::Interrupted)],
        "the earlier turn is left as it is"
    );
}

#[test]
fn no_call_the_log_answers_is_answered_again() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
        committed(3, tool_started("call_a")),
        committed(4, tool_finished("call_a")),
        committed(5, tool_started("call_b")),
        committed(6, tool_finished("call_b")),
    ];
    let repair = recovery(&events).repair;
    assert_eq!(repair, vec![finished("turn_1", TurnReason::Interrupted)]);
}

#[test]
fn the_folded_transcript_pairs_every_call_with_one_result() {
    // The invariant the whole repair exists for.
    let mut events = vec![
        committed(1, user("msg_1")),
        committed(2, started("turn_2")),
        committed(3, reply("req_3", "msg_4", &["call_a", "call_b"])),
        committed(4, tool_started("call_a")),
    ];
    let recovery = recovery(&events);
    assert_eq!(recovery.last_counter, 4);
    for payload in recovery.repair {
        let seq = events.len() as u64 + 1;
        events.push(committed(seq, payload));
    }

    let snapshot = crate::fold::fold(events);
    let calls: Vec<CallId> = snapshot
        .messages
        .iter()
        .flat_map(|message| match message {
            Message::Assistant { .. } => message
                .tool_calls()
                .into_iter()
                .map(|call| call.call_id)
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect();
    let results: Vec<CallId> = snapshot
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::Tool { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        })
        .collect();

    assert_eq!(calls.len(), 2);
    assert_eq!(results.len(), calls.len());
    for call in &calls {
        assert_eq!(results.iter().filter(|result| *result == call).count(), 1);
    }
    assert_eq!(snapshot.turns[0].reason, Some(TurnReason::Interrupted));
}

fn invoked(call: Option<&str>, invocation: &str) -> CommittedPayload {
    CommittedPayload::CommandInvoked {
        call_id: call.map(CallId::from),
        invocation_id: InvocationId::from(invocation),
        name: "delegate".to_owned(),
        argv: Vec::new(),
    }
}

/// A turn the process died in, inside a bash call whose shim had asked the
/// session to run a command: the one shape in which a call can be waiting on a
/// child.
fn inside_a_hosted_command() -> Vec<Event> {
    vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
        committed(4, invoked(Some("call_a"), "inv_1")),
    ]
}

/// A session below the resumed one whose turn the kill left open and which
/// left nothing running: all that is known of it is that it had not answered.
fn child(id: &str) -> Descendant {
    Descendant {
        id: SessionId::from(id),
        interrupted: true,
        reaped: Vec::new(),
        unsettled: false,
        children: Vec::new(),
    }
}

fn left_stopped(id: &str) -> Descendant {
    Descendant {
        reaped: vec![Reaped::Stopped { pid: 41 }],
        ..child(id)
    }
}

fn left_unverified(id: &str) -> Descendant {
    Descendant {
        reaped: vec![Reaped::Unverified {
            pid: 42,
            reason: "ps could not be read".to_owned(),
        }],
        ..child(id)
    }
}

fn note_with(events: &[Event], leftover: Option<Leftover>, descendants: &[Descendant]) -> String {
    result_of(
        &recovery_with(events, leftover, descendants).repair,
        "call_a",
    )
    .0
}

const CLOSED: &str = "servo was killed while this command ran, which was waiting on \
        session c1 to answer. Its turn was closed at the resume, so whatever it did up to \
        that point happened.";
const STOPPED: &str = "servo was killed while this command ran, which was waiting on \
        session c1. Its work was still running at the resume and was stopped, so whatever \
        it did up to that point happened.";
const UNKNOWN: &str = "servo was killed while this command ran, which was waiting on \
        session c1. Its work could not be confirmed stopped at the resume and may still be \
        running, so what it did is unknown.";

/// The three things a resume can know about a child the call was waiting on,
/// each said in the words it earns, and each naming the session so the model
/// can look it up.
#[test]
fn a_call_waiting_on_a_child_says_what_became_of_the_child() {
    let events = inside_a_hosted_command();

    assert_eq!(note_with(&events, None, &[child("c1")]), CLOSED);
    assert_eq!(note_with(&events, None, &[left_stopped("c1")]), STOPPED);
    assert_eq!(note_with(&events, None, &[left_unverified("c1")]), UNKNOWN);
}

/// A session the resume could not reach or settle may still be running, so it
/// reads as the weakest outcome even though no verdict was reached about it.
#[test]
fn a_child_that_could_not_be_settled_leaves_the_outcome_unknown() {
    let events = inside_a_hosted_command();
    let held = Descendant {
        interrupted: false,
        unsettled: true,
        ..child("c1")
    };

    assert_eq!(note_with(&events, None, &[held]), UNKNOWN);
}

/// Every child that has something to say is named, in the order they were
/// started, and the sentence agrees with how many there are.
#[test]
fn several_children_are_named_and_the_note_agrees_with_their_number() {
    let events = inside_a_hosted_command();

    assert_eq!(
        note_with(&events, None, &[child("c1"), child("c2")]),
        "servo was killed while this command ran, which was waiting on sessions c1, c2 \
             to answer. Their turns were closed at the resume, so whatever they did up to \
             that point happened."
    );
    assert_eq!(
        note_with(&events, None, &[left_stopped("c1"), left_stopped("c2")]),
        "servo was killed while this command ran, which was waiting on sessions c1, c2. \
             Their work was still running at the resume and was stopped, so whatever they \
             did up to that point happened."
    );
    assert_eq!(
        note_with(
            &events,
            None,
            &[left_unverified("c1"), left_unverified("c2")]
        ),
        "servo was killed while this command ran, which was waiting on sessions c1, c2. \
             Their work could not be confirmed stopped at the resume and may still be \
             running, so what they did is unknown."
    );
}

/// The note says no more than its weakest member allows: one child that could
/// not be confirmed stopped keeps the stopped one beside it from being claimed.
#[test]
fn several_children_read_as_the_weakest_of_them() {
    let events = inside_a_hosted_command();

    let said = note_with(&events, None, &[left_stopped("c1"), left_unverified("c2")]);
    assert!(said.contains("sessions c1, c2"), "{said}");
    assert!(said.contains("could not be confirmed stopped"), "{said}");
    assert!(!said.contains("was stopped"), "{said}");
}

/// Only the children that have something to say are named: one that finished
/// its work long before the kill, or whose commands were already gone, has
/// nothing to do with what the call was waiting on.
#[test]
fn a_child_with_nothing_to_report_is_not_named() {
    let events = inside_a_hosted_command();
    let finished = Descendant {
        interrupted: false,
        ..child("done")
    };
    let gone = Descendant {
        interrupted: false,
        reaped: vec![Reaped::Gone],
        ..child("gone")
    };

    assert_eq!(
        note_with(
            &events,
            None,
            &[finished.clone(), child("c1"), gone.clone()]
        ),
        CLOSED
    );
    assert_eq!(
        note_with(&events, Some(Leftover::Ended), &[finished, gone]),
        note_with(&events, Some(Leftover::Ended), &[]),
        "nothing below the call said anything, so its note is the one it always had"
    );
}

/// A grandchild's outcome reaches the call through the child that started it:
/// the call waited on the child, so the child is the one it names, and what
/// the grandchild left is what the note says.
#[test]
fn a_grandchilds_outcome_reaches_the_note_through_its_parent() {
    let events = inside_a_hosted_command();
    let grandchild = Descendant {
        interrupted: false,
        ..left_stopped("g1")
    };
    let middle = Descendant {
        interrupted: false,
        children: vec![grandchild],
        ..child("c1")
    };

    assert_eq!(
        note_with(&events, None, std::slice::from_ref(&middle)),
        STOPPED
    );

    let unreachable = Descendant {
        interrupted: false,
        unsettled: true,
        ..child("g1")
    };
    let held_below = Descendant {
        children: vec![unreachable],
        ..middle
    };
    assert_eq!(note_with(&events, None, &[held_below]), UNKNOWN);
}

/// The call's own verdict is about the shim that was running it, so it says
/// nothing about the work below it when it is "gone" or missing; a verdict
/// that the shim itself could not be confirmed stopped still counts, and so
/// does a stopped shim beside a child that is only known to have been closed.
#[test]
fn the_calls_own_verdict_and_the_childrens_read_as_the_weakest_of_them() {
    let events = inside_a_hosted_command();
    let closed = || vec![child("c1")];
    let stopped = || vec![left_stopped("c1")];
    let unknown = || vec![left_unverified("c1")];

    for (own, below, expected, case) in [
        (
            None,
            closed(),
            CLOSED,
            "no verdict says nothing of the work",
        ),
        (
            Some(Leftover::Ended),
            closed(),
            CLOSED,
            "a shim that was gone says nothing of it",
        ),
        (
            Some(Leftover::Stopped),
            closed(),
            STOPPED,
            "a stopped shim is a stop",
        ),
        (
            Some(Leftover::LeftAlone),
            closed(),
            UNKNOWN,
            "an unconfirmed shim is unknown",
        ),
        (None, stopped(), STOPPED, "no verdict beside a stop"),
        (
            Some(Leftover::Ended),
            stopped(),
            STOPPED,
            "a gone shim beside a stop",
        ),
        (Some(Leftover::Stopped), stopped(), STOPPED, "two stops"),
        (
            Some(Leftover::LeftAlone),
            stopped(),
            UNKNOWN,
            "unknown outranks a stop",
        ),
        (None, unknown(), UNKNOWN, "no verdict beside unknown"),
        (
            Some(Leftover::Ended),
            unknown(),
            UNKNOWN,
            "a gone shim beside unknown",
        ),
        (
            Some(Leftover::Stopped),
            unknown(),
            UNKNOWN,
            "unknown below outranks a stop",
        ),
        (
            Some(Leftover::LeftAlone),
            unknown(),
            UNKNOWN,
            "unknown twice",
        ),
    ] {
        assert_eq!(note_with(&events, own, &below), expected, "{case}");
    }
}

/// Only a hosted command can wait on a child. A plain `sleep 5` running beside
/// an orphaned child has nothing to do with it, and blaming the child on it
/// would tell the model a different command may have done what it did.
#[test]
fn a_call_that_was_not_hosting_a_command_is_not_blamed_on_the_children() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
    ];
    let below = [left_stopped("c1")];

    assert_eq!(
        note_with(&events, Some(Leftover::Stopped), &below),
        note_with(&events, Some(Leftover::Stopped), &[])
    );
    assert_eq!(
        note_with(&events, None, &below),
        NO_VERDICT_NOTE,
        "a missing verdict is still a missing verdict"
    );
}

/// Pins an approximation, not an ideal (ADR-0027, Consequences). The blame is
/// by an open `command.invoked` with the call's id, not by what the command
/// is, so a hosted command that never delegated, here `hello`, is blamed on an
/// older session below that the kill left interrupted, stopped or unsettled,
/// and the call's own "may have finished" is dropped. Refining it means
/// recording the call on `child.spawned`, which is a protocol change: when that
/// lands, this test is the one to change on purpose.
#[test]
fn a_hosted_command_that_did_not_delegate_is_still_blamed_on_older_sessions_below_it() {
    let mut events = inside_a_hosted_command();
    events[3] = committed(
        4,
        CommittedPayload::CommandInvoked {
            call_id: Some(CallId::from("call_a")),
            invocation_id: InvocationId::from("inv_1"),
            name: "hello".to_owned(),
            argv: Vec::new(),
        },
    );
    let unblamed = note_with(&events, Some(Leftover::Ended), &[]);
    assert!(unblamed.contains("may have finished"), "{unblamed}");

    let older = [left_stopped("c1")];
    let blamed = note_with(&events, Some(Leftover::Ended), &older);

    assert_eq!(blamed, STOPPED);
    assert!(!blamed.contains("may have finished"), "{blamed}");
    let interrupted = note_with(&events, Some(Leftover::Ended), &[child("c1")]);
    assert_eq!(interrupted, CLOSED, "an interrupted session is blamed too");
    let unsettled = Descendant {
        interrupted: false,
        unsettled: true,
        ..child("c1")
    };
    assert_eq!(
        note_with(&events, Some(Leftover::Ended), &[unsettled]),
        UNKNOWN,
        "so is one that could not be settled"
    );
}

/// The command has to be the running call's: one another call hosted, or one
/// that had already ended, is not what the shell was waiting on.
#[test]
fn a_command_another_call_hosted_or_one_that_ended_is_not_what_the_call_waited_on() {
    let other = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
        committed(3, tool_started("call_b")),
        committed(4, invoked(Some("call_b"), "inv_1")),
        committed(
            5,
            CommittedPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_1"),
                exit_code: 0,
                duration_ms: 3,
            },
        ),
        committed(6, tool_finished("call_b")),
        committed(7, tool_started("call_a")),
        committed(8, invoked(Some("call_b"), "inv_2")),
    ];
    let ended = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
        committed(4, invoked(Some("call_a"), "inv_1")),
        committed(
            5,
            CommittedPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_1"),
                exit_code: 0,
                duration_ms: 3,
            },
        ),
    ];
    let below = [left_stopped("c1")];

    for events in [other, ended] {
        assert_eq!(
            note_with(&events, Some(Leftover::Ended), &below),
            note_with(&events, Some(Leftover::Ended), &[])
        );
    }
}

/// A hosted command that no call started, such as one a background job
/// ran, has no call whose result could carry the blame.
#[test]
fn a_command_no_call_started_blames_nothing_on_the_running_call() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
        committed(3, tool_started("call_a")),
        committed(4, invoked(None, "inv_1")),
    ];

    assert_eq!(
        note_with(&events, Some(Leftover::Ended), &[left_stopped("c1")]),
        note_with(&events, Some(Leftover::Ended), &[])
    );
}

/// The command exited and the call was waiting on an answer, which a child
/// cannot be part of: the approval note keeps the call.
#[test]
fn the_pending_approval_note_outranks_the_children() {
    let mut events = inside_a_hosted_command();
    events.push(committed(
        5,
        CommittedPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_7"),
            call_id: CallId::from("call_a"),
            detail: servo_agent_plugin_sdk::Escalation::new(Some(1), Vec::new(), None),
        },
    ));

    assert_eq!(
        note_with(&events, Some(Leftover::Stopped), &[left_unverified("c1")]),
        UNANSWERED_APPROVAL_NOTE
    );
}

/// With no call running there is nothing to say, whatever was found below.
#[test]
fn nothing_is_blamed_when_no_call_was_running() {
    let events = vec![
        committed(1, started("turn_1")),
        committed(2, reply("req_2", "msg_3", &["call_a"])),
    ];

    let repair = recovery_with(&events, None, &[left_unverified("c1")]).repair;
    assert_eq!(result_of(&repair, "call_a").0, "");
    assert_eq!(repair, recovery(&events).repair);
}

/// A result that carries a child's account is still counted in bytes and
/// lines, like every other note a call is given.
#[test]
fn a_note_about_a_child_is_counted_like_any_other() {
    let events = inside_a_hosted_command();
    let repair = recovery_with(&events, None, &[left_stopped("c1")]).repair;

    let (note, bytes, lines) = result_of(&repair, "call_a");
    assert_eq!(bytes, note.len() as u64);
    assert_eq!(lines, 1);
}

/// The hosted command is closed before the call that hosted it whatever was
/// found below, so the order the repair has always had is kept.
#[test]
fn what_was_found_below_does_not_reorder_the_repair() {
    let events = inside_a_hosted_command();
    let with = recovery_with(&events, None, &[left_stopped("c1")]).repair;
    let without = recovery_with(&events, None, &[]).repair;

    let kinds = |repair: &[CommittedPayload]| -> Vec<&'static str> {
        repair
            .iter()
            .map(|payload| match payload {
                CommittedPayload::CommandFinished { .. } => "command.finished",
                CommittedPayload::ToolFinished { .. } => "tool.finished",
                CommittedPayload::TurnFinished { .. } => "turn.finished",
                _ => "other",
            })
            .collect()
    };
    assert_eq!(
        kinds(&with),
        ["command.finished", "tool.finished", "turn.finished"]
    );
    assert_eq!(kinds(&with), kinds(&without));
}

/// The turn the process died in is the one a resume closes, and whether one
/// is left open is what says a session was running when the servo was killed.
#[test]
fn a_turn_that_never_finished_is_left_open() {
    let events = vec![
        committed(1, created()),
        committed(2, started("turn_1")),
        committed(3, reply("req_2", "msg_3", &[])),
    ];
    assert!(turn_left_open(&events));
}

#[test]
fn a_turn_that_finished_or_never_started_is_not_left_open() {
    let finished = vec![
        committed(1, started("turn_1")),
        committed(2, finished("turn_1", TurnReason::Interrupted)),
    ];
    assert!(!turn_left_open(&finished), "a finished turn is closed");
    assert!(!turn_left_open(&[]), "an empty log ran nothing");
    assert!(
        !turn_left_open(&[committed(1, created()), committed(2, user("msg_1"))]),
        "a message with no turn started nothing"
    );
}

/// Only the last turn counts: an earlier one that never finished is past
/// repairing, and the session moved on from it.
#[test]
fn only_the_last_turn_decides_whether_a_turn_was_left_open() {
    let moved_on = vec![
        committed(1, started("turn_1")),
        committed(2, started("turn_2")),
        committed(3, finished("turn_2", TurnReason::Completed)),
    ];
    assert!(!turn_left_open(&moved_on));

    let reopened = vec![
        committed(1, started("turn_1")),
        committed(2, finished("turn_1", TurnReason::Completed)),
        committed(3, started("turn_2")),
    ];
    assert!(turn_left_open(&reopened));
}

/// A store that hands over a slice rather than a vector is read the same way,
/// with nothing dropped.
#[test]
fn a_stored_log_built_from_a_slice_keeps_its_events() {
    let log = StoredLog::from_slice(&[committed(1, started("turn_1"))]);
    assert_eq!(log.events.len(), 1);
    assert_eq!(log.dropped_bytes, 0);
}

fn shell_started(shell_id: &str, command: &str) -> CommittedPayload {
    CommittedPayload::ShellStarted {
        shell_id: CallId::from(shell_id),
        command: command.to_owned(),
        timeout_s: 120,
    }
}

fn shell_finished(shell_id: &str, msg_id: &str) -> CommittedPayload {
    CommittedPayload::ShellFinished {
        shell_id: CallId::from(shell_id),
        msg_id: MsgId::from(msg_id),
        command: "make".to_owned(),
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(3, "ok".to_owned())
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

/// A person's command between two turns, which the process died in.
fn a_command_the_process_died_in() -> Vec<Event> {
    vec![
        committed(1, created()),
        committed(2, user("msg_1")),
        committed(3, started("turn_2")),
        committed(4, reply("req_3", "msg_4", &[])),
        committed(5, finished("turn_2", TurnReason::Completed)),
        committed(6, shell_started("shell_5", "make")),
    ]
}

/// The command a person ran has no turn to be closed with, so a log whose last
/// turn is over still has an open start. It gets the result a live interrupt
/// would have written, so the model does not read a conversation in which the
/// person's command never ended, and the id it is given is one nothing used.
#[test]
fn a_persons_command_the_process_died_in_is_closed_as_interrupted() {
    let recovery = recovery(&a_command_the_process_died_in());

    assert_eq!(recovery.repair.len(), 1, "{:?}", recovery.repair);
    let CommittedPayload::ShellFinished {
        shell_id,
        msg_id,
        command,
        outcome:
            servo_agent_plugin_sdk::protocol::ExecOutcome {
                exit_code,
                signal,
                timed_out,
                interrupted,
                output_inline,
                output_bytes,
                output_lines,
                ..
            },
        ..
    } = &recovery.repair[0]
    else {
        panic!("a result for the command: {:?}", recovery.repair);
    };
    assert_eq!(shell_id.as_str(), "shell_5");
    assert_eq!(command, "make");
    assert_eq!((*exit_code, *signal, *timed_out), (None, None, false));
    assert!(interrupted);
    assert_eq!(output_inline.as_str(), NO_VERDICT_NOTE);
    assert_eq!(*output_bytes, NO_VERDICT_NOTE.len() as u64);
    assert_eq!(*output_lines, 1);
    assert_eq!(msg_id.as_str(), "msg_6", "the next id above shell_5");
    assert_eq!(recovery.last_counter, 6, "and nothing mints it again");
}

#[test]
fn a_developer_message_id_raises_the_next_minted_id() {
    let mut events = a_command_the_process_died_in();
    events.push(committed(
        7,
        CommittedPayload::DeveloperMessage {
            prompt_changes: Vec::new(),
            msg_id: MsgId::from("msg_7"),
            content: "a background job settled".to_owned(),
            trigger: Some(servo_agent_plugin_sdk::WakeTrigger::BackgroundJobs { count: 1 }),
            steered: false,
            quiet: false,
        },
    ));
    let recovery = recovery(&events);
    let CommittedPayload::ShellFinished { msg_id, .. } = &recovery.repair[0] else {
        panic!("a result for the command: {:?}", recovery.repair);
    };
    assert_eq!(msg_id.as_str(), "msg_8");
    assert_eq!(recovery.last_counter, 8);
}

#[test]
fn the_id_of_a_message_from_elsewhere_raises_the_next_minted_id() {
    let mut events = a_command_the_process_died_in();
    events.push(committed(
        7,
        CommittedPayload::OutsideMessage {
            msg_id: MsgId::from("msg_7"),
            content: Vec::new(),
            from: "acme/app#7".to_owned(),
            steered: false,
            queue_id: None,
        },
    ));
    assert_eq!(recovery(&events).last_counter, 8);
}

/// What the executor found of the command's group is what the result says, the
/// way it is for a model's command.
#[test]
fn a_persons_command_reports_what_became_of_its_process_group() {
    for (leftover, said) in [
        (Leftover::Stopped, "was stopped"),
        (Leftover::LeftAlone, "could not be confirmed stopped"),
        (Leftover::Ended, "may have finished"),
    ] {
        let recovery = recovery_with(&a_command_the_process_died_in(), Some(leftover), &[]);
        let CommittedPayload::ShellFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
            ..
        } = &recovery.repair[0]
        else {
            panic!("a result for the command: {:?}", recovery.repair);
        };
        assert!(
            output_inline.contains(said),
            "{leftover:?}: {output_inline}"
        );
    }
}

/// A command that ended needs nothing, and closing it again would give the log
/// two accounts of one command.
#[test]
fn a_persons_command_that_finished_is_not_closed_again() {
    let mut events = a_command_the_process_died_in();
    events.push(committed(7, shell_finished("shell_5", "msg_6")));
    let recovery = recovery(&events);
    assert!(recovery.is_empty(), "{:?}", recovery.repair);
    assert_eq!(
        recovery.last_counter, 6,
        "the ids the command used are counted, so none is issued twice"
    );
}

/// A session that has not had a turn can still have run a command, and its log
/// has no `turn.started` to hang a repair on.
#[test]
fn a_persons_command_in_a_session_with_no_turn_is_closed() {
    let events = vec![
        committed(1, created()),
        committed(2, shell_started("shell_1", "pwd")),
    ];
    let recovery = recovery(&events);
    assert!(matches!(
                recovery.repair.as_slice(),
                [CommittedPayload::ShellFinished {
        shell_id,
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome {
        interrupted: true,
        ..
    },
        ..
    }] if shell_id.as_str() == "shell_1"
            ));
    assert_eq!(recovery.turn_id, None, "no turn was open");
}

/// A request to rerun the command was open when the process died: it granted
/// nothing, and the log says so before the command's own result, which says
/// it was not rerun.
#[test]
fn a_persons_command_waiting_on_an_approval_is_denied_and_says_it_was_not_rerun() {
    let mut events = a_command_the_process_died_in();
    events.push(committed(
        7,
        CommittedPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_7"),
            call_id: CallId::from("shell_5"),
            detail: servo_agent_plugin_sdk::Escalation::new(Some(1), Vec::new(), None),
        },
    ));
    let recovery = recovery(&events);

    assert_eq!(
        recovery.repair[0],
        CommittedPayload::ApprovalResolved {
            approval_id: ApprovalId::from("apr_7"),
            decision: ApprovalDecision::Deny,
            by: ApprovalBy::Policy,
        }
    );
    let CommittedPayload::ShellFinished {
        msg_id,
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
        ..
    } = &recovery.repair[1]
    else {
        panic!(
            "the command is closed after the approval: {:?}",
            recovery.repair
        );
    };
    assert_eq!(output_inline.as_str(), UNANSWERED_APPROVAL_NOTE);
    assert_eq!(msg_id.as_str(), "msg_8", "above apr_7");
}

/// A command asked about ahead of its run has done nothing, which is what the
/// model is told.
#[test]
fn a_persons_command_that_was_asked_about_before_it_ran_says_it_did_not() {
    let mut events = a_command_the_process_died_in();
    events.push(committed(
        7,
        CommittedPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_7"),
            call_id: CallId::from("shell_5"),
            detail: servo_agent_plugin_sdk::Escalation::new(None, Vec::new(), None),
        },
    ));
    let recovery = recovery(&events);

    let CommittedPayload::ShellFinished {
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
        ..
    } = &recovery.repair[1]
    else {
        panic!(
            "the command is closed after the approval: {:?}",
            recovery.repair
        );
    };
    assert_eq!(output_inline.as_str(), UNSTARTED_APPROVAL_NOTE);
}

/// A plugin command the person's command was hosting is closed once, before the
/// result of the command that hosted it, whether or not a turn ever started to
/// scan for it.
#[test]
fn an_invocation_a_persons_command_was_hosting_is_closed_once() {
    let invoked = CommittedPayload::CommandInvoked {
        call_id: Some(CallId::from("shell_1")),
        invocation_id: InvocationId::from("inv_1"),
        name: "context".to_owned(),
        argv: Vec::new(),
    };
    let closed = CommittedPayload::CommandFinished {
        invocation_id: InvocationId::from("inv_1"),
        exit_code: 1,
        duration_ms: 0,
    };
    for (name, turns) in [("with no turn", false), ("after a turn", true)] {
        let mut events = vec![committed(1, created())];
        if turns {
            events.push(committed(2, started("turn_2")));
            events.push(committed(3, finished("turn_2", TurnReason::Completed)));
        }
        let at = events.len() as u64;
        events.push(committed(at + 1, shell_started("shell_1", "context")));
        events.push(committed(at + 2, invoked.clone()));

        let repair = recovery(&events).repair;
        assert_eq!(repair.len(), 2, "{name}: {repair:?}");
        assert_eq!(repair[0], closed, "{name}");
        assert!(
            matches!(&repair[1], CommittedPayload::ShellFinished { .. }),
            "{name}: {repair:?}"
        );
    }
}

/// The repaired log folds to the message the live interrupt would have, so the
/// resumed model is told what became of a command the person ran.
#[test]
fn a_repaired_persons_command_folds_to_an_interrupted_user_message() {
    let mut events = a_command_the_process_died_in();
    for payload in recovery_with(&events, Some(Leftover::Stopped), &[]).repair {
        let seq = events.len() as u64 + 1;
        events.push(committed(seq, payload));
    }
    let snapshot = crate::fold::fold(events);
    let last = snapshot.messages.last().expect("a message").text();
    assert!(
        last.starts_with("<shell command=\"make\">\ninterrupted by user\nservo was killed"),
        "{last}"
    );
    assert_eq!(snapshot.last_message_id, Some(MsgId::from("msg_6")));
}

/// A command a person ran that was hosting a plugin command can have been
/// waiting on a session below it, so its result names that session, as a model's
/// call would.
#[test]
fn a_persons_command_that_was_hosting_a_command_names_the_sessions_below() {
    let events = vec![
        committed(1, created()),
        committed(2, shell_started("shell_1", "make")),
        committed(3, invoked(Some("shell_1"), "inv_1")),
    ];
    let recovery = recovery_with(&events, Some(Leftover::Ended), &[left_stopped("c1")]);
    let said = recovery
        .repair
        .iter()
        .find_map(|payload| match payload {
            CommittedPayload::ShellFinished {
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
                ..
            } => Some(output_inline.clone()),
            _ => None,
        })
        .expect("a result for the command");
    assert!(said.contains("waiting on session c1"), "{said}");
    assert!(
            recovery.repair.iter().any(
                |payload| matches!(payload, CommittedPayload::CommandFinished { invocation_id, .. } if invocation_id.as_str() == "inv_1")
            ),
            "the invocation it hosted is closed first"
        );
}

/// After a finished turn the turn's own repair already closes the plugin command
/// the person's command was hosting, which says nothing about whether the
/// sessions below it were still running: the log did, and the command is
/// still named as the one that waited on them, with the invocation closed once.
#[test]
fn a_hosting_command_still_names_the_sessions_below_when_the_turn_repair_closed_its_invocation() {
    let events = vec![
        committed(1, created()),
        committed(2, started("turn_2")),
        committed(3, finished("turn_2", TurnReason::Completed)),
        committed(4, shell_started("shell_5", "make")),
        committed(5, invoked(Some("shell_5"), "inv_1")),
    ];
    let recovery = recovery_with(&events, Some(Leftover::Ended), &[left_stopped("c1")]);
    let closed = recovery
            .repair
            .iter()
            .filter(|payload| {
                matches!(payload, CommittedPayload::CommandFinished { invocation_id, .. } if invocation_id.as_str() == "inv_1")
            })
            .count();
    assert_eq!(closed, 1, "{:?}", recovery.repair);
    let said = recovery
        .repair
        .iter()
        .find_map(|payload| match payload {
            CommittedPayload::ShellFinished {
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
                ..
            } => Some(output_inline.clone()),
            _ => None,
        })
        .expect("a result for the command");
    assert!(said.contains("waiting on session c1"), "{said}");
}

/// A command that hosted nothing cannot have been waiting on a child, so the
/// sessions below are not blamed on it.
#[test]
fn a_persons_command_that_hosted_nothing_is_not_blamed_on_the_sessions_below() {
    let events = vec![
        committed(1, created()),
        committed(2, shell_started("shell_1", "make")),
    ];
    let said = |descendants: &[Descendant]| {
        recovery_with(&events, Some(Leftover::Ended), descendants)
            .repair
            .into_iter()
            .find_map(|payload| match payload {
                CommittedPayload::ShellFinished {
                    outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
                    ..
                } => Some(output_inline),
                _ => None,
            })
            .expect("a result for the command")
    };
    assert_eq!(said(&[left_stopped("c1")]), said(&[]));
}

use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Whatever mix of replies, repeated call ids, and answers a killed turn
    /// left behind, recovery closes every open call and the folded transcript
    /// has one tool result per assistant call.
    #[test]
    fn recovery_gives_each_call_exactly_one_result(
        batches in prop::collection::vec((any::<u8>(), any::<u8>()), 1..=4),
    ) {
        let mut events = vec![committed(1, started("turn_1"))];
        let mut seq = 2u64;
        for (batch, (call_mask, answer_mask)) in batches.into_iter().enumerate() {
            let names: Vec<&str> = ["call_a", "call_b", "call_c"]
                .into_iter()
                .enumerate()
                .filter(|(bit, _)| call_mask & (1 << bit) != 0)
                .map(|(_, name)| name)
                .collect();
            events.push(committed(
                seq,
                reply(&format!("req_{batch}"), &format!("msg_{batch}"), &names),
            ));
            seq += 1;
            for (bit, name) in ["call_a", "call_b", "call_c"].into_iter().enumerate() {
                if call_mask & (1 << bit) != 0 && answer_mask & (1 << bit) != 0 {
                    events.push(committed(seq, tool_finished(name)));
                    seq += 1;
                }
            }
        }
        for payload in recovery(&events).repair {
            events.push(committed(seq, payload));
            seq += 1;
        }

        let snapshot = crate::fold::fold(events);
        let mut calls = std::collections::BTreeMap::<String, usize>::new();
        let mut results = std::collections::BTreeMap::<String, usize>::new();
        for message in snapshot.messages {
            match message {
                Message::Assistant { blocks, .. } => {
                    for block in blocks {
                        if let servo_agent_plugin_sdk::AssistantBlock::ToolCall(call) = block {
                            *calls.entry(call.call_id.as_str().to_owned()).or_default() += 1;
                        }
                    }
                }
                Message::Tool { tool_call_id, .. } => {
                    *results
                        .entry(tool_call_id.as_str().to_owned())
                        .or_default() += 1;
                }
                _ => {}
            }
        }
        prop_assert_eq!(results, calls);
    }
}

fn log_of(payloads: Vec<CommittedPayload>) -> Vec<Event> {
    payloads
        .into_iter()
        .enumerate()
        .map(|(seq, payload)| committed(seq as u64 + 1, payload))
        .collect()
}

/// A person's `!` command that was waiting on a question when the process died
/// closes the question once, and says nobody answered it.
#[test]
fn a_shell_command_left_asking_closes_its_question_once_and_says_so() {
    let events = log_of(vec![
        created(),
        CommittedPayload::ShellStarted {
            shell_id: CallId::from("shell_1"),
            command: "ask".to_owned(),
            timeout_s: 120,
        },
        question_requested("q_2", "shell_1"),
    ]);

    let repair = recovery(&events).repair;

    assert_eq!(
        repair
            .iter()
            .filter(|payload| matches!(payload, CommittedPayload::QuestionResolved { .. }))
            .count(),
        1,
        "{repair:?}"
    );
    let note = repair
        .iter()
        .find_map(|payload| match payload {
            CommittedPayload::ShellFinished { outcome, .. } => Some(outcome.output_inline.as_str()),
            _ => None,
        })
        .expect("the command is closed");
    assert_eq!(note, UNANSWERED_QUESTION_NOTE);
}
