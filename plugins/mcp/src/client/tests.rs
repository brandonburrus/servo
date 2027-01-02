use super::*;
use crate::testing::server::Fixture;
use crate::testing::{eventually, knows_only, used_to_the_full};
use rmcp::ServiceExt;
use serde_json::json;
use servo_agent_plugin_sdk::{SessionDriver, SessionOps, SessionRef};
use tokio::time::Instant;

fn quiet_fixture() -> Fixture {
    Fixture::new(Arc::new(|| {}))
}

/// Serve the fixture on one half of a pipe and return the other half.
fn served() -> tokio::io::DuplexStream {
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        if let Ok(running) = quiet_fixture().serve(server_io).await {
            let _ = running.waiting().await;
        }
    });
    client_io
}

#[tokio::test]
async fn a_server_that_answers_gets_a_connected_client_that_can_list_its_tools() {
    let client = serve(
        served(),
        "fixture",
        Arc::default(),
        None,
        Arc::new(ElicitationBridge::default()),
    )
    .await
    .expect("connects");

    let tools = client.peer().list_all_tools().await.expect("lists");

    assert!(tools.iter().any(|tool| tool.name == "echo"));
    assert!(!client.is_closed());
}

#[tokio::test]
async fn the_tool_list_is_not_stale_until_the_server_says_it_changed() {
    let stale = Arc::<Stale>::default();

    let client = serve(
        served(),
        "fixture",
        Arc::clone(&stale),
        None,
        Arc::new(ElicitationBridge::default()),
    )
    .await
    .expect("connects");
    client.peer().list_all_tools().await.expect("lists");

    assert!(!stale.tools.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_server_of_any_protocol_version_is_used_to_the_full() {
    for version in ProtocolVersion::KNOWN_VERSIONS {
        let fixture = knows_only(version);
        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let served = fixture.serve(server_io).await.expect("serves");
            let _ = served.waiting().await;
        });
        let stale = Arc::<Stale>::default();
        let bridge = Arc::new(ElicitationBridge::default());
        let client = serve(client_io, "fixture", Arc::clone(&stale), None, bridge)
            .await
            .unwrap_or_else(|error| panic!("{version}: {error:?}"));
        used_to_the_full(&client, &stale, version).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_the_handshake_fails_permanently_after_thirty_seconds() {
    let (_silent, client_io) = tokio::io::duplex(1024);
    let started = Instant::now();

    let error = serve(
        client_io,
        "fixture",
        Arc::default(),
        None,
        Arc::new(ElicitationBridge::default()),
    )
    .await
    .expect_err("the handshake times out");

    assert!(
        matches!(&error, StartError::Permanent(detail)
                if detail == "the handshake took longer than 30 seconds"),
        "{error:?}"
    );
    assert_eq!(started.elapsed(), HANDSHAKE_TIMEOUT);
}

#[tokio::test]
async fn a_server_that_hangs_up_during_the_handshake_fails_with_a_one_line_reason_worth_retrying() {
    let (server_io, client_io) = tokio::io::duplex(1024);
    drop(server_io);

    let error = serve(
        client_io,
        "fixture",
        Arc::default(),
        None,
        Arc::new(ElicitationBridge::default()),
    )
    .await
    .expect_err("there is nobody to answer");

    match error {
        StartError::Ended(detail) => {
            assert!(!detail.is_empty());
            assert!(!detail.contains('\n'), "{detail:?}");
        }
        other => panic!("expected a failure worth retrying, got {other:?}"),
    }
}

#[allow(deprecated)]
#[test]
fn the_roots_capability_and_answer_are_present_only_when_the_host_has_a_project_root() {
    let with_root = Handler {
        stale: Arc::<Stale>::default(),
        project_root: Some("/repo/project".into()),
        server: Arc::from("fixture"),
        elicitation: Arc::new(ElicitationBridge::default()),
    };
    assert!(with_root.get_info().capabilities.roots.is_some());
    let asked = roots(with_root.project_root.as_deref()).roots;
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].uri, "file:///repo/project");

    let without_root = Handler {
        stale: Arc::<Stale>::default(),
        project_root: None,
        server: Arc::from("fixture"),
        elicitation: Arc::new(ElicitationBridge::default()),
    };
    assert!(without_root.get_info().capabilities.roots.is_none());
    assert!(roots(without_root.project_root.as_deref()).roots.is_empty());
}

struct Answers {
    asked: Mutex<Vec<ElicitationRequest>>,
    outcome: ElicitationOutcome,
    hold: bool,
}

impl Answers {
    fn new(outcome: ElicitationOutcome) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::new(Vec::new()),
            outcome,
            hold: false,
        })
    }

    fn holding(outcome: ElicitationOutcome) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::new(Vec::new()),
            outcome,
            hold: true,
        })
    }

    fn asked(&self) -> Vec<ElicitationRequest> {
        self.asked.lock().expect("not poisoned").clone()
    }
}

#[async_trait::async_trait]
impl SessionRef for Answers {
    fn id(&self) -> servo_agent_plugin_sdk::SessionId {
        servo_agent_plugin_sdk::SessionId::new("answers")
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait::async_trait]
impl SessionOps for Answers {
    async fn spawn(
        &self,
        _: servo_agent_plugin_sdk::ChildSpec,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::Spawned> {
        Err(servo_agent_plugin_sdk::Error::Other("no children".into()))
    }

    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        self.asked.lock().expect("not poisoned").push(request);
        if self.hold {
            std::future::pending::<()>().await;
        }
        self.outcome.clone()
    }
}

#[async_trait::async_trait]
impl SessionDriver for Answers {
    async fn ask(&self, _: &str) -> servo_agent_plugin_sdk::Result<String> {
        Err(servo_agent_plugin_sdk::Error::Other("no tasks".into()))
    }

    async fn send(
        &self,
        _: servo_agent_plugin_sdk::Input,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::TurnId> {
        Err(servo_agent_plugin_sdk::Error::Other("no input".into()))
    }

    async fn subscribe(
        &self,
        _: Option<u64>,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::EventStream> {
        Err(servo_agent_plugin_sdk::Error::Other("no stream".into()))
    }

    async fn snapshot(
        &self,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionSnapshot> {
        Ok(servo_agent_plugin_sdk::SessionSnapshot::default())
    }

    async fn interrupt(&self) -> servo_agent_plugin_sdk::Result<()> {
        Ok(())
    }

    async fn wait_idle(
        &self,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::TurnOutcome> {
        Err(servo_agent_plugin_sdk::Error::Other("no turns".into()))
    }

    async fn set_model(
        &self,
        _: &str,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelInfo> {
        Err(servo_agent_plugin_sdk::Error::Other("one model".into()))
    }
}

fn handler(elicitation: Arc<ElicitationBridge>) -> Handler {
    Handler {
        stale: Arc::default(),
        project_root: None,
        server: Arc::from("fixture"),
        elicitation,
    }
}

fn form_params() -> ElicitRequestParams {
    ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: "Please answer".to_owned(),
        requested_schema: rmcp::model::ElicitationSchema::new(std::collections::BTreeMap::new()),
    }
}

fn request_context(client: &Client) -> RequestContext<RoleClient> {
    RequestContext::new(rmcp::model::RequestId::Number(1), client.peer().clone())
}

#[tokio::test]
async fn the_client_advertises_form_and_url_elicitation() {
    let info = handler(Arc::default()).get_info();

    let capability = info
        .capabilities
        .elicitation
        .expect("elicitation advertised");
    assert!(capability.supports_form());
    assert!(capability.supports_url());
}

#[test]
fn a_call_without_a_session_keeps_the_one_already_attached() {
    let bridge = ElicitationBridge::default();
    let first = Answers::new(ElicitationOutcome::accepted("user", None));
    let second = Answers::new(ElicitationOutcome::declined("user", None));

    bridge.attach(None);
    assert!(bridge.session().is_none());
    bridge.attach(Some(first.clone()));
    bridge.attach(None);
    assert!(Arc::ptr_eq(
        &bridge.session().expect("attached"),
        &(first as Arc<dyn SessionOps>)
    ));
    bridge.attach(Some(second.clone()));
    assert!(Arc::ptr_eq(
        &bridge.session().expect("attached"),
        &(second as Arc<dyn SessionOps>)
    ));
}

#[tokio::test]
async fn a_dropped_session_handle_declines_later_questions() {
    let client = serve(served(), "fixture", Arc::default(), None, Arc::default())
        .await
        .expect("connects");
    let session = Answers::new(ElicitationOutcome::accepted("user", None));
    let bridge = Arc::new(ElicitationBridge::default());
    bridge.attach(Some(session.clone()));
    assert!(bridge.session().is_some());

    drop(session);
    assert!(bridge.session().is_none());
    let result = handler(bridge)
        .create_elicitation(form_params(), request_context(&client))
        .await
        .expect("answers");
    assert_eq!(result.action, ElicitationAction::Decline);
}

#[tokio::test]
async fn a_form_question_is_answered_with_typed_content() {
    let client = serve(served(), "fixture", Arc::default(), None, Arc::default())
        .await
        .expect("connects");
    let session = Answers::new(ElicitationOutcome::accepted(
        "user",
        Some(serde_json::json!({ "name": "Ada" })),
    ));
    let bridge = Arc::new(ElicitationBridge::default());
    bridge.attach(Some(session.clone()));

    let result = handler(bridge)
        .create_elicitation(form_params(), request_context(&client))
        .await
        .expect("answers");

    assert_eq!(result.action, ElicitationAction::Accept);
    assert_eq!(result.content, Some(serde_json::json!({ "name": "Ada" })));
    let asked = session.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].server, "fixture");
    assert_eq!(asked[0].mode, "form");
    assert_eq!(asked[0].message, "Please answer");
    assert!(asked[0].requested_schema.is_some());
    assert_eq!(asked[0].url, None);
}

#[tokio::test]
async fn a_url_question_is_passed_through_without_a_schema() {
    let client = serve(served(), "fixture", Arc::default(), None, Arc::default())
        .await
        .expect("connects");
    let session = Answers::new(ElicitationOutcome::accepted("user", None));
    let bridge = Arc::new(ElicitationBridge::default());
    bridge.attach(Some(session.clone()));

    let result = handler(bridge)
        .create_elicitation(
            ElicitRequestParams::UrlElicitationParams {
                meta: None,
                message: "Sign in".to_owned(),
                url: "https://example.com/login".to_owned(),
                elicitation_id: String::new(),
            },
            request_context(&client),
        )
        .await
        .expect("answers");

    assert_eq!(result.action, ElicitationAction::Accept);
    assert_eq!(result.content, None);
    let asked = session.asked();
    assert_eq!(asked[0].mode, "url");
    assert_eq!(asked[0].url.as_deref(), Some("https://example.com/login"));
    assert_eq!(asked[0].requested_schema, None);
}

#[tokio::test]
async fn a_question_with_no_session_or_an_unknown_action_is_declined() {
    let client = serve(served(), "fixture", Arc::default(), None, Arc::default())
        .await
        .expect("connects");

    let result = handler(Arc::default())
        .create_elicitation(form_params(), request_context(&client))
        .await
        .expect("answers");
    assert_eq!(result.action, ElicitationAction::Decline);

    let mut weird = ElicitationOutcome::accepted("user", Some(serde_json::json!({})));
    weird.action = "surprise".to_owned();
    let session = Answers::new(weird);
    let bridge = Arc::new(ElicitationBridge::default());
    bridge.attach(Some(session.clone()));
    let result = handler(bridge)
        .create_elicitation(form_params(), request_context(&client))
        .await
        .expect("answers");
    assert_eq!(result.action, ElicitationAction::Decline);
    assert_eq!(result.content, None);
}

#[tokio::test]
async fn a_decline_and_a_cancel_reach_the_server_as_they_are() {
    let client = serve(served(), "fixture", Arc::default(), None, Arc::default())
        .await
        .expect("connects");

    for (outcome, expected) in [
        (
            ElicitationOutcome::declined("user", None),
            ElicitationAction::Decline,
        ),
        (
            ElicitationOutcome::cancelled("cancel", Some("cancelled".into())),
            ElicitationAction::Cancel,
        ),
    ] {
        let session = Answers::new(outcome);
        let bridge = Arc::new(ElicitationBridge::default());
        bridge.attach(Some(session.clone()));
        let result = handler(bridge)
            .create_elicitation(form_params(), request_context(&client))
            .await
            .expect("answers");
        assert_eq!(result.action, expected);
        assert_eq!(result.content, None);
    }
}

#[tokio::test]
async fn a_cancelled_request_token_cancels_without_asking_the_owner() {
    let client = serve(served(), "fixture", Arc::default(), None, Arc::default())
        .await
        .expect("connects");
    let session = Answers::holding(ElicitationOutcome::accepted("user", None));
    let bridge = Arc::new(ElicitationBridge::default());
    bridge.attach(Some(session.clone()));
    let context = request_context(&client);
    context.ct.cancel();

    let result = handler(bridge)
        .create_elicitation(form_params(), context)
        .await
        .expect("answers");

    assert_eq!(result.action, ElicitationAction::Cancel);
    assert!(session.asked().is_empty());
}

#[tokio::test]
async fn a_request_cancelled_while_asking_the_owner_cancels() {
    let client = serve(served(), "fixture", Arc::default(), None, Arc::default())
        .await
        .expect("connects");
    let session = Answers::holding(ElicitationOutcome::accepted("user", None));
    let bridge = Arc::new(ElicitationBridge::default());
    bridge.attach(Some(session.clone()));
    let handler = handler(bridge);
    let context = request_context(&client);
    let token = context.ct.clone();
    let task = tokio::spawn(async move {
        handler
            .create_elicitation(form_params(), context)
            .await
            .expect("answers")
    });
    eventually("the owner is asked", || async {
        !session.asked().is_empty()
    })
    .await;

    token.cancel();
    let result = task.await.expect("task");

    assert_eq!(result.action, ElicitationAction::Cancel);
    assert_eq!(session.asked().len(), 1);
}

#[test]
fn only_the_exact_closed_stream_signal_is_recognized() {
    let closed = ErrorData::new(
        ErrorCode::INTERNAL_ERROR,
        STREAM_CLOSED,
        Some(json!({ "io.modelcontextprotocol/transportClosed": 7_u64 })),
    );
    assert!(is_stream_closed(&closed));
    for data in [
        ErrorData::internal_error(STREAM_CLOSED, None),
        ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            STREAM_CLOSED,
            Some(json!({ "io.modelcontextprotocol/transportClosed": true })),
        ),
        ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            "another error",
            Some(json!({ "io.modelcontextprotocol/transportClosed": 7_u64 })),
        ),
        ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            STREAM_CLOSED,
            Some(json!({ "io.modelcontextprotocol/transportClosed": 7_u64 })),
        ),
    ] {
        assert!(!is_stream_closed(&data), "{data:?}");
    }
}
