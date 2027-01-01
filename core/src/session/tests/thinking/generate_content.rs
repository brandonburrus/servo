//! Whole sessions encoded by the real Generate Content encoder: which signatures
//! go back, and on which part.

use super::*;

const PLACEHOLDER: &str = "skip_thought_signature_validator";

fn session(attempts: impl IntoIterator<Item = Attempt>) -> Run {
    let endpoint =
        ProviderEndpoint::new("generate_content".to_owned()).with_api_key(Some("k".to_owned()));
    let encoder = crate::GenerateContentFactory
        .create(&endpoint, "gemini-4-neon")
        .expect("builds");
    let mut run = Run::encoded_by("generate_content", encoder, attempts);
    run.session
        .set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
    run
}

fn signed(signature: &str) -> Option<ProviderOpaque> {
    Some(ProviderOpaque::new(
        json!({ "thoughtSignature": signature }),
    ))
}

fn thinks() -> ModelDelta {
    ModelDelta::Reasoning(ReasoningDelta::new("hm").with_block(Some(0)))
}

/// A signed reply without calls, as Gemini streams it: the signature comes last,
/// on an empty part.
fn answers(signature: &str, text: &str) -> Attempt {
    vec![
        Ok(thinks()),
        Ok(ModelDelta::Text(TextDelta::new(text).with_block(Some(1)))),
        Ok(ModelDelta::Text(
            TextDelta::new("")
                .with_block(Some(2))
                .with_opaque(signed(signature)),
        )),
        Ok(finish(FinishReason::STOP)),
    ]
}

fn runs(id: &str, command: &str, opaque: Option<ProviderOpaque>) -> Attempt {
    vec![
        Ok(thinks()),
        Ok(ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::from(id)),
            name: Some("bash".to_owned()),
            arguments: Some(json!({ "command": command, "description": "Run it" }).to_string()),
            opaque,
        }),
        Ok(finish(FinishReason::TOOL_CALLS)),
    ]
}

/// The signatures each request carried, after rebuilding every request from the
/// log and comparing it with what was sent.
fn carried(run: &Run) -> Vec<Vec<String>> {
    let bodies = run.provider.bodies.lock().unwrap();
    let requests = run
        .events()
        .into_iter()
        .filter(|event| matches!(event.payload, EventPayload::ModelRequest { .. }));
    for (event, sent) in requests.zip(bodies.iter()) {
        let seq = event.seq().expect("a committed event");
        let replayed =
            crate::replay::replay(&run.store, &run.open.meta().id, seq).expect("rebuilds");
        assert!(replayed.verified());
        let rebuilt: Value = serde_json::from_slice(&replayed.body).expect("json");
        assert_eq!(&rebuilt, sent);
    }
    bodies
        .iter()
        .map(|body| {
            body["contents"]
                .as_array()
                .expect("contents")
                .iter()
                .flat_map(|content| content["parts"].as_array().expect("parts"))
                .filter_map(|part| part["thoughtSignature"].as_str().map(str::to_owned))
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn signatures_go_back_through_a_tool_loop_the_next_turn_and_a_resume() {
    let mut run = session([
        runs("1", "true", signed("a")),
        answers("b", "done"),
        answers("c", "still here"),
    ]);
    run.say("one").await;
    run.resume();
    run.say("two").await;
    assert_eq!(carried(&run), [vec![], vec!["a"], vec!["a", "b"]]);
}

#[tokio::test]
async fn a_context_drop_in_the_middle_of_a_turn_keeps_the_signatures_that_are_left() {
    let mut run = session([
        answers("a", "hello"),
        runs("1", "true", signed("b")),
        runs("2", "true", signed("c")),
        answers("d", "done"),
    ]);
    run.say("one").await;

    let (store, id) = (run.store.clone(), run.open.meta().id.clone());
    let emitter = run.session.emitter().clone();
    let drops = move |event: &mut TestEvent<'_>| {
        let TestEvent::ToolBefore { .. } = event else {
            panic!("asked at another point");
        };
        let replies: Vec<MsgId> = store
            .committed(&id)
            .expect("the log reads")
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::ModelResponse { msg_id, .. } => Some(msg_id),
                _ => None,
            })
            .collect();
        // While the second call of the turn runs, its first step is dropped.
        if let [_, first_step, _] = replies.as_slice() {
            let edit = ContextEdit::new(ContextOp::Drop, vec![first_step.clone()], None);
            emitter.commit(CommittedPayload::ContextEdit { edit });
        }
        Ok(TestOutcome::Continue)
    };
    run.session.settings.hooks = vec![pointed(
        "drops",
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        drops,
    )];
    run.session.hooks = crate::session::chain_for(
        &run.session.settings,
        &run.session.shell,
        run.session.emitter.clone(),
    );
    run.say("two").await;
    assert_eq!(
        carried(&run),
        [vec![], vec!["a"], vec!["a", "b"], vec!["a", "c"]]
    );
}

#[tokio::test]
async fn calls_another_provider_made_go_without_a_signature_once_their_turn_is_over() {
    let mut run = session([
        runs("1", "true", None),
        answers("a", "done"),
        answers("b", "hi"),
        answers("c", "bye"),
    ]);
    run.session.settings.provider = "work".to_owned();
    run.say("one").await;
    run.session.settings.provider = "anthropic".to_owned();
    run.say("two").await;
    run.say("three").await;
    assert_eq!(
        carried(&run),
        [vec![], vec![PLACEHOLDER], vec![], vec!["b"]],
        "a call of the turn in progress has to have one"
    );
}

#[tokio::test]
async fn a_reply_the_redaction_changed_loses_every_signature_it_had() {
    let mut run = session([
        runs("1", "echo session-secret", signed("a")),
        answers("b", "it said session-secret"),
        answers("c", "bye"),
    ]);
    run.session.set_redaction(test_redaction());
    run.say("one").await;
    run.say("two").await;
    assert_eq!(carried(&run), [vec![], vec![PLACEHOLDER], vec![]]);
    let log = serde_json::to_string(&run.events()).expect("json");
    let kept = |signature: &str| log.contains(&format!(r#""thoughtSignature":"{signature}""#));
    assert_eq!(["a", "b", "c"].map(kept), [false, false, true], "{log}");
}

#[tokio::test]
async fn a_reply_cut_off_before_its_signature_sends_its_words_and_no_thoughts() {
    let mut run = session([
        vec![
            Ok(thinks()),
            Ok(ModelDelta::Text(TextDelta::new("half").with_block(Some(1)))),
            Ok(finish(FinishReason::LENGTH)),
        ],
        answers("a", "whole"),
    ]);
    run.say("one").await;
    run.say("two").await;
    assert_eq!(carried(&run), [vec![] as Vec<String>, vec![]]);
    let bodies = run.provider.bodies.lock().unwrap();
    assert_eq!(
        bodies[1]["contents"][1]["parts"],
        json!([{ "text": "half" }])
    );
}
