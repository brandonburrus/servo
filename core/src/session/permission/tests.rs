use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalPolicy, ApprovalReport, CallId, CommandGlob, Event, EventPayload,
    FinishReason, ModelDelta, ModelRequest, OnAsk, PermissionAnswer, PermissionDecision,
    PermissionId, PermissionItem, PermissionMode, PermissionPattern, PermissionVerdict, PromptEnv,
    Provider, RunTerms, StopKind, TextDelta, TurnReason, Usage, WireRequest,
};
use servo_agent_plugin_sdk::{
    ApprovalDecision, Capabilities, Denial, ExecChild, Executor, ExecutorInfo, ExitStatus,
    FileAccess, FileRule, Grant, PathGlob, PermissionAccess, Signal, SpawnSpec,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::attention::tests::Heard;
use crate::config::{CommandRule, GuardedFile, PermissionsConfig};
use crate::permissions::Permissions;
use crate::{
    Emitter, EventSink, HeldRun, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
    SessionSettings, Shell, ShellSettings, Turn,
};

/// Asks for each command in turn, or for a call written out as its arguments, then
/// says it is done. An empty one ends the turn.
struct Script {
    commands: Vec<String>,
    round: AtomicUsize,
}

#[async_trait]
impl Provider for Script {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, _: &ModelRequest) -> servo_agent_plugin_sdk::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _: WireRequest,
        _: CancellationToken,
    ) -> servo_agent_plugin_sdk::Result<
        BoxStream<'static, servo_agent_plugin_sdk::Result<ModelDelta>>,
    > {
        let round = self.round.fetch_add(1, Ordering::SeqCst);
        let command = self
            .commands
            .get(round)
            .filter(|command| !command.is_empty());
        let (delta, reason) = match command {
            Some(command) => (
                ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from(format!("call_{round}"))),
                    name: Some("bash".to_owned()),
                    arguments: Some(if command.starts_with('{') {
                        command.clone()
                    } else {
                        serde_json::json!({"command": command, "description": "try"}).to_string()
                    }),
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
pub(in crate::session) struct Log(Arc<Mutex<Vec<Event>>>);

impl EventSink for Log {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().expect("events").push(event);
        Ok(())
    }
}

impl Log {
    pub(in crate::session) fn payloads(&self) -> Vec<EventPayload> {
        self.0
            .lock()
            .expect("events")
            .iter()
            .map(|event| event.payload.clone())
            .collect()
    }

    pub(in crate::session) fn started(&self) -> Vec<String> {
        self.payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolStarted { command, .. } => Some(command),
                _ => None,
            })
            .collect()
    }

    pub(in crate::session) fn refusals(&self) -> Vec<String> {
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

    pub(in crate::session) fn questions(&self) -> Vec<(PermissionId, String, Vec<PermissionItem>)> {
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

    pub(in crate::session) fn answers(
        &self,
    ) -> Vec<(PermissionDecision, ApprovalBy, Option<String>)> {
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
    pub(in crate::session) async fn question(&self, seen: usize) -> PermissionId {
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

pub(in crate::session) fn config(
    mode: PermissionMode,
    entries: &[(&str, PermissionVerdict)],
) -> PermissionsConfig {
    PermissionsConfig {
        mode,
        commands: entries
            .iter()
            .map(|(glob, verdict)| CommandRule {
                glob: CommandGlob::parse(glob).expect("a glob"),
                verdict: *verdict,
                source: Some("config.json".to_owned()),
                from_project: false,
            })
            .collect(),
        ..PermissionsConfig::default()
    }
}

pub(in crate::session) fn session(
    commands: &[&str],
    permissions: &PermissionsConfig,
    asks: bool,
    log: &Log,
) -> Session {
    session_over(
        Arc::new(LocalExecutor::new()),
        commands,
        permissions,
        ApprovalReport::new(ApprovalPolicy::Never).with_asks(asks),
        log,
    )
}

pub(in crate::session) fn session_over(
    executor: Arc<dyn Executor>,
    commands: &[&str],
    permissions: &PermissionsConfig,
    approvals: ApprovalReport,
    log: &Log,
) -> Session {
    session_on(
        executor,
        commands,
        permissions,
        approvals,
        Arc::new(log.clone()),
    )
}

fn session_on(
    executor: Arc<dyn Executor>,
    commands: &[&str],
    permissions: &PermissionsConfig,
    approvals: ApprovalReport,
    sink: Arc<dyn EventSink>,
) -> Session {
    let cwd = std::env::temp_dir();
    let settings = SessionSettings {
        session_id: "sess_1".into(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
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
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once"),
        Arc::new(Script {
            commands: commands.iter().map(|&command| command.to_owned()).collect(),
            round: AtomicUsize::new(0),
        }),
        Shell::new(executor, ShellSettings::new(Path::new(&cwd))),
        Emitter::new(sink),
    );
    session.set_approvals(approvals);
    session.set_permissions(Arc::new(Permissions::new(permissions)));
    session
}

pub(in crate::session) async fn run(session: &mut Session) -> Turn {
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs")
}

/// Run the turn, giving each question the next answer.
pub(in crate::session) async fn answered(
    session: &mut Session,
    log: &Log,
    answers: Vec<PermissionAnswer>,
) -> Turn {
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
    assert_eq!(log.refusals(), ["the user refused `printf x`: use echo"]);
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
            ["`printf x` is refused by the entry \"printf\" in config.json"]
        );
    }
}

#[tokio::test]
async fn with_nobody_to_ask_a_question_is_a_refusal() {
    let log = Log::default();
    let manual = config(PermissionMode::Manual, &[]);
    let mut session = session(&["sleep 0"], &manual, false, &log);

    let turn = run(&mut session).await;

    assert_eq!(turn.reason, TurnReason::Completed, "the model goes on");
    assert_eq!(
        log.answers(),
        [(PermissionDecision::Deny, ApprovalBy::Policy, None)]
    );
    assert_eq!(
        log.refusals(),
        [
            "`sleep 0` needs the user's permission (permission mode manual), and nobody can \
             give it in this session"
        ]
    );
}

#[tokio::test]
async fn a_run_told_to_ends_at_the_first_question_nobody_answers() {
    let log = Log::default();
    let permissions = Permissions::new(&config(PermissionMode::Manual, &[]));
    permissions.end_run_on_ask();
    let mut session = session(&["sleep 0"], &PermissionsConfig::default(), false, &log);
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

/// The owner of the session can be asked as soon as the run is over.
#[tokio::test]
async fn a_run_that_waits_for_nobody_asks_nobody_until_it_is_over() {
    for (on_ask, ends) in [
        (Some(OnAsk::Refuse), TurnReason::Completed),
        (Some(OnAsk::Fail), TurnReason::Stopped),
    ] {
        let log = Log::default();
        let manual = config(PermissionMode::Manual, &[]);
        let mut session = session(&["sleep 0", "sleep 0"], &manual, true, &log);
        let terms = RunTerms::default().with_on_ask(on_ask);
        session.hold_to(HeldRun::new(terms)).expect("held");

        let turn = run(&mut session).await;
        assert_eq!(turn.reason, ends, "{on_ask:?}");
        let refused = (PermissionDecision::Deny, ApprovalBy::Policy, None);
        assert_eq!(log.answers().first(), Some(&refused));

        let failed = session.run_turn_over(turn.reason, turn.stopped_by.as_ref(), false);
        assert_eq!(failed, on_ask == Some(OnAsk::Fail), "{on_ask:?}");
        session.run_is_quiet();
        assert!(!session.permissions().ends_run());
        assert!(session.permissions().unanswered().is_none());
        assert!(session.approvals().asks_now());
    }
}

/// Commands get the network back once the session is the owner's again.
#[tokio::test]
async fn a_run_that_is_offline_is_so_until_it_is_over() {
    let log = Log::default();
    let all = config(PermissionMode::All, &[]);
    let mut session = session(&["sleep 0"], &all, true, &log);
    let offline = Arc::clone(&session.place().offline);
    assert!(!offline.load(Ordering::SeqCst));
    session
        .hold_to(HeldRun::new(RunTerms::default().with_offline(true)))
        .expect("held");
    assert!(offline.load(Ordering::SeqCst));

    let turn = run(&mut session).await;
    // The run is over at once when it failed, and an agent of it can still be at work.
    assert!(session.run_turn_over(turn.reason, turn.stopped_by.as_ref(), true));
    assert!(offline.load(Ordering::SeqCst) && session.run_limits_stay());
    session.run_is_quiet();
    assert!(!offline.load(Ordering::SeqCst));
}

#[tokio::test]
async fn an_interrupt_while_the_owner_is_asked_answers_no() {
    let log = Log::default();
    let manual = config(PermissionMode::Manual, &[]);
    let mut session = session(&["sleep 0"], &manual, true, &log);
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

/// Whoever answered was told that it counts, so the record cannot say otherwise.
#[tokio::test]
async fn an_answer_that_came_before_the_interrupt_stands_and_nothing_runs() {
    let kept = || PermissionAnswer::Session(vec![PermissionPattern::command("sleep")]);
    for (answer, recorded, remembered) in [
        (PermissionAnswer::Once, PermissionDecision::Once, 0),
        (kept(), PermissionDecision::Session, 1),
        (PermissionAnswer::deny(None), PermissionDecision::Deny, 0),
    ] {
        let log = Log::default();
        let manual = config(PermissionMode::Manual, &[]);
        let mut session = session(&["sleep 0"], &manual, true, &log);
        let owner = session.approvals();
        let permissions = session.permissions();
        let cancel = CancellationToken::new();

        let answering = async {
            let id = log.question(0).await;
            owner.resolve_permission(&id, answer).expect("pending");
            cancel.cancel();
        };
        let (turn, ()) = tokio::join!(session.send("go", &cancel), answering);

        assert_eq!(turn.expect("the turn ends").reason, TurnReason::Interrupted);
        assert!(log.started().is_empty(), "{recorded:?}");
        assert_eq!(log.answers(), [(recorded, ApprovalBy::User, None)]);
        assert_eq!(permissions.report(false).answers.len(), remembered);
    }
}

/// What becomes of the entries behind an "always" that has the question.
enum Entries {
    Written,
    /// Whoever wrote them gave up, or fell over.
    Dropped,
    /// Another process holds the config.
    Held,
}

impl Entries {
    /// Say so to whoever waits, and give back what keeps them waiting.
    fn come(self, there: oneshot::Sender<()>) -> Option<oneshot::Sender<()>> {
        match self {
            Self::Written => {
                there.send(()).expect("it is waited for");
                None
            }
            Self::Dropped => None,
            Self::Held => Some(there),
        }
    }
}

/// Only what is in the config is recorded as "always", and a write that takes its time
/// cannot hold up an interrupt.
#[tokio::test(start_paused = true)]
async fn always_is_recorded_once_its_entries_are_there_and_for_the_session_otherwise() {
    use PermissionDecision::{Always, Session};
    for (entries, interrupted, recorded, runs) in [
        (Entries::Written, false, Always, 1),
        (Entries::Written, true, Always, 0),
        (Entries::Dropped, false, Session, 1),
        (Entries::Dropped, true, Session, 0),
        (Entries::Held, true, Session, 0),
    ] {
        let log = Log::default();
        let manual = config(PermissionMode::Manual, &[]);
        let mut session = session(&["sleep 0"], &manual, true, &log);
        let owner = session.approvals();
        let permissions = session.permissions();
        let cancel = CancellationToken::new();

        let answering = async {
            let id = log.question(0).await;
            let (written, there) = oneshot::channel();
            let globs = vec![PermissionPattern::command("sleep")];
            owner
                .resolve_permission_always(&id, globs, there)
                .expect("pending");
            let late = owner.resolve_permission(&id, PermissionAnswer::deny(None));
            assert!(late.is_err(), "the question has its answer");
            if interrupted {
                cancel.cancel();
            }
            // The turn has looked by now, and waits.
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(log.answers().is_empty(), "nothing is recorded yet");
            entries.come(written)
        };
        let (turn, _held) = tokio::join!(session.send("go", &cancel), answering);

        let reason = turn.expect("the turn ends").reason;
        assert_eq!(reason == TurnReason::Interrupted, interrupted);
        assert_eq!(log.started().len(), runs, "{recorded:?}");
        assert_eq!(log.answers(), [(recorded, ApprovalBy::User, None)]);
        let remembered = permissions.report(false).answers.len();
        assert_eq!(remembered, usize::from(recorded == Session));
    }
}

#[tokio::test]
async fn an_answer_for_the_session_is_recorded_and_settles_the_next_one() {
    let log = Log::default();
    let manual = config(PermissionMode::Manual, &[]);
    let mut session = session(&["sleep 0", "sleep 0.01"], &manual, true, &log);

    let kept = PermissionAnswer::Session(vec![PermissionPattern::command("sleep")]);
    let owner = session.approvals();
    let answering = async {
        let id = log.question(0).await;
        let refused = owner.resolve_permission(&id, PermissionAnswer::Session(Vec::new()));
        assert!(refused.is_err(), "a session answer says what it covers");
        owner.resolve_permission(&id, kept).expect("pending");
    };
    let (_, ()) = tokio::join!(run(&mut session), answering);

    assert_eq!(log.started(), ["sleep 0", "sleep 0.01"]);
    assert_eq!(log.questions().len(), 1);
    assert!(log.payloads().iter().any(|payload| matches!(
        payload,
        EventPayload::PermissionRemembered { pattern, .. } if pattern == "sleep"
    )));
}

/// A log with no room left for an answer.
#[derive(Clone, Default)]
struct Full(Log);

impl EventSink for Full {
    fn write(&self, event: Event) -> std::io::Result<()> {
        if matches!(event.payload, EventPayload::PermissionResolved { .. }) {
            return Err(std::io::Error::other("no space left"));
        }
        self.0.write(event)
    }
}

/// An answer the log could not take is no answer: nothing it allows may run.
#[tokio::test]
async fn nothing_runs_on_an_answer_the_log_does_not_hold() {
    let log = Log::default();
    let asks = config(PermissionMode::All, &[("printf", PermissionVerdict::Ask)]);
    let mut session = session_on(
        Arc::new(LocalExecutor::new()),
        &["printf x"],
        &asks,
        asking(),
        Arc::new(Full(log.clone())),
    );

    let owner = session.approvals();
    let watching = log.clone();
    let answering = async move {
        let id = watching.question(0).await;
        owner
            .resolve_permission(&id, PermissionAnswer::Once)
            .expect("the question is pending");
    };
    let cancel = CancellationToken::new();
    let (turn, ()) = tokio::join!(session.send("go", &cancel), answering);

    assert!(turn.is_err() || session.log_failure().is_some());
    assert!(log.started().is_empty(), "{:?}", log.started());
}

/// What is shown and stored for a question has every secret taken out, also one
/// that spans words, which would look like nothing special one at a time.
#[tokio::test]
async fn a_question_holds_no_secret_in_any_of_its_parts() {
    let log = Log::default();
    let entry = "curl -u me hunter2*";
    let asks = config(PermissionMode::All, &[(entry, PermissionVerdict::Ask)]);
    let line = "curl -u me hunter2 https://example.test/me%20hunter2";
    let mut session = session(&[line], &asks, true, &log);
    session.set_redaction(
        crate::session::tests::test_redaction().with_seeds(["me hunter2", "me%20hunter2"]),
    );

    answered(&mut session, &log, vec![PermissionAnswer::Once]).await;

    let written = serde_json::to_string(
        &log.payloads()
            .into_iter()
            .filter(|payload| matches!(payload, EventPayload::PermissionRequested { .. }))
            .collect::<Vec<_>>(),
    )
    .expect("json");
    assert!(!written.contains("hunter2"), "{written}");
    let (_, _, items) = &log.questions()[0];
    assert_eq!(items[0].words[0].as_deref(), Some("curl"));
    assert_eq!(items[0].suggested.as_deref(), Some("curl"));
    assert_eq!(log.started().len(), 1, "it still runs as it was written");
}

/// `git` runs without a question in `manual` only with the settings that keep it
/// from starting a program the project names.
#[cfg(unix)]
#[tokio::test]
async fn a_read_only_git_command_runs_with_its_settings() {
    let temp = tempfile::tempdir().expect("a directory");
    let repo = temp.path().canonicalize().expect("canonical");
    let init = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&repo)
        .status()
        .expect("git runs");
    assert!(init.success());
    let line = format!("cd '{}' && git status --short", repo.display());
    let log = Log::default();
    let guard = Guard::refusing(&[]);
    let manual = config(PermissionMode::Manual, &[]);
    let mut session = session_over(
        Arc::new(guard.clone()),
        &[&line, "cat /dev/null"],
        &manual,
        ApprovalReport::new(ApprovalPolicy::Never),
        &log,
    );

    run(&mut session).await;

    assert!(log.questions().is_empty(), "{:?}", log.refusals());
    let hardened = |env: &[(String, String)]| env.iter().any(|(key, _)| key == "GIT_CONFIG_COUNT");
    let envs = guard.envs.lock().expect("envs");
    assert_eq!(envs.len(), 2);
    assert!(hardened(&envs[0]) && !hardened(&envs[1]), "{envs:?}");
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

/// What one spawn was let past.
type Spawned = (FileAccess, Option<Grant>);
type Env = Vec<(String, String)>;

/// Refuses to touch what it was given to guard, until a spawn is let past it.
#[derive(Clone)]
struct Guard {
    refuses: Vec<Denial>,
    offer: Option<Capabilities>,
    spawned: Arc<Mutex<Vec<Spawned>>>,
    envs: Arc<Mutex<Vec<Env>>>,
}

impl Guard {
    fn refusing(targets: &[&str]) -> Self {
        Self {
            refuses: targets
                .iter()
                .map(|target| Denial::new("file-write-create", *target))
                .collect(),
            offer: None,
            spawned: Arc::default(),
            envs: Arc::default(),
        }
    }

    fn approved(&self) -> Vec<Vec<String>> {
        self.spawned
            .lock()
            .expect("spawned")
            .iter()
            .map(|(files, _)| match files {
                FileAccess::Enforced { approved, .. } => approved
                    .iter()
                    .map(|rule| rule.pattern.as_str().to_owned())
                    .collect(),
                _ => vec!["everything".to_owned()],
            })
            .collect()
    }
}

struct GuardedChild {
    inner: Box<dyn ExecChild>,
    denials: Vec<Denial>,
}

impl Executor for Guard {
    fn id(&self) -> &str {
        "guard"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "guard")
    }

    fn spawn(&self, spec: SpawnSpec) -> servo_agent_plugin_sdk::Result<Box<dyn ExecChild>> {
        let approved: Vec<String> = match &spec.files {
            FileAccess::Enforced { approved, .. } => approved
                .iter()
                .map(|rule| rule.pattern.as_str().to_owned())
                .collect(),
            _ => self
                .refuses
                .iter()
                .map(|denial| denial.target.clone())
                .collect(),
        };
        let granted = spec.grant.is_some();
        self.spawned
            .lock()
            .expect("spawned")
            .push((spec.files.clone(), spec.grant.clone()));
        self.envs.lock().expect("envs").push(spec.env.clone());
        let denials = self
            .refuses
            .iter()
            .filter(|denial| !granted && !approved.contains(&denial.target))
            .cloned()
            .collect();
        Ok(Box::new(GuardedChild {
            inner: LocalExecutor::new().spawn(spec)?,
            denials,
        }))
    }

    fn grant_for(&self, _: &[Denial]) -> Option<Capabilities> {
        self.offer.clone()
    }
}

#[async_trait]
impl ExecChild for GuardedChild {
    fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
        self.inner.stdin()
    }

    fn output(&mut self) -> Box<dyn tokio::io::AsyncRead + Send + Unpin> {
        self.inner.output()
    }

    fn signal_group(&self, sig: Signal) -> servo_agent_plugin_sdk::Result<()> {
        self.inner.signal_group(sig)
    }

    async fn wait(&mut self) -> servo_agent_plugin_sdk::Result<ExitStatus> {
        self.inner.wait().await
    }

    async fn denials(&mut self) -> Vec<Denial> {
        self.denials.clone()
    }
}

fn guarding(entries: &[(&str, PermissionVerdict)]) -> PermissionsConfig {
    PermissionsConfig {
        files: entries
            .iter()
            .map(|(glob, verdict)| GuardedFile {
                rule: FileRule::new(
                    PathGlob::parse(glob).expect("a glob"),
                    PermissionAccess::Write,
                    *verdict,
                ),
                source: Some("config.json".to_owned()),
            })
            .collect(),
        ..PermissionsConfig::default()
    }
}

fn asking() -> ApprovalReport {
    ApprovalReport::new(ApprovalPolicy::Never).with_asks(true)
}

impl Log {
    fn results(&self) -> Vec<(Option<i32>, String)> {
        self.payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolFinished { outcome, .. } => {
                    Some((outcome.exit_code, outcome.output_inline))
                }
                _ => None,
            })
            .collect()
    }

    fn reruns(&self) -> usize {
        self.payloads()
            .iter()
            .filter(|payload| {
                matches!(
                    payload,
                    EventPayload::PermissionRequested { rerun: true, .. }
                )
            })
            .count()
    }

    fn approvals(&self) -> usize {
        self.payloads()
            .iter()
            .filter(|payload| matches!(payload, EventPayload::ApprovalRequested { .. }))
            .count()
    }
}

/// `rm x || true` hides the refusal it ran into, so the owner is asked about a
/// guarded file whether or not the command failed.
#[tokio::test]
async fn a_guarded_file_a_script_ran_into_is_asked_about_after_a_success() {
    for command in ["echo ran", "echo ran; exit 1"] {
        let log = Log::default();
        let guard = Guard::refusing(&["/guarded/a"]);
        let asks = guarding(&[("/guarded/**", PermissionVerdict::Ask)]);
        let mut session = session_over(Arc::new(guard.clone()), &[command], &asks, asking(), &log);

        answered(&mut session, &log, vec![PermissionAnswer::Once]).await;

        assert_eq!(log.reruns(), 1, "{command}");
        assert_eq!(guard.approved(), [vec![], vec!["/guarded/a".to_owned()]]);
        let results = log.results();
        assert_eq!(results.len(), 1, "the call keeps one result");
        assert!(
            results[0].1.contains("The user allowed it")
                && results[0].1.contains("running the whole command again"),
            "{results:?}"
        );
        assert_eq!(log.approvals(), 0, "it is not the sandbox's question");
    }
}

/// The sandbox is told what the owner allowed before the command ran, so it does
/// not stop the command there and ask a second time.
#[tokio::test]
async fn a_file_allowed_before_the_run_is_let_past_by_the_sandbox() {
    let log = Log::default();
    let guard = Guard::refusing(&["/guarded/a"]);
    let asks = guarding(&[("/guarded/**", PermissionVerdict::Ask)]);
    let mut session = session_over(
        Arc::new(guard.clone()),
        &["echo x > /guarded/a"],
        &asks,
        asking(),
        &log,
    );

    answered(&mut session, &log, vec![PermissionAnswer::Once]).await;

    assert_eq!(log.questions().len(), 1);
    assert_eq!(guard.approved(), [vec!["/guarded/a".to_owned()]]);
}

/// A path in a line starts from the folder the call names.
#[tokio::test]
async fn a_calls_own_folder_is_where_its_paths_start() {
    let temp = tempfile::tempdir().expect("a directory");
    let root = temp.path().canonicalize().expect("canonical");
    let kept = root.join("kept");
    std::fs::create_dir(&kept).expect("a folder");
    let denies = guarding(&[(&format!("{}/**", kept.display()), PermissionVerdict::Deny)]);
    let in_folder = |dir: &Path| {
        serde_json::json!({"command": "echo x > made", "description": "try", "dir": dir})
            .to_string()
    };
    let log = Log::default();
    let mut session = session(&[&in_folder(&kept), &in_folder(&root)], &denies, true, &log);

    run(&mut session).await;

    assert_eq!(log.refusals().len(), 1, "{:?}", log.refusals());
    assert!(!kept.join("made").exists());
    assert!(root.join("made").exists());
}

/// What the owner decides applies to a session another one started from its next
/// command, and is recorded only in the owner's.
#[tokio::test]
async fn a_child_that_is_already_running_follows_its_parent() {
    let shared = Arc::new(Permissions::default());
    let log = Log::default();
    let touch = "touch /dev/null";
    let mut child = session(
        &[touch, "", touch, "", touch],
        &PermissionsConfig::default(),
        false,
        &log,
    );
    child.inherit_permissions(Arc::clone(&shared));

    run(&mut child).await;
    assert_eq!((log.started().len(), log.refusals().len()), (1, 0));

    shared.choose(PermissionMode::Manual).expect("a mode");
    run(&mut child).await;
    assert_eq!((log.started().len(), log.refusals().len()), (1, 1));

    shared
        .remember(&[PermissionPattern::command("touch")])
        .expect("an answer");
    run(&mut child).await;
    assert_eq!((log.started().len(), log.refusals().len()), (2, 1));
    assert!(log.payloads().iter().all(|payload| !matches!(
        payload,
        EventPayload::PermissionModeChanged { .. } | EventPayload::PermissionRemembered { .. }
    )));
}

/// `git status && job list` only reads when `job list` says it only touches the
/// session, and what it says comes after the line was read. What a command refuses to
/// a read-only session by itself needs no question in one, because a yes would do
/// nothing. One that never says it honors read-only is not taken at its word.
#[tokio::test]
async fn git_beside_a_servo_command_waits_for_what_that_one_says() {
    use servo_agent_plugin_sdk::{
        Command, CommandEffect, CommandIo, CommandSpec, Invocation, PermissionCause,
    };

    struct Says {
        effect: CommandEffect,
        honors_read_only: bool,
    }

    #[async_trait]
    impl Command for Says {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("tool", "a tool", "tool")
        }

        fn honors_read_only(&self) -> bool {
            self.honors_read_only
        }

        async fn effect(&self, _: &[String]) -> CommandEffect {
            self.effect
        }

        async fn invoke(&self, _: Invocation, _: CommandIo) -> servo_agent_plugin_sdk::Result<i32> {
            Ok(0)
        }
    }

    let item = |name: &str| {
        PermissionItem::command(
            vec![Some(name.to_owned())],
            PermissionVerdict::Ask,
            PermissionCause::mode(PermissionMode::Manual, None),
        )
    };
    for (effect, read_only, honors_read_only, left) in [
        (CommandEffect::Session, false, true, 0),
        (CommandEffect::Session, true, true, 0),
        (CommandEffect::Writes, false, true, 2),
        (CommandEffect::Writes, true, true, 0),
        (CommandEffect::Writes, true, false, 2),
        (CommandEffect::Acts, false, true, 2),
        (CommandEffect::Acts, true, true, 2),
    ] {
        let mut examined = crate::permissions::Examined::clear();
        examined.items = vec![item("git"), item("tool")];
        examined.git_reads = vec![0];
        examined.unsettled = vec![crate::permissions::Unsettled {
            item: 1,
            name: "tool".to_owned(),
            argv: Vec::new(),
        }];
        let says = Says {
            effect,
            honors_read_only,
        };
        let hosted: std::collections::BTreeMap<String, Arc<dyn Command>> =
            [("tool".to_owned(), Arc::new(says) as _)].into();

        let cancel = CancellationToken::new();
        super::settle_hosted(&mut examined, &hosted, read_only, &cancel).await;

        let case = format!("{effect:?}, read-only: {read_only}, honored: {honors_read_only}");
        assert_eq!(examined.items.len(), left, "{case}");
        assert_eq!(examined.hardened_git, left == 0, "{case}");
    }
}

#[tokio::test]
async fn a_file_allowed_for_the_session_is_not_asked_about_again() {
    let log = Log::default();
    let guard = Guard::refusing(&["/guarded/a"]);
    let asks = guarding(&[("/guarded/**", PermissionVerdict::Ask)]);
    let mut session = session_over(
        Arc::new(guard.clone()),
        &["echo one", "echo two"],
        &asks,
        asking(),
        &log,
    );

    let kept = PermissionAnswer::Session(vec![PermissionPattern::file(
        "/guarded/a",
        PermissionAccess::Write,
    )]);
    answered(&mut session, &log, vec![kept]).await;

    assert_eq!(log.reruns(), 1);
    let approved = guard.approved();
    assert_eq!(approved.len(), 3, "the first command ran twice");
    assert_eq!(approved[2], ["/guarded/a"]);
}

/// The answer is kept, but the command is not run a second time for a turn that is over.
#[tokio::test]
async fn an_interrupted_turn_runs_nothing_again_for_a_file_that_was_allowed() {
    let log = Log::default();
    let guard = Guard::refusing(&["/guarded/a"]);
    let asks = guarding(&[("/guarded/**", PermissionVerdict::Ask)]);
    let executor = Arc::new(guard.clone());
    let mut session = session_over(executor, &["echo ran"], &asks, asking(), &log);
    let owner = session.approvals();
    let cancel = CancellationToken::new();

    let answering = async {
        let id = log.question(0).await;
        owner
            .resolve_permission(&id, PermissionAnswer::Once)
            .expect("pending");
        cancel.cancel();
    };
    let (turn, ()) = tokio::join!(session.send("go", &cancel), answering);

    assert_eq!(turn.expect("the turn ends").reason, TurnReason::Interrupted);
    assert_eq!(
        log.answers(),
        [(PermissionDecision::Once, ApprovalBy::User, None)]
    );
    assert_eq!(guard.approved().len(), 1, "only the run that was stopped");
    let results = log.results();
    assert!(results[0].1.contains("Not run again"), "{results:?}");
}

/// The policy that answers a sandbox rerun with nobody there says nothing about
/// a file the owner's entries guard.
#[tokio::test]
async fn approve_always_never_answers_for_a_guarded_file() {
    let log = Log::default();
    let mut guard = Guard::refusing(&["/guarded/a"]);
    guard.offer = Some(Capabilities::new(vec!["/guarded".to_owned()], None));
    let asks = guarding(&[("/guarded/**", PermissionVerdict::Ask)]);
    let always = ApprovalReport::new(ApprovalPolicy::Always).with_roots(vec!["/guarded".into()]);
    let mut session = session_over(
        Arc::new(guard.clone()),
        &["echo ran; exit 1"],
        &asks,
        always,
        &log,
    );

    run(&mut session).await;

    assert_eq!(guard.approved().len(), 1, "it ran once");
    assert_eq!(
        log.answers(),
        [(PermissionDecision::Deny, ApprovalBy::Policy, None)]
    );
    let results = log.results();
    assert!(results[0].1.contains("It was not run again"), "{results:?}");
    assert!(
        results[0].1.contains("ran"),
        "the first run's output is kept"
    );
}

#[tokio::test]
async fn a_refused_file_leaves_nothing_to_ask_unless_something_else_was_stopped() {
    let denies = guarding(&[("/guarded/**", PermissionVerdict::Deny)]);

    // Alone, there is nothing anyone could allow.
    let log = Log::default();
    let guard = Guard::refusing(&["/guarded/a"]);
    let mut session = session_over(
        Arc::new(guard.clone()),
        &["echo ran; exit 1"],
        &denies,
        asking(),
        &log,
    );
    run(&mut session).await;
    assert_eq!(log.approvals() + log.reruns(), 0);
    assert!(log.results()[0].1.contains("permissions.files refuses it"));

    // With another refusal, the sandbox can offer that one and never a run
    // without it.
    let log = Log::default();
    let mut guard = Guard::refusing(&["/guarded/a", "/opt/out"]);
    guard.offer = Some(Capabilities::new(vec!["/opt/out".to_owned()], None));
    let mut session = session_over(
        Arc::new(guard.clone()),
        &["echo ran; exit 1"],
        &denies,
        asking(),
        &log,
    );
    let owner = session.approvals();
    let watching = log.clone();
    let answering = async {
        let id = loop {
            let found = watching
                .payloads()
                .into_iter()
                .find_map(|payload| match payload {
                    EventPayload::ApprovalRequested {
                        approval_id,
                        detail,
                        ..
                    } => {
                        assert!(detail.guarded);
                        Some(approval_id)
                    }
                    _ => None,
                });
            match found {
                Some(id) => break id,
                None => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        };
        assert!(
            owner
                .resolve_approval(&id, ApprovalDecision::AllowUnsandboxed)
                .is_err()
        );
        owner
            .resolve_approval(&id, ApprovalDecision::Deny)
            .expect("pending");
    };
    tokio::join!(run(&mut session), answering);
    assert_eq!(guard.approved().len(), 1);
}

#[tokio::test]
async fn a_command_the_owner_typed_is_not_stopped_by_a_file_entry() {
    let log = Log::default();
    let guard = Guard::refusing(&["/guarded/a"]);
    let denies = PermissionsConfig {
        mode: PermissionMode::Manual,
        ..guarding(&[("/guarded/**", PermissionVerdict::Deny)])
    };
    let mut session = session_over(Arc::new(guard.clone()), &[], &denies, asking(), &log);

    session
        .run_shell(
            &CallId::from("shell_1"),
            "echo mine",
            &CancellationToken::new(),
            || {},
        )
        .await
        .expect("it runs");

    assert_eq!(guard.approved(), [["everything"]]);
    assert!(log.questions().is_empty());
}

#[tokio::test]
async fn the_owner_is_told_that_a_permission_waits() {
    let log = Log::default();
    let asks = config(PermissionMode::All, &[("printf", PermissionVerdict::Ask)]);
    let mut session = session(&["printf x", "printf y"], &asks, true, &log);
    let heard = Heard::by(&session.approvals());

    let answers = vec![PermissionAnswer::Once, PermissionAnswer::deny(None)];
    answered(&mut session, &log, answers).await;

    assert_eq!(heard.lines(), ["Needs you: permission"; 2]);
}

/// What the config decides holds nobody up.
#[tokio::test]
async fn the_owner_is_not_told_of_a_command_that_needs_no_answer() {
    let log = Log::default();
    let allows = config(PermissionMode::All, &[]);
    let mut session = session(&["printf x"], &allows, true, &log);
    let heard = Heard::by(&session.approvals());
    run(&mut session).await;
    assert_eq!(log.started(), ["printf x"]);
    assert_eq!(heard.lines(), [""; 0]);
}

/// A session somebody is at, and what its agents share with it.
struct Above {
    session: Session,
    shared: Arc<Permissions>,
    log: Log,
    tree: crate::Tree,
}

impl Above {
    fn new(permissions: &PermissionsConfig, asks: bool) -> Self {
        let log = Log::default();
        Self::of(session(&[], permissions, asks, &log), log)
    }

    fn of(session: Session, log: Log) -> Self {
        Self {
            shared: session.permissions(),
            session,
            log,
            tree: crate::Tree::new(),
        }
    }

    /// Agent `id` of it, which holds a slot.
    async fn agent(&self, id: &str, commands: &[&str], log: &Log) -> Session {
        let seat = self.tree.seat();
        seat.take(crate::tree::Turnstile::Starting).await;
        let mut agent = session(commands, &PermissionsConfig::default(), false, log);
        agent.join(crate::Place {
            tree: self.tree.clone(),
            seat: Some(seat),
            agent: Some(servo_agent_plugin_sdk::AskingAgent::new(id, "tidy up")),
            ..crate::Place::default()
        });
        agent.inherit_permissions(Arc::clone(&self.shared));
        agent
    }

    fn answer(&self, id: &PermissionId, answer: PermissionAnswer) {
        self.session
            .approvals()
            .resolve_permission(id, answer)
            .expect("the question is pending");
    }
}

/// An agent's question is its owner's to answer, so it is asked and recorded in the
/// session they have open, under the agent's name. Its own log holds only the command.
#[tokio::test]
async fn an_agents_question_goes_to_the_owner_of_the_session_above_it() {
    let above = Above::new(&config(PermissionMode::Manual, &[]), true);
    let log = Log::default();
    let mut agent = above.agent("2.1", &["touch /dev/null"], &log).await;

    let answering = async {
        let id = above.log.question(0).await;
        above.answer(&id, PermissionAnswer::Once);
    };
    tokio::join!(run(&mut agent), answering);

    assert_eq!(log.started(), ["touch /dev/null"]);
    assert!(log.questions().is_empty() && log.answers().is_empty());
    let payloads = above.log.payloads();
    let asked = payloads.iter().find_map(|payload| match payload {
        EventPayload::PermissionRequested { agent, call_id, .. } => Some((agent, call_id)),
        _ => None,
    });
    let Some((Some(asker), None)) = asked else {
        panic!("it names the agent and none of its calls: {asked:?}");
    };
    assert_eq!(
        (asker.id.as_str(), asker.label.as_str()),
        ("2.1", "tidy up")
    );
    assert!(
        asker
            .dir
            .as_deref()
            .is_some_and(|dir| Path::new(dir).is_absolute())
    );
    assert_eq!(
        above.log.answers(),
        [(PermissionDecision::Once, ApprovalBy::User, None)]
    );
}

/// A link has the name its maker gave it, and the owner decides by where the line runs.
#[cfg(unix)]
#[tokio::test]
async fn an_agents_question_says_where_its_folder_leads() {
    let temp = tempfile::tempdir().expect("a directory");
    let root = temp.path().canonicalize().expect("canonical");
    let (work, link, gone) = (root.join("work"), root.join("scratch"), root.join("gone"));
    std::fs::create_dir(&work).expect("a folder");
    std::os::unix::fs::symlink(&work, &link).expect("a link");
    let in_folder = |dir: &Path| {
        serde_json::json!({"command": "touch made", "description": "try", "dir": dir}).to_string()
    };
    let calls = [&work, &link, &gone].map(|dir| in_folder(dir));
    let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
    let above = Above::new(&config(PermissionMode::Manual, &[]), true);
    let mut agent = above.agent("1", &calls, &Log::default()).await;

    let answering = async {
        for asked in 0..calls.len() {
            let id = above.log.question(asked).await;
            above.answer(&id, PermissionAnswer::deny(None));
        }
    };
    tokio::join!(run(&mut agent), answering);

    let folders: Vec<_> = above
        .log
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::PermissionRequested { agent, .. } => agent?.dir,
            _ => None,
        })
        .collect();
    let shown = [&work, &work, &gone].map(|dir| dir.display().to_string());
    assert_eq!(folders, shown, "one that is not there is shown as named");
}

/// Nobody is at the agent, so the session they have open is the one that calls them.
#[tokio::test]
async fn the_owner_is_told_once_that_an_agents_question_waits() {
    let above = Above::new(&config(PermissionMode::Manual, &[]), true);
    let log = Log::default();
    let mut agent = above.agent("1", &["touch /dev/null"], &log).await;
    let heard = Heard::by(&above.session.approvals());
    let by_the_agent = Heard::by(&agent.approvals());

    let answering = async {
        let id = above.log.question(0).await;
        above.answer(&id, PermissionAnswer::Once);
    };
    tokio::join!(run(&mut agent), answering);

    assert_eq!(heard.lines(), ["Needs you: permission"]);
    assert_eq!(by_the_agent.lines(), [""; 0]);
}

#[tokio::test]
async fn an_agent_is_told_why_the_owner_refused_it() {
    let above = Above::new(&config(PermissionMode::Manual, &[]), true);
    let log = Log::default();
    let mut agent = above.agent("1", &["touch /dev/null"], &log).await;

    let answering = async {
        let id = above.log.question(0).await;
        above.answer(
            &id,
            PermissionAnswer::deny(Some("not that file".to_owned())),
        );
    };
    tokio::join!(run(&mut agent), answering);

    assert!(log.started().is_empty());
    let refusals = log.refusals();
    assert!(refusals[0].contains("the user refused"), "{refusals:?}");
    assert!(refusals[0].contains("not that file"), "{refusals:?}");
}

/// The log above an agent holds the answer, so the agent's own turn goes on without it, and
/// its call must not stay without a result.
#[tokio::test]
async fn an_agent_is_told_that_the_answer_could_not_be_saved() {
    let log = Log::default();
    let full = session_on(
        Arc::new(LocalExecutor::new()),
        &[],
        &config(PermissionMode::Manual, &[]),
        asking(),
        Arc::new(Full(log.clone())),
    );
    let above = Above::of(full, log);
    let log = Log::default();
    let mut agent = above.agent("1", &["touch /dev/null"], &log).await;

    let answering = async {
        let id = above.log.question(0).await;
        above.answer(&id, PermissionAnswer::Once);
    };
    tokio::join!(run(&mut agent), answering);

    assert!(log.started().is_empty());
    let refusals = log.refusals();
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("could not be saved"), "{refusals:?}");
}

/// A tree full of agents that wait for the owner must not keep the others from
/// starting.
#[tokio::test]
async fn an_agent_holds_no_slot_while_the_owner_decides() {
    let above = Above::new(&config(PermissionMode::Manual, &[]), true);
    above.tree.set_slots(1);
    let log = Log::default();
    let mut agent = above.agent("1", &["touch /dev/null"], &log).await;

    let other = async {
        let id = above.log.question(0).await;
        let seat = above.tree.seat();
        tokio::time::timeout(
            Duration::from_secs(20),
            seat.take(crate::tree::Turnstile::Starting),
        )
        .await
        .expect("the slot is free");
        above.answer(&id, PermissionAnswer::Once);
        // The agent needs it back before it asks the model again.
        seat.release();
    };
    let (turn, ()) = tokio::join!(run(&mut agent), other);

    assert_eq!(turn.reason, TurnReason::Completed);
}

/// Two agents wait, and the owner allows what the first one asked for the session.
#[tokio::test]
async fn one_answer_for_the_session_settles_every_question_it_covers() {
    let above = Above::new(&config(PermissionMode::Manual, &[]), true);
    let logs = [Log::default(), Log::default(), Log::default()];
    let mut first = above.agent("1", &["touch /dev/null"], &logs[0]).await;
    let mut second = above.agent("2", &["touch /dev/zero"], &logs[1]).await;
    let mut third = above.agent("3", &["mkdir /dev/null"], &logs[2]).await;

    let answering = async {
        above.log.question(2).await;
        let asked = |command: &str| {
            let questions = above.log.questions();
            let found = questions.into_iter().find(|(_, line, _)| line == command);
            found.expect("it was asked").0
        };
        let touch = PermissionPattern::command("touch *");
        above.answer(
            &asked("touch /dev/null"),
            PermissionAnswer::Session(vec![touch]),
        );
        while logs[1].started().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(above.log.answers().len(), 2, "the third still waits");
        above.answer(&asked("mkdir /dev/null"), PermissionAnswer::deny(None));
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(
            run(&mut first),
            run(&mut second),
            run(&mut third),
            answering
        )
    })
    .await
    .expect("nobody is left waiting");

    assert_eq!(logs[1].started(), ["touch /dev/zero"]);
    assert_eq!(
        above.log.answers(),
        [
            (PermissionDecision::Session, ApprovalBy::User, None),
            (PermissionDecision::Session, ApprovalBy::User, None),
            (PermissionDecision::Deny, ApprovalBy::User, None),
        ]
    );
}

#[tokio::test]
async fn an_agent_that_is_stopped_takes_its_question_with_it() {
    let above = Above::new(&config(PermissionMode::Manual, &[]), true);
    let log = Log::default();
    let mut agent = above.agent("1", &["touch /dev/null"], &log).await;
    let cancel = CancellationToken::new();

    let stopping = async {
        let id = above.log.question(0).await;
        cancel.cancel();
        id
    };
    let (turn, id) = tokio::join!(agent.send("go", &cancel), stopping);
    turn.expect("the turn ends");

    assert!(log.started().is_empty());
    let answers = above.log.answers();
    assert!(
        matches!(
            answers.as_slice(),
            [(PermissionDecision::Deny, ApprovalBy::Policy, Some(_))]
        ),
        "{answers:?}"
    );
    let late = above
        .session
        .approvals()
        .resolve_permission(&id, PermissionAnswer::Once);
    assert!(late.is_err(), "nothing is left to answer");
}

/// Whoever answered an agent was told that it counts, as for the session's own question.
/// The turn that is stopped is the agent's, and the record is the session's above it.
#[tokio::test(start_paused = true)]
async fn an_answer_that_came_before_the_agent_was_stopped_stands_and_nothing_runs() {
    use PermissionDecision::{Always, Once, Session as ForSession};
    for (written, recorded) in [
        (None, Once),
        (Some(Entries::Written), Always),
        (Some(Entries::Dropped), ForSession),
        (Some(Entries::Held), ForSession),
    ] {
        let above = Above::new(&config(PermissionMode::Manual, &[]), true);
        let log = Log::default();
        let mut agent = above.agent("1", &["touch /dev/null"], &log).await;
        let cancel = CancellationToken::new();

        let answering = async {
            let id = above.log.question(0).await;
            let Some(entries) = written else {
                above.answer(&id, PermissionAnswer::Once);
                cancel.cancel();
                return None;
            };
            let (there, waits) = oneshot::channel();
            let globs = vec![PermissionPattern::command("touch")];
            let owner = above.session.approvals();
            owner
                .resolve_permission_always(&id, globs, waits)
                .expect("pending");
            cancel.cancel();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(above.log.answers().is_empty(), "nothing is recorded yet");
            entries.come(there)
        };
        let (turn, _held) = tokio::join!(agent.send("go", &cancel), answering);

        turn.expect("the turn ends");
        assert!(log.started().is_empty(), "{recorded:?}");
        assert_eq!(above.log.answers(), [(recorded, ApprovalBy::User, None)]);
        let remembered = above.shared.report(false).answers.len();
        assert_eq!(remembered, usize::from(recorded == ForSession));
    }
}

/// An answer to one question covers another. One that has an answer of its own by then
/// keeps it, and one that has none takes no other after.
#[tokio::test]
async fn a_question_that_another_answer_covers_is_settled_once() {
    for claimed in [true, false] {
        let above = Above::new(&config(PermissionMode::Manual, &[]), true);
        let logs = [Log::default(), Log::default()];
        let mut first = above.agent("1", &["touch /dev/null"], &logs[0]).await;
        let mut second = above.agent("2", &["touch /dev/zero"], &logs[1]).await;
        let owner = above.session.approvals();
        let always = |id: &PermissionId| {
            let (there, waits) = oneshot::channel();
            let globs = vec![PermissionPattern::command("touch /dev/zero")];
            let taken = owner.resolve_permission_always(id, globs, waits);
            taken.map(|()| there)
        };

        let answering = async {
            above.log.question(1).await;
            let questions = above.log.questions();
            let asked = |line: &str| {
                let found = questions.iter().find(|(_, asked, _)| asked == line);
                found.expect("it was asked").0.clone()
            };
            let (one, two) = (asked("touch /dev/null"), asked("touch /dev/zero"));
            let there = claimed.then(|| always(&two).expect("it is pending"));
            let all = vec![PermissionPattern::command("touch *")];
            above.answer(&one, PermissionAnswer::Session(all));
            while logs[0].started().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let Some(there) = there else {
                while logs[1].started().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert!(always(&two).is_err(), "it has been settled");
                return;
            };
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(above.log.answers().len(), 1, "its entry is not there yet");
            there.send(()).expect("it is waited for");
        };
        tokio::time::timeout(Duration::from_secs(20), async {
            tokio::join!(run(&mut first), run(&mut second), answering)
        })
        .await
        .expect("nobody is left waiting");

        let second = if claimed {
            PermissionDecision::Always
        } else {
            PermissionDecision::Session
        };
        assert_eq!(logs[1].started(), ["touch /dev/zero"]);
        assert_eq!(
            above.log.answers(),
            [
                (PermissionDecision::Session, ApprovalBy::User, None),
                (second, ApprovalBy::User, None),
            ]
        );
    }
}

/// A question that another answer may cover is looked at again, which takes a moment. An
/// answer of its own that comes in that moment counts, and whoever gave it is told so.
#[tokio::test]
async fn an_answer_given_while_its_question_is_looked_at_again_counts() {
    for moments in 0..60 {
        let above = Above::new(&config(PermissionMode::Manual, &[]), true);
        let logs = [Log::default(), Log::default()];
        let mut first = above.agent("1", &["touch /dev/null"], &logs[0]).await;
        let mut second = above.agent("2", &["touch /dev/zero"], &logs[1]).await;
        let owner = above.session.approvals();

        let answering = async {
            above.log.question(1).await;
            let questions = above.log.questions();
            let asked = |line: &str| {
                let found = questions.iter().find(|(_, asked, _)| asked == line);
                found.expect("it was asked").0.clone()
            };
            let all = vec![PermissionPattern::command("touch *")];
            above.answer(&asked("touch /dev/null"), PermissionAnswer::Session(all));
            for _ in 0..moments {
                tokio::task::yield_now().await;
            }
            let id = asked("touch /dev/zero");
            let taken = owner.resolve_permission(&id, PermissionAnswer::Once);
            (id, taken)
        };
        let (.., (id, taken)) = tokio::time::timeout(Duration::from_secs(20), async {
            tokio::join!(run(&mut first), run(&mut second), answering)
        })
        .await
        .expect("nobody is left waiting");

        let second = if taken.is_ok() {
            PermissionDecision::Once
        } else {
            PermissionDecision::Session
        };
        // By question: which of the two is recorded first is up to the runtime.
        let payloads = above.log.payloads();
        let given: Vec<_> = payloads
            .iter()
            .filter_map(|payload| match payload {
                EventPayload::PermissionResolved {
                    permission_id,
                    answer,
                    ..
                } => Some((*permission_id == id, *answer)),
                _ => None,
            })
            .collect();
        assert_eq!(given.len(), 2, "after {moments}: {given:?}");
        for expected in [(false, PermissionDecision::Session), (true, second)] {
            assert!(
                given.contains(&expected),
                "after {moments}: {taken:?} {given:?}"
            );
        }
    }
}

/// With nobody at the session above there is nobody to ask, and the refusal stays in
/// the agent's own log.
#[tokio::test]
async fn an_agent_of_a_session_nobody_is_at_is_refused() {
    let above = Above::new(&config(PermissionMode::Manual, &[]), false);
    let log = Log::default();
    let mut agent = above.agent("1", &["touch /dev/null"], &log).await;

    run(&mut agent).await;

    assert!(above.log.questions().is_empty());
    assert_eq!(
        log.answers(),
        [(PermissionDecision::Deny, ApprovalBy::Policy, None)]
    );
    assert!(log.refusals()[0].contains("nobody can give it"));
}

/// What the sandbox stopped an agent at is the owner's question too, and allowing the
/// file for the session runs the agent's command again.
#[tokio::test]
async fn a_guarded_file_an_agent_ran_into_is_asked_about_above_it() {
    let above = Above::new(&guarding(&[("/guarded/**", PermissionVerdict::Ask)]), true);
    let guard = Guard::refusing(&["/guarded/a"]);
    let logs = [Log::default(), Log::default()];
    let mut agents = Vec::new();
    for (id, log) in ["1", "2"].into_iter().zip(&logs) {
        let mut agent = session_over(
            Arc::new(guard.clone()),
            &["echo ran"],
            &PermissionsConfig::default(),
            ApprovalReport::new(ApprovalPolicy::Never),
            log,
        );
        agent.join(crate::Place {
            tree: above.tree.clone(),
            agent: Some(servo_agent_plugin_sdk::AskingAgent::new(id, "tidy up")),
            ..crate::Place::default()
        });
        agent.inherit_permissions(Arc::clone(&above.shared));
        agents.push(agent);
    }
    let [first, second] = agents.as_mut_slice() else {
        unreachable!("two were made");
    };

    let answering = async {
        above.log.question(1).await;
        let (id, ..) = above.log.questions().remove(0);
        let file = PermissionPattern::file("/guarded/a", PermissionAccess::Write);
        above.answer(&id, PermissionAnswer::Session(vec![file]));
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(run(first), run(second), answering)
    })
    .await
    .expect("one answer is enough");

    assert_eq!(above.log.reruns(), 2);
    for log in &logs {
        let results = log.results();
        assert!(results[0].1.contains("The user allowed it"), "{results:?}");
    }
}

/// A hook answers for an agent before its owner is troubled, and the agent's own log
/// says so.
#[tokio::test]
async fn a_hook_answers_an_agents_question_before_its_owner() {
    struct Allows;

    #[async_trait]
    impl servo_agent_plugin_sdk::ConfiguredHook for Allows {
        fn point(&self) -> servo_agent_plugin_sdk::HookPoint {
            servo_agent_plugin_sdk::HookPoint::PermissionRequest
        }

        fn handler_id(&self) -> String {
            "command#0".to_owned()
        }

        fn timeout(&self) -> Duration {
            crate::DEFAULT_HOOK_TIMEOUT
        }

        async fn call(
            &self,
            _: servo_agent_plugin_sdk::HookPayload,
            _: &servo_agent_plugin_sdk::HandlerCtx,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::HookOutcome> {
            Ok(servo_agent_plugin_sdk::HookOutcome::Allow {
                reason: "fine".to_owned(),
            })
        }
    }

    let above = Above::new(&config(PermissionMode::Manual, &[]), true);
    let log = Log::default();
    let mut agent = above.agent("1", &["touch /dev/null"], &log).await;
    agent.hooks = crate::HookChain::new(
        &[servo_agent_plugin_sdk::RegisteredHook::configured(
            "gate",
            Arc::new(Allows),
        )],
        &std::collections::BTreeMap::new(),
        "sess_1".into(),
        std::env::temp_dir(),
        agent.emitter.clone(),
    );

    run(&mut agent).await;

    assert_eq!(log.started(), ["touch /dev/null"]);
    assert!(above.log.questions().is_empty());
    assert_eq!(
        log.answers(),
        [(PermissionDecision::Once, ApprovalBy::Hook, None)]
    );
}

fn sandboxed_off() -> servo_agent_plugin_sdk::SandboxPosture {
    servo_agent_plugin_sdk::SandboxPosture::new(
        "macos".to_owned(),
        true,
        true,
        "test sandbox".to_owned(),
        None,
        Vec::new(),
        Vec::new(),
        servo_agent_plugin_sdk::NetworkPolicy::default(),
        None,
        true,
        0,
    )
}

fn requested_grant(log: &Log, wanted: u16) -> Option<servo_agent_plugin_sdk::GrantId> {
    log.payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::GrantRequested {
                grant_id, request, ..
            } => {
                if let servo_agent_plugin_sdk::GrantRequest::Listen { ports, .. } = request
                    && ports.contains(&wanted)
                {
                    Some(grant_id)
                } else {
                    None
                }
            }
            _ => None,
        })
}

async fn asked_grant(log: &Log, port: u16) -> servo_agent_plugin_sdk::GrantId {
    let asked = async {
        loop {
            if let Some(id) = requested_grant(log, port) {
                return id;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), asked)
        .await
        .expect("the owner is asked")
}

/// A port that nothing listens on.
fn free_port() -> u16 {
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    held.local_addr().expect("its address").port()
}

/// Whoever answered was told that it counts, so it is recorded and kept, and what asked
/// goes nowhere.
#[tokio::test]
async fn a_grant_that_came_before_the_interrupt_stands_and_opens_nothing() {
    let port = free_port();
    let log = Log::default();
    let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
    let permissions = session.permissions();
    let cancel = CancellationToken::new();
    let posture = sandboxed_off();
    let wanted = [port];
    let asking =
        permissions.grant_listen(&wanted, "npm run dev", None, None, Some(&posture), &cancel);
    let answering = async {
        let id = asked_grant(&log, port).await;
        session
            .approvals()
            .resolve_grant(&id, servo_agent_plugin_sdk::GrantDecision::Session)
            .expect("pending");
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(asking, answering);

    result.expect_err("the call was interrupted");
    assert_eq!(permissions.report(false).local_ports.session, vec![port]);
    assert!(log.payloads().iter().any(|payload| matches!(
        payload,
        EventPayload::GrantResolved {
            decision: servo_agent_plugin_sdk::GrantDecision::Session,
            ..
        }
    )));
}

#[tokio::test]
async fn a_grant_asked_once_is_not_asked_again_for_the_session() {
    let port = free_port();
    let log = Log::default();
    let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
    let permissions = session.permissions();
    let cancel = CancellationToken::new();
    let posture = sandboxed_off();
    let agent = servo_agent_plugin_sdk::AskingAgent::new("1", "worker");
    let wanted = [port];
    let asking = permissions.grant_listen(
        &wanted,
        "npm run dev",
        None,
        Some(&agent),
        Some(&posture),
        &cancel,
    );
    let answering = async {
        let id = asked_grant(&log, port).await;
        session
            .approvals()
            .resolve_grant(&id, servo_agent_plugin_sdk::GrantDecision::Session)
            .expect("pending");
    };
    let (result, ()) = tokio::join!(asking, answering);
    assert_eq!(result.expect("allowed"), vec![port]);
    assert_eq!(permissions.report(false).local_ports.session, vec![port]);
    assert!(log.payloads().iter().any(|payload| matches!(
        payload,
        EventPayload::GrantRequested { agent: Some(agent), .. } if agent.label == "worker"
    )));
    let again = permissions
        .grant_listen(&[port], "npm run dev", None, None, Some(&posture), &cancel)
        .await
        .expect("already allowed");
    assert_eq!(again, vec![port]);
    assert_eq!(
        log.payloads()
            .iter()
            .filter(|p| matches!(p, EventPayload::GrantRequested { .. }))
            .count(),
        1
    );
    let forgotten = permissions.forget(None).expect("forget all");
    assert_eq!(forgotten, 1);
    assert!(permissions.report(false).local_ports.session.is_empty());
}

async fn one_grant_answer(
    decision: servo_agent_plugin_sdk::GrantDecision,
    port: u16,
) -> (servo_agent_plugin_sdk::Result<Vec<u16>>, Log) {
    let log = Log::default();
    let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
    let permissions = session.permissions();
    let cancel = CancellationToken::new();
    let posture = sandboxed_off();
    let wanted = [port];
    let asking =
        permissions.grant_listen(&wanted, "npm run dev", None, None, Some(&posture), &cancel);
    let answering = async {
        let id = asked_grant(&log, port).await;
        session
            .approvals()
            .resolve_grant(&id, decision)
            .expect("pending");
    };
    let (result, ()) = tokio::join!(asking, answering);
    (result, log)
}

#[tokio::test]
async fn a_once_grant_is_allowed_and_not_remembered() {
    let port = free_port();
    let (result, _log) = one_grant_answer(servo_agent_plugin_sdk::GrantDecision::Once, port).await;
    assert_eq!(result.expect("allowed"), vec![port]);
}

#[tokio::test]
async fn a_denied_grant_is_refused() {
    let (result, log) =
        one_grant_answer(servo_agent_plugin_sdk::GrantDecision::Deny, free_port()).await;
    assert!(result.is_err());
    assert!(log.payloads().iter().any(|p| matches!(
        p,
        EventPayload::GrantResolved {
            decision: servo_agent_plugin_sdk::GrantDecision::Deny,
            by: ApprovalBy::User,
            ..
        }
    )));
}

#[tokio::test]
async fn a_project_grant_is_written_and_a_bad_port_is_refused_without_a_question() {
    let port = free_port();
    let home = tempfile::tempdir().expect("home");
    let project = tempfile::tempdir().expect("project");
    let log = Log::default();
    let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
    let permissions = session.permissions();
    permissions.configure_grants(Some(home.path()), Some(project.path()));
    let cancel = CancellationToken::new();
    let posture = sandboxed_off();
    for bad in [80, servo_agent_plugin_sdk::DEFAULT_WEB_PORT] {
        let error = permissions
            .grant_listen(&[bad], "npm run dev", None, None, Some(&posture), &cancel)
            .await
            .expect_err("refused");
        assert!(error.to_string().contains(&bad.to_string()));
    }
    assert!(
        log.payloads()
            .iter()
            .all(|p| !matches!(p, EventPayload::GrantRequested { .. }))
    );

    let wanted = [port];
    let asking =
        permissions.grant_listen(&wanted, "npm run dev", None, None, Some(&posture), &cancel);
    let answering = async {
        let id = asked_grant(&log, port).await;
        session
            .approvals()
            .resolve_grant(&id, servo_agent_plugin_sdk::GrantDecision::Project)
            .expect("pending");
    };
    let (result, ()) = tokio::join!(asking, answering);
    assert_eq!(result.expect("allowed"), vec![port]);
    let store = crate::grants::GrantsStore::at(home.path());
    assert_eq!(store.listen(project.path()), vec![port]);
    assert!(
        permissions
            .report(false)
            .local_ports
            .project
            .contains(&port)
    );
}

#[tokio::test]
async fn a_port_in_use_is_refused_and_nobody_attending_refuses_without_waiting() {
    let log = Log::default();
    let session = session(&[], &config(PermissionMode::All, &[]), false, &log);
    let permissions = session.permissions();
    let cancel = CancellationToken::new();
    let posture = sandboxed_off();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
    let port = listener.local_addr().expect("addr").port();
    let error = permissions
        .grant_listen(&[port], "npm run dev", None, None, Some(&posture), &cancel)
        .await
        .expect_err("in use");
    assert!(error.to_string().contains("already in use"), "{error}");
    let error = permissions
        .grant_listen(
            &[free_port()],
            "npm run dev",
            None,
            None,
            Some(&posture),
            &cancel,
        )
        .await
        .expect_err("nobody");
    assert!(error.to_string().contains("nobody is there to answer"));
    let payloads = log.payloads();
    assert!(
        payloads
            .iter()
            .any(|p| matches!(p, EventPayload::GrantRequested { .. }))
    );
    assert!(payloads.iter().any(|p| matches!(
        p,
        EventPayload::GrantResolved {
            decision: servo_agent_plugin_sdk::GrantDecision::Deny,
            by: ApprovalBy::Policy,
            ..
        }
    )));
}

#[tokio::test]
async fn a_port_taken_while_the_owner_was_asked_is_refused() {
    let port = free_port();
    let log = Log::default();
    let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
    let permissions = session.permissions();
    let cancel = CancellationToken::new();
    let posture = sandboxed_off();
    let wanted = [port];
    let asking =
        permissions.grant_listen(&wanted, "npm run dev", None, None, Some(&posture), &cancel);
    let answering = async {
        let id = asked_grant(&log, port).await;
        let taken = std::net::TcpListener::bind(("127.0.0.1", port)).expect("still free");
        session
            .approvals()
            .resolve_grant(&id, servo_agent_plugin_sdk::GrantDecision::Once)
            .expect("pending");
        taken
    };
    let (result, _taken) = tokio::join!(asking, answering);
    let error = result.expect_err("something else has it").to_string();
    assert!(
        error.contains(&format!("port {port} is already in use")),
        "{error}"
    );
}

mod sites {
    use servo_agent_plugin_sdk::{BrowserAllowed, GrantDecision, GrantRequest, SiteRule};

    use super::*;

    fn to(site: &str) -> GrantRequest {
        GrantRequest::site(site, format!("https://{site}/page?key=hunter2"))
    }

    fn questions(log: &Log) -> Vec<(servo_agent_plugin_sdk::GrantId, GrantRequest)> {
        let asked = log
            .payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::GrantRequested {
                    grant_id, request, ..
                } => Some((grant_id, request)),
                _ => None,
            });
        asked.collect()
    }

    /// What comes of `wants` when the owner says `decision` to the question.
    async fn answered(
        session: &Session,
        log: &Log,
        wants: GrantRequest,
        decision: GrantDecision,
    ) -> BrowserAllowed {
        let before = questions(log).len();
        let permissions = session.permissions();
        let cancel = CancellationToken::new();
        let asking = permissions.ask_browser(wants, None, None, &cancel);
        let answering = async {
            let asked = async {
                loop {
                    if let Some((id, _)) = questions(log).get(before) {
                        return id.clone();
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            let id = tokio::time::timeout(Duration::from_secs(10), asked).await;
            let id = id.expect("the owner is asked");
            session
                .approvals()
                .resolve_grant(&id, decision)
                .expect("it waits");
        };
        let (allowed, ()) = tokio::join!(asking, answering);
        allowed.expect("it is answered")
    }

    /// What comes of it when nothing is asked.
    async fn settled(session: &Session, wants: GrantRequest) -> GrantDecision {
        let cancel = CancellationToken::new();
        let permissions = session.permissions();
        let asked = permissions.ask_browser(wants, None, None, &cancel);
        let allowed = tokio::time::timeout(Duration::from_secs(5), asked).await;
        allowed
            .expect("nobody is asked")
            .expect("it is settled")
            .decision
    }

    #[tokio::test]
    async fn the_sites_of_a_page_are_asked_about_each_time_and_in_every_mode() {
        let log = Log::default();
        let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
        let page = |site: &str| GrantRequest::page_site("Costs", site);
        let allow = answered(&session, &log, to("a.example"), GrantDecision::Session).await;
        assert_eq!(allow.decision, GrantDecision::Session);
        // What the browser may open says nothing about a page that loads from there.
        for decision in [GrantDecision::Once, GrantDecision::Deny] {
            let said = answered(&session, &log, page("a.example"), decision).await;
            assert_eq!(said.decision, decision);
        }
        let no = answered(&session, &log, page("b.example"), GrantDecision::Deny).await;
        assert_eq!(
            no.reason.as_deref(),
            Some("the user did not allow b.example")
        );
    }

    #[tokio::test]
    async fn a_site_is_asked_about_in_every_mode_until_the_owner_allows_it_for_longer() {
        let log = Log::default();
        let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
        let once = answered(&session, &log, to("a.example"), GrantDecision::Once).await;
        assert_eq!(once, BrowserAllowed::for_long(GrantDecision::Once));
        let no = answered(&session, &log, to("a.example"), GrantDecision::Deny).await;
        assert_eq!(no.decision, GrantDecision::Deny);
        assert_eq!(
            no.reason.as_deref(),
            Some("the user did not allow a.example")
        );
        let yes = answered(&session, &log, to("a.example"), GrantDecision::Session).await;
        assert_eq!(yes.decision, GrantDecision::Session);
        assert_eq!(
            settled(&session, to("a.example")).await,
            GrantDecision::Session
        );
        assert_eq!(questions(&log).len(), 3);

        // Another port of it is another site, and so is a name below it.
        for other in ["a.example:8080", "b.a.example"] {
            let no = answered(&session, &log, to(other), GrantDecision::Deny).await;
            assert_eq!(no.decision, GrantDecision::Deny, "{other}");
        }
        let permissions = session.permissions();
        assert_eq!(permissions.report(false).sites.session, ["a.example"]);
        assert_eq!(
            permissions
                .forget(Some("a.example"))
                .expect("it is taken back"),
            1
        );
        assert!(permissions.report(false).sites.is_empty());
        assert!(log.payloads().iter().any(|payload| matches!(
            payload,
            EventPayload::GrantForgotten { port: None, site: Some(site) } if site == "a.example"
        )));
    }

    #[tokio::test]
    async fn a_yes_for_the_project_is_kept_in_its_file() {
        let (home, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let log = Log::default();
        let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
        let permissions = session.permissions();
        permissions.configure_grants(Some(home.path()), Some(project.path()));
        let yes = answered(&session, &log, to("a.example"), GrantDecision::Project).await;
        assert_eq!(yes.decision, GrantDecision::Project);
        let store = crate::grants::GrantsStore::at(home.path());
        assert_eq!(store.sites(project.path()), ["a.example"]);
        assert_eq!(
            settled(&session, to("a.example")).await,
            GrantDecision::Session
        );
        assert_eq!(permissions.report(false).sites.project, ["a.example"]);
        assert_eq!(
            permissions
                .forget(Some("a.example"))
                .expect("it is taken back"),
            1
        );
        assert!(store.sites(project.path()).is_empty());
    }

    #[tokio::test]
    async fn a_yes_that_cannot_be_saved_holds_for_the_session() {
        let log = Log::default();
        let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
        let yes = answered(&session, &log, to("a.example"), GrantDecision::Project).await;
        assert_eq!(yes.decision, GrantDecision::Session);
        assert!(log.payloads().iter().any(|payload| matches!(
            payload,
            EventPayload::Warning { message, .. } if message.contains("site grant could not be saved")
        )));
    }

    #[tokio::test]
    async fn the_owners_config_settles_a_site_and_a_denial_wins() {
        let mut config = config(PermissionMode::Manual, &[]);
        config.sites = vec![
            SiteRule::new("*.a.example", true),
            SiteRule::new("ads.a.example", false),
            SiteRule::new("not a site", true),
        ];
        let log = Log::default();
        let session = session(&[], &config, true, &log);
        assert_eq!(
            settled(&session, to("b.a.example")).await,
            GrantDecision::Session
        );
        for denied in ["ads.a.example", "ads.a.example:8080"] {
            assert_eq!(settled(&session, to(denied)).await, GrantDecision::Deny);
        }
        let script = GrantRequest::script("ads.a.example", "1");
        assert_eq!(settled(&session, script).await, GrantDecision::Deny);
        assert!(questions(&log).is_empty());
        assert_eq!(session.permissions().report(false).sites.config.len(), 3);
    }

    #[tokio::test]
    async fn a_script_and_files_are_asked_about_each_time() {
        let mut config = config(PermissionMode::All, &[]);
        config.sites = vec![SiteRule::new("a.example", true)];
        let log = Log::default();
        let session = session(&[], &config, true, &log);
        for wants in [
            GrantRequest::script("a.example", "document.title"),
            GrantRequest::upload("a.example", vec!["/tmp/a".to_owned()]),
        ] {
            // An answer that it does not have counts for one time.
            let yes = answered(&session, &log, wants.clone(), GrantDecision::Session).await;
            assert_eq!(yes.decision, GrantDecision::Once);
            let no = answered(&session, &log, wants, GrantDecision::Deny).await;
            assert!(no.reason.is_some_and(|why| why.contains("did not allow")));
        }
        assert_eq!(questions(&log).len(), 4);
    }

    #[tokio::test]
    async fn nobody_there_and_what_is_no_site_are_refused() {
        let log = Log::default();
        let session = session(&[], &config(PermissionMode::All, &[]), false, &log);
        let cancel = CancellationToken::new();
        let permissions = session.permissions();
        let alone = permissions
            .ask_browser(to("a.example"), None, None, &cancel)
            .await;
        assert_eq!(alone.expect("it is refused").decision, GrantDecision::Deny);
        for wrong in ["*.a.example", "a b", ""] {
            let asked = permissions
                .ask_browser(to(wrong), None, None, &cancel)
                .await;
            assert!(asked.is_err(), "{wrong}");
        }
        let other = GrantRequest::listen(vec![5173], "npm run dev");
        assert!(
            permissions
                .ask_browser(other, None, None, &cancel)
                .await
                .is_err()
        );
        assert_eq!(questions(&log).len(), 1);
    }

    #[tokio::test]
    async fn a_question_that_is_interrupted_is_refused_in_the_log() {
        let log = Log::default();
        let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let permissions = session.permissions();
        let asked = permissions
            .ask_browser(to("a.example"), None, None, &cancel)
            .await;
        assert!(asked.is_err());
        assert!(log.payloads().iter().any(|payload| matches!(
            payload,
            EventPayload::GrantResolved {
                decision: GrantDecision::Deny,
                ..
            }
        )));
    }
}

#[test]
fn only_files_that_commands_may_read_are_given_and_as_where_they_really_are() {
    use crate::permissions::files_to_give;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (work, secret) = (root.join("work"), root.join("secret"));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&secret).unwrap();
    std::fs::write(work.join("a.png"), "a").unwrap();
    std::fs::write(secret.join("key"), "k").unwrap();
    std::os::unix::fs::symlink(secret.join("key"), work.join("innocent.png")).unwrap();
    std::os::unix::fs::symlink(work.join("a.png"), work.join("link.png")).unwrap();
    let text = |path: &std::path::Path| vec![path.to_str().unwrap().to_owned()];
    let denied = [secret.clone()];
    let give = |files: &[String]| files_to_give(files, Some(&work), Some(&denied));

    let real = give(&text(&work.join("link.png"))).expect("it may go");
    assert_eq!(real, text(&work.join("a.png")));
    for (file, why) in [
        (work.join("innocent.png"), "may not read"),
        (secret.join("key"), "may not read"),
        (work.join("none.png"), "could not be read"),
        (work.clone(), "not a file"),
        ("a.png".into(), "not a whole path"),
    ] {
        let refused = give(&text(&file)).expect_err("it stays here").to_string();
        assert!(refused.contains(why), "{refused}");
    }
    assert!(give(&[]).is_err());
    // Without the list only what is in the session's folder may go.
    let inside = files_to_give(&text(&work.join("a.png")), Some(&work), None);
    assert!(inside.is_ok());
    let outside = files_to_give(&text(&secret.join("key")), Some(&work), None);
    assert!(outside.is_err());
    assert!(files_to_give(&text(&work.join("a.png")), None, None).is_err());
}

/// The web interface may have run on a port of the owner's own, which a job is left no rule
/// for in the sandbox, so it is refused like the default one.
#[tokio::test]
async fn a_job_is_refused_a_port_that_the_web_interface_was_at() {
    let home = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(home.path().join("web")).expect("made");
    std::fs::write(home.path().join("web/ports.json"), "[7612]").expect("written");
    let log = Log::default();
    let session = session(&[], &config(PermissionMode::All, &[]), true, &log);
    let permissions = session.permissions();
    permissions.configure_grants(Some(home.path()), None);

    let refused = permissions
        .grant_listen(
            &[7612],
            "npm run dev",
            None,
            None,
            None,
            &CancellationToken::new(),
        )
        .await
        .expect_err("refused");

    assert!(refused.to_string().contains("is Servo's own"), "{refused}");
}

/// What the owner reads in place of a line has to be all that the line does.
#[tokio::test]
async fn a_command_speaks_for_a_line_only_when_nothing_else_is_on_it() {
    use servo_agent_plugin_sdk::{Command, CommandIo, CommandSpec, Invocation, PermissionCause};

    use crate::permissions::{Policy, Surroundings};

    struct Spoken;

    #[async_trait]
    impl Command for Spoken {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("tool", "", "")
        }

        fn shows_preview(&self) -> bool {
            true
        }

        async fn preview(
            &self,
            _: &[String],
            _: &[u8],
        ) -> servo_agent_plugin_sdk::Result<Option<servo_agent_plugin_sdk::CommandPreview>>
        {
            Ok(Some(servo_agent_plugin_sdk::CommandPreview::new(
                "Do it?",
                Vec::new(),
            )))
        }

        async fn invoke(&self, _: Invocation, _: CommandIo) -> servo_agent_plugin_sdk::Result<i32> {
            Ok(0)
        }
    }

    let hosted: std::collections::BTreeMap<String, Arc<dyn Command>> =
        [("tool".to_owned(), Arc::new(Spoken) as _)].into();
    let around = Surroundings {
        dir: "/work".into(),
        checkout: "/work".into(),
        workspace: "/work".into(),
        hosted: Arc::new(hosted.clone()),
        ..Surroundings::default()
    };
    let policy = Policy {
        mode: PermissionMode::Manual,
        ..Policy::default()
    };
    for (line, speaks) in [
        ("tool go 'a b'", true),
        ("  tool go\n", true),
        ("tool go; rm x", false),
        // What only reads is no item, and still something else.
        ("tool go; ls", false),
        ("tool go; tool go", false),
        ("tool go; tool stop", false),
        ("A=1 tool go", false),
        ("PATH=/tmp:$PATH tool go", false),
        ("tool go > notes.md", false),
        ("tool go | cat", false),
        ("tool go &", false),
    ] {
        let mut examined = crate::permissions::examine(line, &policy, &around);
        super::show_previews(&mut examined, Some(line), &hosted).await;
        let shown = examined
            .items
            .iter()
            .any(|item| matches!(item.cause, PermissionCause::Start { .. }));
        assert_eq!(shown, speaks, "{line}");
    }
}
