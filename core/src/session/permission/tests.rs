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
use servo_agent_sdk::{
    ApprovalDecision, Capabilities, Denial, ExecChild, Executor, ExecutorInfo, ExitStatus,
    FileAccess, FileRule, Grant, PathGlob, PermissionAccess, Signal, SpawnSpec,
};
use tokio_util::sync::CancellationToken;

use crate::config::{CommandRule, GuardedFile, PermissionsConfig};
use crate::permissions::Permissions;
use crate::{
    Emitter, EventSink, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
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
    session_over(
        Arc::new(LocalExecutor::new()),
        commands,
        permissions,
        ApprovalReport::new(ApprovalPolicy::Never).with_asks(asks),
        log,
    )
}

fn session_over(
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
            &servo_agent_sdk::Contributions::default(),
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
            "`sleep 0` needs the owner's permission (permission mode manual), and nobody can \
             give it in this session. Nothing on the line ran"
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
            let (written, there) = tokio::sync::oneshot::channel();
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
            match entries {
                Entries::Written => {
                    written.send(()).expect("it is waited for");
                    None
                }
                Entries::Dropped => None,
                Entries::Held => Some(written),
            }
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

/// An answer the log could not take is no answer: nothing it allows may run.
#[tokio::test]
async fn nothing_runs_on_an_answer_the_log_does_not_hold() {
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

    fn spawn(&self, spec: SpawnSpec) -> servo_agent_sdk::Result<Box<dyn ExecChild>> {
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

    fn signal_group(&self, sig: Signal) -> servo_agent_sdk::Result<()> {
        self.inner.signal_group(sig)
    }

    async fn wait(&mut self) -> servo_agent_sdk::Result<ExitStatus> {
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
            results[0].1.contains("The owner allowed it")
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
    use servo_agent_sdk::{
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

        async fn invoke(&self, _: Invocation, _: CommandIo) -> servo_agent_sdk::Result<i32> {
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
