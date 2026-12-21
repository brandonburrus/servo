//! The MCP client handshake, shared by every transport.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use rmcp::handler::client::ClientHandler;
use rmcp::model::{
    ClientCapabilities, ClientConfig, ElicitRequestParams, ElicitResult, ElicitationAction,
    ElicitationCapability, ErrorData, FormElicitationCapability, Implementation, ProtocolVersion,
    UrlElicitationCapability,
};
use rmcp::service::{
    ClientInitializeError, ClientLifecycleMode, ClientServiceExt, NotificationContext,
    RequestContext, RoleClient, RunningService,
};
use rmcp::transport::IntoTransport;
use servo_agent_sdk::{ElicitationOutcome, ElicitationRequest, SessionHandle};

/// How long a server has to finish the handshake before the attempt fails.
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// The session an MCP connection asks for help with server questions.
///
/// A connection outlives any one command, so the handle is attached when a session
/// command runs and kept for later calls on the same connection. A connection with
/// no handle declines every elicitation rather than guessing.
#[derive(Default)]
pub(crate) struct ElicitationBridge {
    session: Mutex<Option<Weak<dyn SessionHandle>>>,
}

impl ElicitationBridge {
    /// Remember `session`, if there is one. A call with no session never erases the
    /// handle an earlier call attached.
    pub(crate) fn attach(&self, session: Option<Arc<dyn SessionHandle>>) {
        if let Some(session) = session {
            *self.session.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Arc::downgrade(&session));
        }
    }

    fn session(&self) -> Option<Arc<dyn SessionHandle>> {
        self.session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(Weak::upgrade)
    }
}

/// The client's side of one connection.
///
/// It answers the server's questions about who the client is, notes when the
/// server says its tool list changed, so the plugin fetches it again on next use,
/// and routes authorisation requests to the session's owner.
#[derive(Clone)]
pub(crate) struct Handler {
    stale: Arc<AtomicBool>,
    server: Arc<str>,
    elicitation: Arc<ElicitationBridge>,
}

impl fmt::Debug for Handler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handler")
            .field("server", &self.server)
            .field("stale", &self.stale)
            .finish_non_exhaustive()
    }
}

impl ClientHandler for Handler {
    fn get_info(&self) -> ClientConfig {
        let mut capabilities = ClientCapabilities::default();
        capabilities.elicitation = Some(
            ElicitationCapability::new()
                .with_form(FormElicitationCapability::new())
                .with_url(UrlElicitationCapability::new()),
        );
        ClientConfig::new(
            capabilities,
            Implementation::new("servo", env!("CARGO_PKG_VERSION")),
        )
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        let (mode, message, requested_schema, url) = match request {
            ElicitRequestParams::FormElicitationParams {
                message,
                requested_schema,
                ..
            } => {
                let schema = match serde_json::to_value(requested_schema) {
                    Ok(schema) => Some(schema),
                    Err(_) => return Ok(declined()),
                };
                ("form", message, schema, None)
            }
            ElicitRequestParams::UrlElicitationParams { message, url, .. } => {
                ("url", message, None, Some(url))
            }
            _ => return Ok(declined()),
        };
        let Some(session) = self.elicitation.session() else {
            return Ok(declined());
        };
        let request = ElicitationRequest {
            server: self.server.to_string(),
            request_id: context.id.to_string(),
            mode: mode.to_owned(),
            message,
            requested_schema,
            url,
        };
        let cancelled = context.ct.clone();
        let outcome = tokio::select! {
            biased;
            () = cancelled.cancelled() => {
                ElicitationOutcome::cancelled("cancel", Some("cancelled".to_owned()))
            }
            outcome = session.elicit(request) => outcome,
        };
        Ok(match outcome.action.as_str() {
            "accept" => match outcome.content {
                Some(content) => ElicitResult::new(ElicitationAction::Accept).with_content(content),
                None => ElicitResult::new(ElicitationAction::Accept),
            },
            "cancel" => ElicitResult::new(ElicitationAction::Cancel),
            _ => ElicitResult::new(ElicitationAction::Decline),
        })
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.stale.store(true, Ordering::SeqCst);
    }
}

fn declined() -> ElicitResult {
    ElicitResult::new(ElicitationAction::Decline)
}

/// A connected client.
pub(crate) type Client = RunningService<RoleClient, Handler>;

/// Why a connection did not come up.
#[derive(Debug)]
pub(crate) enum StartError {
    /// The server answered that it needs authorization.
    AuthRequired,
    /// A failure worth trying again: the server may simply not be up yet.
    Failed(String),
    /// A failure trying again will not change: a program that does not exist, a
    /// handshake that never finished.
    Permanent(String),
}

/// Run the handshake over `transport`.
///
/// The client first asks `server/discover` (protocol 2026-07-28) and, when the
/// server is older, falls back to `initialize` with 2025-11-25, which servers
/// back to 2024-11-05 accept. `stale` is set when the server reports that its
/// tools changed.
pub(crate) async fn serve<T, E, A>(
    transport: T,
    server: &str,
    stale: Arc<AtomicBool>,
    elicitation: Arc<ElicitationBridge>,
) -> Result<Client, StartError>
where
    T: IntoTransport<RoleClient, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let lifecycle = ClientLifecycleMode::Auto {
        // rmcp refuses an empty list: it is the order of revisions to ask for.
        preferred_versions: vec![ProtocolVersion::LATEST],
        legacy_version: Some(ProtocolVersion::LATEST_WITH_INITIALIZE),
    };
    let handler = Handler {
        stale,
        server: Arc::from(server),
        elicitation,
    };
    let handshake = handler.serve_with_lifecycle(transport, lifecycle);
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await {
        Ok(Ok(client)) => Ok(client),
        Ok(Err(error)) if error.is_authorization_required() => Err(StartError::AuthRequired),
        Ok(Err(error)) => Err(StartError::Failed(describe(&error))),
        Err(_) => Err(StartError::Permanent(format!(
            "the handshake took longer than {} seconds",
            HANDSHAKE_TIMEOUT.as_secs()
        ))),
    }
}

fn describe(error: &ClientInitializeError) -> String {
    let text = error.to_string();
    text.lines()
        .next()
        .unwrap_or("the handshake failed")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::eventually;
    use crate::testing::server::Fixture;
    use rmcp::ServiceExt;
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
        let stale = Arc::new(AtomicBool::new(false));

        let client = serve(
            served(),
            "fixture",
            Arc::clone(&stale),
            Arc::new(ElicitationBridge::default()),
        )
        .await
        .expect("connects");
        client.peer().list_all_tools().await.expect("lists");

        assert!(!stale.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_list_changed_notification_marks_the_tool_list_stale() {
        let stale = Arc::new(AtomicBool::new(false));
        let client = serve(
            served(),
            "fixture",
            Arc::clone(&stale),
            Arc::new(ElicitationBridge::default()),
        )
        .await
        .expect("connects");

        client
            .peer()
            .call_tool(rmcp::model::CallToolRequestParams::new("grow"))
            .await
            .expect("grows");

        eventually("the client noted the change", || async {
            stale.load(Ordering::SeqCst)
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_that_never_answers_the_handshake_fails_permanently_after_thirty_seconds() {
        let (_silent, client_io) = tokio::io::duplex(1024);
        let started = Instant::now();

        let error = serve(
            client_io,
            "fixture",
            Arc::default(),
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
    async fn a_server_that_hangs_up_during_the_handshake_fails_with_a_one_line_reason_worth_retrying()
     {
        let (server_io, client_io) = tokio::io::duplex(1024);
        drop(server_io);

        let error = serve(
            client_io,
            "fixture",
            Arc::default(),
            Arc::new(ElicitationBridge::default()),
        )
        .await
        .expect_err("there is nobody to answer");

        match error {
            StartError::Failed(detail) => {
                assert!(!detail.is_empty());
                assert!(!detail.contains('\n'), "{detail:?}");
            }
            other => panic!("expected a failure worth retrying, got {other:?}"),
        }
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
    impl SessionHandle for Answers {
        fn id(&self) -> servo_agent_sdk::SessionId {
            servo_agent_sdk::SessionId::new("answers")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(
            &self,
            _: servo_agent_sdk::ChildSpec,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::Spawned> {
            Err(servo_agent_sdk::Error::Other("no children".into()))
        }

        async fn ask(&self, _: &str) -> servo_agent_sdk::Result<String> {
            Err(servo_agent_sdk::Error::Other("no tasks".into()))
        }

        async fn send(&self, _: &str) -> servo_agent_sdk::Result<servo_agent_sdk::TurnId> {
            Err(servo_agent_sdk::Error::Other("no input".into()))
        }

        async fn subscribe(
            &self,
            _: Option<u64>,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::EventStream> {
            Err(servo_agent_sdk::Error::Other("no stream".into()))
        }

        async fn snapshot(&self) -> servo_agent_sdk::Result<servo_agent_sdk::SessionSnapshot> {
            Ok(servo_agent_sdk::SessionSnapshot::default())
        }

        async fn interrupt(&self) -> servo_agent_sdk::Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> servo_agent_sdk::Result<servo_agent_sdk::TurnOutcome> {
            Err(servo_agent_sdk::Error::Other("no turns".into()))
        }

        async fn set_model(&self, _: &str) -> servo_agent_sdk::Result<servo_agent_sdk::ModelInfo> {
            Err(servo_agent_sdk::Error::Other("one model".into()))
        }

        async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
            self.asked.lock().expect("not poisoned").push(request);
            if self.hold {
                std::future::pending::<()>().await;
            }
            self.outcome.clone()
        }
    }

    fn handler(elicitation: Arc<ElicitationBridge>) -> Handler {
        Handler {
            stale: Arc::default(),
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
            &(first as Arc<dyn SessionHandle>)
        ));
        bridge.attach(Some(second.clone()));
        assert!(Arc::ptr_eq(
            &bridge.session().expect("attached"),
            &(second as Arc<dyn SessionHandle>)
        ));
    }

    #[tokio::test]
    async fn a_dropped_session_handle_declines_later_questions() {
        let client = serve(served(), "fixture", Arc::default(), Arc::default())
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
        let client = serve(served(), "fixture", Arc::default(), Arc::default())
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
        let client = serve(served(), "fixture", Arc::default(), Arc::default())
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
        let client = serve(served(), "fixture", Arc::default(), Arc::default())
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
        let client = serve(served(), "fixture", Arc::default(), Arc::default())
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
        let client = serve(served(), "fixture", Arc::default(), Arc::default())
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
        let client = serve(served(), "fixture", Arc::default(), Arc::default())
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
}
