use serde_json::json;

use super::*;

/// Read `events`, each a kind and its data, as one reply.
fn read(events: &[(&str, Value)]) -> (Vec<ModelDelta>, Step) {
    let mut reply = Reply::new(["bash".to_owned()].into(), Some("Fusion"));
    let mut out = VecDeque::new();
    let mut credits = 0.0;
    for (kind, data) in events {
        let agent = (data["agent"] == true).then_some("a1");
        let event = crate::tests::event(kind, data.clone());
        let mut event: SessionEvent = serde_json::from_value(event).expect("an event");
        event.agent_id = agent.map(str::to_owned);
        match reply.take(&event, &mut credits, &mut out) {
            Step::On => {}
            Step::Over(end) => {
                reply.finish(end, &mut out);
                return (out.into(), Step::Over(end));
            }
            step => return (out.into(), step),
        }
    }
    (out.into(), Step::On)
}

fn texts(deltas: &[ModelDelta]) -> (String, String) {
    let (mut said, mut thought) = (String::new(), String::new());
    for delta in deltas {
        match delta {
            ModelDelta::Text(piece) => said.push_str(&piece.text),
            ModelDelta::Reasoning(piece) => thought.push_str(&piece.text),
            _ => {}
        }
    }
    (said, thought)
}

fn end(deltas: &[ModelDelta]) -> (&str, Usage, Option<&str>) {
    let served = deltas.iter().find_map(|delta| match delta {
        ModelDelta::Served(served) => served.model.as_deref(),
        _ => None,
    });
    let Some(ModelDelta::Finish {
        finish_reason,
        usage,
    }) = deltas.last()
    else {
        panic!("no finish in {deltas:?}");
    };
    (finish_reason.as_str(), *usage, served)
}

/// What the person is told beside the reply.
fn told(deltas: &[ModelDelta]) -> Vec<&str> {
    let told = deltas.iter().filter_map(|delta| match delta {
        ModelDelta::Notice { message, .. } => Some(message.as_str()),
        _ => None,
    });
    told.collect()
}

/// The router and the models it used, when the reply says so.
fn routed(deltas: &[ModelDelta]) -> Option<(&str, Vec<&str>)> {
    deltas.iter().find_map(|delta| match delta {
        ModelDelta::Served(served) => served.routed.as_ref().map(|routed| {
            let models = routed.models.iter().map(String::as_str).collect();
            (routed.router.as_str(), models)
        }),
        _ => None,
    })
}

#[test]
fn text_that_streamed_is_not_said_twice_and_text_that_did_not_is_said() {
    let (deltas, _) = read(&[
        (
            "assistant.reasoning_delta",
            json!({ "deltaContent": "Hm." }),
        ),
        (
            "assistant.message_delta",
            json!({ "messageId": "a", "deltaContent": "He" }),
        ),
        (
            "assistant.message",
            json!({ "messageId": "a", "content": "Hello" }),
        ),
        (
            "assistant.message",
            json!({ "messageId": "b", "content": " there" }),
        ),
        (
            "assistant.message_delta",
            json!({ "agent": true, "messageId": "c", "deltaContent": "x" }),
        ),
        ("session.idle", json!({})),
    ]);
    assert_eq!(texts(&deltas), ("Hello there".to_owned(), "Hm.".to_owned()));
    assert_eq!(end(&deltas).0, "stop");
}

#[test]
fn a_call_of_an_unknown_tool_is_the_runtimes_and_parts_are_one_reply() {
    let call = |id: &str, name: &str| json!({ "toolCallId": id, "name": name });
    let (deltas, step) = read(&[
        (
            "assistant.message",
            json!({ "content": "", "toolRequests": [call("x", "edit")] }),
        ),
        (
            "assistant.message",
            json!({ "content": "", "toolRequests": [call("a", "bash")],
            "chunkIndex": 0, "chunkCount": 2 }),
        ),
        (
            "assistant.message",
            json!({ "content": "", "toolRequests": [call("b", "bash")],
            "chunkIndex": 1, "chunkCount": 2 }),
        ),
    ]);
    assert!(matches!(step, Step::Over(End::Calls)));
    let ids: Vec<String> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ModelDelta::ToolCall { id, arguments, .. } => {
                assert_eq!(arguments.as_deref(), Some("{}"));
                id.as_ref().map(ToString::to_string)
            }
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["a", "b"]);
}

#[test]
fn a_fusion_turn_shows_its_steps_as_thinking_and_answers_once() {
    let step = |phase: &str, more: Value| {
        let mut data =
            json!({ "fusion": { "fusionId": "f", "pattern": "cascade", "phaseId": phase } });
        for (name, value) in more.as_object().expect("an object") {
            data[name] = value.clone();
        }
        data
    };
    let settled = json!({ "messageId": "z", "content": "Final.",
        "fusion": { "fusionId": "f", "pattern": "cascade", "commitId": "c" } });
    let mut events = vec![
        (
            "session.fusion_resolved",
            json!({ "pattern": "cascade", "hint": "Draft, then check",
            "primaryModel": "small", "judgeModel": "judge", "repairModel": "large" }),
        ),
        (
            "assistant.fusion_phase_started",
            json!({ "phaseKind": "primary", "model": "small" }),
        ),
        (
            "assistant.message_delta",
            step("p", json!({ "messageId": "a", "deltaContent": "Draft." })),
        ),
        (
            "assistant.message",
            step("p", json!({ "messageId": "a", "content": "Draft." })),
        ),
        (
            "assistant.usage",
            step(
                "p",
                json!({ "model": "small", "inputTokens": 100, "outputTokens": 5,
            "copilotUsage": { "totalNanoAiu": 2e9 } }),
            ),
        ),
        (
            "assistant.usage",
            json!({ "model": "judge", "inputTokens": 900, "outputTokens": 1,
            "fusion": { "pattern": "cascade", "conversationScope": "review" },
            "copilotUsage": { "totalNanoAiu": 3e9 } }),
        ),
        (
            "assistant.fusion_phase_completed",
            json!({ "phaseId": "j", "conversationScope": "review",
            "content": "Not enough." }),
        ),
        (
            "assistant.fusion_phase_completed",
            json!({ "phaseId": "r", "conversationScope": "root",
            "content": "Final." }),
        ),
        ("assistant.message", settled),
        (
            "session.fusion_completed",
            json!({ "finalSourceModel": "large", "finalSourcePhaseId": "r",
            "totalNanoAiu": 9e9 }),
        ),
        ("session.idle", json!({})),
    ];
    let (deltas, _) = read(&events);
    let (said, thought) = texts(&deltas);
    assert_eq!(said, "Final.");
    for shown in ["primary: small", "Draft.", "Not enough."] {
        assert!(thought.contains(shown), "{thought}");
    }
    // How it goes about it is the person's to see, and not a thought.
    assert!(!thought.contains("Draft, then check"), "{thought}");
    assert_eq!(
        told(&deltas),
        [
            "Fusion is using Cascade: Draft, then check",
            "Fusion picked small to answer, judge to check it and large to repair it if needed",
        ]
    );
    let (_, usage, served) = end(&deltas);
    // The size of the conversation is the drafter's, and the charge the whole turn's.
    assert_eq!(usage.input_tokens, 100);
    assert_eq!(usage.charged_nano_usd, Some(90_000_000));
    // Another model than was asked for is no surprise to warn about.
    assert_eq!(served, None);
    assert_eq!(routed(&deltas), Some(("Fusion", vec!["small", "judge"])));

    // A runtime that does not state the answer again leaves the last step's.
    events.remove(8);
    assert_eq!(texts(&read(&events).0).0, "Final.");
}

#[test]
fn a_single_pattern_streams_as_any_model_does() {
    let (deltas, _) = read(&[
        (
            "session.fusion_route_failed",
            json!({ "fallbackModel": "m" }),
        ),
        ("assistant.usage", json!({ "model": "m" })),
        (
            "assistant.message_delta",
            json!({ "messageId": "a", "deltaContent": "Hi",
            "fusion": { "pattern": "single" } }),
        ),
        ("session.idle", json!({})),
    ]);
    assert_eq!(texts(&deltas).0, "Hi");
    assert_eq!(
        told(&deltas),
        ["Fusion could not choose a model, so m answers"]
    );
    assert_eq!(end(&deltas).2, Some("m"));
    assert_eq!(routed(&deltas), None, "Fusion chose nothing");
    // Nothing said what it cost, which is not the same as free.
    assert_eq!(end(&deltas).1.charged_nano_usd, None);
}

#[test]
fn a_turn_that_goes_to_one_model_names_it_once() {
    let (deltas, _) = read(&[
        (
            "session.fusion_resolved",
            json!({ "pattern": "single", "primaryModel": "large",
            "hint": "Using Single: one solver will work on your request." }),
        ),
        (
            "assistant.usage",
            json!({ "model": "large", "responseModel": "large-2026-11-01" }),
        ),
        // What a helper of the runtime's own used did not write the answer.
        ("assistant.usage", json!({ "model": "tiny", "agent": true })),
        ("session.idle", json!({})),
    ]);
    assert_eq!(
        told(&deltas),
        [
            "Fusion is using Single: one solver will work on your request.",
            "Fusion picked large",
        ]
    );
    assert_eq!(routed(&deltas), Some(("Fusion", vec!["large"])));
    assert_eq!(end(&deltas).2, None);
}

#[test]
fn a_plan_with_critics_names_each() {
    let (deltas, _) = read(&[(
        "session.fusion_resolved",
        json!({ "pattern": "critique", "primaryModel": "large",
            "critics": [{ "model": "one" }, { "model": "one" }, { "model": "two" }] }),
    )]);
    assert_eq!(
        told(&deltas),
        [
            "Fusion is using Critique",
            "Fusion picked large to answer and one and two to review it",
        ]
    );
}

#[test]
fn an_error_is_of_the_kind_a_built_in_provider_gives_it() {
    let of = |data: Value| match read(&[("session.error", data)]).1 {
        Step::Failed(error) => error,
        step => panic!("{step:?}"),
    };
    let quota = of(json!({ "errorType": "quota", "message": "None left", "statusCode": 429 }));
    assert!(quota.is_quota() && !quota.is_retryable());
    let long = of(json!({ "errorType": "context_limit", "message": "Too long" }));
    assert!(long.is_context_length());
    let busy =
        of(json!({ "errorType": "rate_limit", "message": "Wait", "retryAfterSeconds": 1.5 }));
    assert!(busy.is_retryable());
    assert_eq!(busy.retry_after().map(|wait| wait.as_millis()), Some(1500));
    assert_eq!(
        of(json!({ "errorType": "capacity", "message": "" })).status(),
        Some(503)
    );
    let policy = of(json!({ "errorType": "policy", "message": "Off", "errorCode": "p" }));
    assert_eq!((policy.status(), policy.code()), (Some(403), Some("p")));
    let out = of(json!({ "errorType": "authentication", "message": "Expired" }));
    assert!(matches!(out, Error::Secret { .. }));
    assert_eq!(
        of(json!({ "errorType": "x", "message": "m", "statusCode": 500 })).status(),
        Some(500)
    );
    assert_eq!(
        of(json!({ "errorType": "x", "message": "m" })).message(),
        "GitHub Copilot failed: m"
    );
}
