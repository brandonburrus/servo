//! The same over the real Interactions encoder, where a thought may go to any model
//! of the provider entry that made it.

use super::*;

/// The model [`Run`] starts on, which the encoder has to name for a request to be
/// rebuilt.
const MODEL: &str = "claude-opus-5-6";

/// A session whose requests the Interactions encoder writes.
fn google(attempts: impl IntoIterator<Item = Attempt>) -> Run {
    let mut run = Run::on("interactions", []);
    let endpoint = ProviderEndpoint::new("interactions").with_api_key(Some("k".to_owned()));
    run.provider = Arc::new(Signs {
        encoder: crate::InteractionsFactory
            .create(&endpoint, MODEL)
            .expect("builds"),
        attempts: Mutex::new(attempts.into_iter().collect()),
        bodies: Mutex::default(),
    });
    run.session.provider = Arc::clone(&run.provider) as Arc<dyn Provider>;
    run.session
        .set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
    run
}

fn signature(name: &str, kind: &str) -> Option<ProviderOpaque> {
    Some(ProviderOpaque::new(
        json!({ "type": kind, "signature": name }),
    ))
}

fn thinks(block: u32, name: &str) -> super::super::super::Result<ModelDelta> {
    Ok(ModelDelta::Reasoning(
        ReasoningDelta::new(format!("thinking {name}"))
            .with_block(Some(block))
            .with_opaque(signature(name, "thought")),
    ))
}

fn runs(index: u32, name: &str) -> super::super::super::Result<ModelDelta> {
    Ok(ModelDelta::ToolCall {
        index,
        id: Some(CallId::from(format!("call_{name}"))),
        name: Some("bash".to_owned()),
        arguments: Some(r#"{"command":"echo ran","description":"Say it ran"}"#.to_owned()),
        opaque: signature(&format!("{name}-call"), "function_call"),
    })
}

fn answers(name: &str) -> Attempt {
    vec![
        thinks(0, name),
        Ok(ModelDelta::Text(TextDelta::new(name))),
        Ok(finish(FinishReason::STOP)),
    ]
}

fn uses_a_tool(name: &str) -> Attempt {
    vec![
        thinks(0, name),
        runs(1, name),
        Ok(finish(FinishReason::TOOL_CALLS)),
    ]
}

/// Each step of each request: its type, with its signature where it has one.
/// Every request the encoder really wrote for its model is also rebuilt from the
/// log.
fn sent(run: &Run) -> Vec<Vec<String>> {
    for event in run.events() {
        if let EventPayload::ModelRequest { model, .. } = &event.payload
            && model == MODEL
        {
            let seq = event.seq().expect("a committed event");
            crate::replay::replay(&run.store, &run.open.meta().id, seq).expect("rebuilds");
        }
    }
    let bodies = run.provider.bodies.lock().unwrap();
    let steps = |body: &Value| {
        let steps = body["input"].as_array().expect("steps").iter();
        steps
            .map(|step| {
                let kind = step["type"].as_str().expect("a type");
                match step["signature"].as_str() {
                    Some(signature) => format!("{kind} {signature}"),
                    None => kind.to_owned(),
                }
            })
            .collect()
    };
    bodies.iter().map(steps).collect()
}

#[tokio::test]
async fn every_thought_of_a_reply_goes_back_in_its_place_and_after_a_resume() {
    let mut run = google([
        vec![
            thinks(0, "a"),
            thinks(1, "b"),
            runs(2, "a"),
            thinks(3, "c"),
            runs(4, "c"),
            Ok(finish(FinishReason::TOOL_CALLS)),
        ],
        answers("d"),
        answers("e"),
    ]);
    run.say("one").await;
    run.resume();
    run.say("two").await;
    let sent = sent(&run);
    let looped = [
        "user_input",
        "thought a",
        "thought b",
        "function_call a-call",
        "thought c",
        "function_call c-call",
        "function_result",
        "function_result",
    ];
    assert_eq!(sent[0], ["user_input"]);
    assert_eq!(sent[1], looped);
    assert_eq!(
        sent[2],
        [&looped[..], &["thought d", "model_output", "user_input"]].concat()
    );
    let bodies = run.provider.bodies.lock().unwrap();
    let result = &bodies[1]["input"][6];
    assert!(result["result"].to_string().contains("ran"), "{result}");
}

/// Google needs the thoughts of the turn it is in the middle of, so an edit there
/// must not cost them.
#[tokio::test]
async fn a_context_drop_in_the_middle_of_a_turn_keeps_the_turns_own_thoughts() {
    let mut run = google([answers("a"), uses_a_tool("b"), answers("c")]);
    run.say("one").await;
    let emitter = run.session.emitter().clone();
    let first = run.replies()[0].clone();
    run.session.settings.hooks = vec![pointed(
        "drops",
        servo_agent_plugin_sdk::HookPoint::ToolAfter,
        move |_: &mut TestEvent<'_>| {
            let edit = ContextEdit::new(ContextOp::Drop, vec![first.clone()], None);
            emitter.commit(CommittedPayload::ContextEdit { edit });
            Ok(TestOutcome::Continue)
        },
    )];
    run.session.hooks = super::super::super::chain_for(
        &run.session.settings,
        &run.session.shell,
        run.session.emitter.clone(),
    );
    run.say("two").await;
    assert_eq!(
        sent(&run)[1..],
        [
            vec!["user_input", "thought a", "model_output", "user_input"],
            vec![
                "user_input",
                "thought b",
                "function_call b-call",
                "function_result"
            ],
        ]
    );
}

#[tokio::test]
async fn another_providers_call_goes_without_its_signature_and_returns_with_it() {
    let mut run = google([uses_a_tool("a"), answers("b"), answers("c"), answers("d")]);
    run.session.settings.provider = "work".to_owned();
    run.say("one").await;
    run.session.settings.provider = "anthropic".to_owned();
    run.say("two").await;
    run.session.settings.provider = "work".to_owned();
    run.say("three").await;
    let sent = sent(&run);
    let unsigned = [
        "user_input",
        "function_call",
        "function_result",
        "model_output",
        "user_input",
    ];
    assert_eq!(sent[2], unsigned);
    assert_eq!(
        sent[3],
        [
            "user_input",
            "thought a",
            "function_call a-call",
            "function_result",
            "thought b",
            "model_output",
            "user_input",
            "model_output",
            "user_input",
        ]
    );
}

#[tokio::test]
async fn thoughts_go_to_every_model_of_the_provider() {
    let mut run = google([uses_a_tool("a"), answers("b"), answers("c"), answers("d")]);
    run.say("one").await;
    run.session.settings.model = "another".to_owned();
    run.say("two").await;
    run.session.settings.model = MODEL.to_owned();
    run.say("three").await;
    let sent = sent(&run);
    let to_the_other = [
        "user_input",
        "thought a",
        "function_call a-call",
        "function_result",
        "thought b",
        "model_output",
        "user_input",
    ];
    assert_eq!(sent[2], to_the_other);
    assert_eq!(
        sent[3],
        [
            &to_the_other[..],
            &["thought c", "model_output", "user_input"]
        ]
        .concat()
    );
}

#[tokio::test]
async fn a_thought_that_broke_off_before_its_signature_is_left_out() {
    let cut_off = vec![
        Ok(ModelDelta::Reasoning(
            ReasoningDelta::new("hm").with_block(Some(0)),
        )),
        Err(super::super::super::Error::Other("cut".to_owned())),
    ];
    let mut run = google([cut_off, answers("b"), answers("c")]);
    run.fails("one").await;
    run.say("two").await;
    run.say("three").await;
    let sent = sent(&run);
    assert!(
        !sent[1].iter().any(|step| step.starts_with("thought")),
        "{sent:?}"
    );
    let thoughts: Vec<_> = sent[2]
        .iter()
        .filter(|step| step.starts_with("thought"))
        .collect();
    assert_eq!(thoughts, ["thought b"]);
}

#[tokio::test]
async fn a_reply_the_redaction_changed_sends_neither_its_thoughts_nor_its_signatures() {
    let mut said = uses_a_tool("a");
    said.insert(
        1,
        Ok(ModelDelta::Text(TextDelta::new(
            "the key is session-secret",
        ))),
    );
    let mut run = google([said, answers("b"), answers("c")]);
    run.session.set_redaction(test_redaction());
    run.say("one").await;
    run.say("two").await;
    let sent = sent(&run);
    assert_eq!(
        sent[1],
        [
            "user_input",
            "model_output",
            "function_call",
            "function_result"
        ]
    );
    assert_eq!(sent[2][4..], ["thought b", "model_output", "user_input"]);
    let log = serde_json::to_string(&run.events()).expect("json");
    assert!(!log.contains(r#""signature":"a"#), "{log}");
}

#[tokio::test]
async fn a_message_from_servo_does_not_cost_the_thoughts_before_it() {
    let mut run = google([answers("a"), answers("b")]);
    run.say("one").await;
    run.session
        .send_developer_as(
            servo_agent_plugin_sdk::TurnId::from("turn_wake"),
            "a job settled",
            None,
            &CancellationToken::new(),
        )
        .await
        .expect("the wake runs");
    assert_eq!(
        sent(&run)[1],
        ["user_input", "thought a", "model_output", "user_input"]
    );
}
