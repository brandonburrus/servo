use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use servo_agent_sdk::{
    ApprovalBy, ApprovalPolicy, ApprovalReport, CallId, CommandGlob, Event, EventPayload,
    FinishReason, ModelDelta, ModelRequest, PermissionAnswer, PermissionDecision, PermissionId,
    PermissionItem, PermissionMode, PermissionPattern, PermissionVerdict, PromptEnv, Provider,
    StopKind, TextDelta, TurnReason, Usage, WireRequest,
};
use tokio_util::sync::CancellationToken;

use crate::config::{CommandRule, PermissionsConfig};
use crate::permissions::Permissions;
use crate::{
    Emitter, EventSink, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
    SessionSettings, Shell, ShellSettings, Turn,
};

/// Asks for each command in turn, then says it is done.
struct Script {
    commands: Vec<String>,
    round: AtomicUsize,
}

#[async_trait]
impl Provider for Script {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, _: &ModelRequest) -> servo_agent_sdk::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _: WireRequest,
        _: CancellationToken,
    ) -> servo_agent_sdk::Result<BoxStream<'static, servo_agent_sdk::Result<ModelDelta>>> {
        let round = self.round.fetch_add(1, Ordering::SeqCst);
        let (delta, reason) = match self.commands.get(round) {
            Some(command) => (
                ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from(format!("call_{round}"))),
                    name: Some("bash".to_owned()),
                    arguments: Some(
                        serde_json::json!({"command": command, "description": "try"}).to_string(),
                    ),
                    opaque: None,
                },
                FinishReason::TOOL_CALLS,
            ),
            None => (ModelDelta::Text(TextDelta::new("done")), FinishReason::STOP),
        };
        Ok(Box::pin(futures::stream::iter(vec![
            Ok(delta),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(reason),
                usage: Usage::default(),
            }),
        ])))
    }
}

#[derive(Default, Clone)]
struct Log(Arc<Mutex<Vec<Event>>>);

impl EventSink for Log {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().expect("events").push(event);
        Ok(())
    }
}

impl Log {
    fn payloads(&self) -> Vec<EventPayload> {
        self.0
            .lock()
            .expect("events")
            .iter()
            .map(|event| event.payload.clone())
            .collect()
    }

    fn started(&self) -> Vec<String> {
        self.payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolStarted { command, .. } => Some(command),
                _ => None,
            })
            .collect()
    }

    fn refusals(&self) -> Vec<String> {
        self.payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolVetoed { plugin, reason, .. } => {
                    assert_eq!(plugin, "permissions");
                    Some(reason)
                }
                _ => None,
            })
            .collect()
    }

    fn questions(&self) -> Vec<(PermissionId, String, Vec<PermissionItem>)> {
        self.payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::PermissionRequested {
                    permission_id,
                    line,
                    items,
                    ..
                } => Some((permission_id, line, items)),
                _ => None,
            })
            .collect()
    }

    fn answers(&self) -> Vec<(PermissionDecision, ApprovalBy, Option<String>)> {
        self.payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::PermissionResolved {
                    answer, by, reason, ..
                } => Some((answer, by, reason)),
                _ => None,
            })
            .collect()
    }

    /// The question asked after the first `seen`, once there is one.
    async fn question(&self, seen: usize) -> PermissionId {
        let asked = async {
            loop {
                if let Some((id, ..)) = self.questions().into_iter().nth(seen) {
                    return id;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), asked)
            .await
            .expect("a question is asked")
    }
}

fn config(mode: PermissionMode, entries: &[(&str, PermissionVerdict)]) -> PermissionsConfig {
    PermissionsConfig {
        mode,
        commands: entries
            .iter()
            .map(|(glob, verdict)| CommandRule {
                glob: CommandGlob::parse(glob).expect("a glob"),
                verdict: *verdict,
                source: Some("config.json".to_owned()),
            })
            .collect(),
        ..PermissionsConfig::default()
    }
}

fn session(commands: &[&str], permissions: &PermissionsConfig, asks: bool, log: &Log) -> Session {
    let cwd = std::env::temp_dir();
    let settings = SessionSettings {
        session_id: "sess_1".into(),
        parent_id: None,
        depth: 0,
        cwd: cwd.display().to_string(),
        model: "test".to_owned(),
        provider: "test".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        retry: RetryPolicy::immediate(),
        blobs: None,
        providers: None,
        dispatcher: None,
        hooks: Vec::new(),
        hook_timeouts: std::collections::BTreeMap::new(),
        session_dir: None,
        reasoning: crate::config::ReasoningProfile::default(),
        reasoning_effort: None,
    };
    let mut session = Session::start(
        settings,
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
            &servo_agent_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once"),
        Arc::new(Script {
            commands: commands.iter().map(|&command| command.to_owned()).collect(),
            round: AtomicUsize::new(0),
        }),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(Path::new(&cwd)),
        ),
        Emitter::new(Arc::new(log.clone())),
    );
    session.set_approvals(ApprovalReport::new(ApprovalPolicy::Never).with_asks(asks));
    session.set_permissions(Arc::new(Permissions::new(permissions)));
    session
}

async fn run(session: &mut Session) -> Turn {
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs")
}

/// Run the turn, giving each question the next answer.
async fn answered(session: &mut Session, log: &Log, answers: Vec<PermissionAnswer>) -> Turn {
    let owner = session.approvals();
    let watching = log.clone();
    let answering = async move {
        for (seen, answer) in answers.into_iter().enumerate() {
            let id = watching.question(seen).await;
            owner
                .resolve_permission(&id, answer)
                .expect("the question is pending");
        }
    };
    let (turn, ()) = tokio::join!(run(session), answering);
    turn
}

#[tokio::test]
async fn an_ask_entry_holds_a_nested_command_until_the_owner_allows_it() {
    let log = Log::default();
    let asks = config(PermissionMode::All, &[("printf", PermissionVerdict::Ask)]);
    let mut session = session(&["cd / && printf x"], &asks, true, &log);

    let turn = answered(&mut session, &log, vec![PermissionAnswer::Once]).await;

    assert_eq!(turn.reason, TurnReason::Completed);
    assert_eq!(log.started(), ["cd / && printf x"]);
    let questions = log.questions();
    let [(_, line, items)] = questions.as_slice() else {
        panic!("one question: {questions:?}");
    };
    assert_eq!(line, "cd / && printf x");
    let [item] = items.as_slice() else {
        panic!("only the entry's command raised it: {items:?}");
    };
    assert_eq!(&line[item.start.unwrap()..item.end.unwrap()], "printf x");
    assert_eq!(
        log.answers(),
        [(PermissionDecision::Once, ApprovalBy::User, None)]
    );
    let order: Vec<&str> = log
        .payloads()
        .iter()
        .filter_map(|payload| match payload {
            EventPayload::PermissionRequested { .. } => Some("asked"),
            EventPayload::PermissionResolved { .. } => Some("answered"),
            EventPayload::ToolStarted { .. } => Some("started"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["asked", "answered", "started"]);
}

#[tokio::test]
async fn a_refusal_stops_the_whole_line_and_the_model_is_told_why() {
    let log = Log::default();
    let asks = config(PermissionMode::All, &[("printf", PermissionVerdict::Ask)]);
    let mut session = session(&["cd / && printf x"], &asks, true, &log);

    let no = PermissionAnswer::deny(Some("use echo".to_owned()));
    answered(&mut session, &log, vec![no]).await;

    assert!(log.started().is_empty(), "nothing on the line ran");
    assert_eq!(
        log.refusals(),
        ["the owner refused `printf x`: use echo. Nothing on the line ran"]
    );
}

#[tokio::test]
async fn a_deny_entry_refuses_without_a_question_in_every_mode() {
    for mode in PermissionMode::MODES {
        let log = Log::default();
        let denies = config(mode, &[("printf", PermissionVerdict::Deny)]);
        let mut session = session(&["printf x"], &denies, true, &log);

        run(&mut session).await;

        assert!(log.started().is_empty());
        assert!(log.questions().is_empty());
        assert_eq!(
            log.refusals(),
            [
                "`printf x` is refused by the entry \"printf\" in config.json. Nothing on the \
                 line ran"
            ]
        );
    }
}

#[tokio::test]
async fn with_nobody_to_ask_a_question_is_a_refusal() {
    let log = Log::default();
    let manual = config(PermissionMode::Manual, &[]);
    let mut session = session(&["printf x"], &manual, false, &log);

    let turn = run(&mut session).await;

    assert_eq!(turn.reason, TurnReason::Completed, "the model goes on");
    assert_eq!(
        log.answers(),
        [(PermissionDecision::Deny, ApprovalBy::Policy, None)]
    );
    assert_eq!(
        log.refusals(),
        [
            "`printf x` needs the owner's permission (permission mode manual), and nobody can \
             give it in this session. Nothing on the line ran"
        ]
    );
}

#[tokio::test]
async fn a_run_told_to_ends_at_the_first_question_nobody_answers() {
    let log = Log::default();
    let permissions = Permissions::new(&config(PermissionMode::Manual, &[]));
    permissions.end_run_on_ask();
    let mut session = session(&["printf x"], &PermissionsConfig::default(), false, &log);
    session.set_permissions(Arc::new(permissions));

    let turn = run(&mut session).await;

    assert_eq!(turn.reason, TurnReason::Stopped);
    let stopped = turn.stopped_by.expect("who stopped it");
    assert_eq!(stopped.plugin, "permissions");
    assert_eq!(
        stopped.kind.as_ref().map(StopKind::as_str),
        Some(StopKind::PERMISSION)
    );
}

#[tokio::test]
async fn an_interrupt_while_the_owner_is_asked_answers_no() {
    let log = Log::default();
    let manual = config(PermissionMode::Manual, &[]);
    let mut session = session(&["printf x"], &manual, true, &log);
    let owner = session.approvals();
    let cancel = CancellationToken::new();

    let interrupting = async {
        let id = log.question(0).await;
        cancel.cancel();
        id
    };
    let (turn, id) = tokio::join!(session.send("go", &cancel), interrupting);

    assert_eq!(turn.expect("the turn ends").reason, TurnReason::Interrupted);
    assert!(log.started().is_empty());
    assert_eq!(
        log.answers(),
        [(PermissionDecision::Deny, ApprovalBy::User, None)]
    );
    assert!(
        owner
            .resolve_permission(&id, PermissionAnswer::Once)
            .is_err(),
        "a late answer allows nothing"
    );
}

#[tokio::test]
async fn an_answer_for_the_session_is_recorded_and_settles_the_next_one() {
    let log = Log::default();
    let manual = config(PermissionMode::Manual, &[]);
    let mut session = session(&["printf one", "printf two"], &manual, true, &log);

    let kept = PermissionAnswer::Session(vec![PermissionPattern::command("printf")]);
    let owner = session.approvals();
    let answering = async {
        let id = log.question(0).await;
        let refused = owner.resolve_permission(&id, PermissionAnswer::Session(Vec::new()));
        assert!(refused.is_err(), "a session answer says what it covers");
        owner.resolve_permission(&id, kept).expect("pending");
    };
    let (_, ()) = tokio::join!(run(&mut session), answering);

    assert_eq!(log.started(), ["printf one", "printf two"]);
    assert_eq!(log.questions().len(), 1);
    assert!(log.payloads().iter().any(|payload| matches!(
        payload,
        EventPayload::PermissionRemembered { pattern, .. } if pattern == "printf"
    )));
}

#[tokio::test]
async fn a_session_that_sets_no_permissions_records_nothing_new() {
    let log = Log::default();
    let mut session = session(
        &["printf \"$(printf x)\""],
        &PermissionsConfig::default(),
        true,
        &log,
    );

    run(&mut session).await;

    assert_eq!(log.started().len(), 1);
    assert!(log.questions().is_empty());
    assert!(log.answers().is_empty());
}
