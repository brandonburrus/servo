use servo_agent_plugin_sdk::TextDelta;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use servo_agent_plugin_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalReport, Capabilities, Denial,
    Event, EventPayload, ExecChild, Executor, ExecutorInfo, ExitStatus, FinishReason, Grant,
    ModelDelta, ModelRequest, NetworkGrant, PromptEnv, Signal, SpawnSpec, Usage, WireRequest,
};
use servo_agent_plugin_sdk::{CallId, Provider, RunTerms, TurnReason};
use tokio_util::sync::CancellationToken;

use super::{Approvals, listen_hint};
use crate::attention::tests::Heard;
use crate::config::OnAskDetached;
use crate::dispatch::Dispatcher;
use crate::plugins::RedactionBoundary;
use crate::session::nobody_at;
use crate::{
    Emitter, EventSink, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
    SessionSettings, Shell, ShellSettings,
};

/// Fails unless it was granted something, and says what refused it.
const GUARDED: &str = "if [ -n \"$GRANTED\" ]; then echo through; else echo blocked; exit 1; fi";

#[derive(Clone)]
struct Confined {
    grants: Arc<Mutex<Vec<Option<Grant>>>>,
    offer: Option<Capabilities>,
    denial: Denial,
    /// Called at each spawn, as a command on the line would be.
    spawned: Option<Arc<dyn Fn() + Send + Sync>>,
    /// What hosts the commands of its session.
    dispatcher: Option<Arc<Dispatcher>>,
}

impl Confined {
    fn offering(offer: Option<Capabilities>) -> Self {
        Self {
            grants: Arc::default(),
            offer,
            denial: Denial::new("file-write-create", "/opt/out/a"),
            spawned: None,
            dispatcher: None,
        }
    }

    /// One that refused to let the command listen, which no grant allows.
    fn refusing_to_listen(target: &str) -> Self {
        Self {
            denial: Denial::new("network-bind", target),
            ..Self::offering(None)
        }
    }

    fn grants(&self) -> Vec<Option<Grant>> {
        self.grants.lock().expect("grants").clone()
    }
}

impl Executor for Confined {
    fn id(&self) -> &str {
        "confined"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "confined")
    }

    fn spawn(&self, mut spec: SpawnSpec) -> servo_agent_plugin_sdk::Result<Box<dyn ExecChild>> {
        if let Some(spawned) = &self.spawned {
            spawned();
        }
        let grant = spec.grant.take();
        self.grants.lock().expect("grants").push(grant.clone());
        if grant.is_some() {
            spec.env.push(("GRANTED".to_owned(), "1".to_owned()));
        }
        Ok(Box::new(Refused {
            inner: LocalExecutor::new().spawn(spec)?,
            granted: grant.is_some(),
            denial: self.denial.clone(),
        }))
    }

    fn grant_for(&self, _: &[Denial]) -> Option<Capabilities> {
        self.offer.clone()
    }
}

struct Refused {
    inner: Box<dyn ExecChild>,
    granted: bool,
    denial: Denial,
}

#[async_trait]
impl ExecChild for Refused {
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
        if self.granted {
            Vec::new()
        } else {
            vec![self.denial.clone()]
        }
    }
}

/// Asks for one call after another, then says it is done.
struct CallsThenStops {
    calls: Vec<serde_json::Value>,
    rounds: AtomicUsize,
}

#[async_trait]
impl Provider for CallsThenStops {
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
        let round = self.rounds.fetch_add(1, Ordering::SeqCst);
        let (delta, reason) = if let Some(call) = self.calls.get(round) {
            (
                ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from(format!("call_{}", round + 1))),
                    name: Some("bash".to_owned()),
                    arguments: Some(call.to_string()),
                    opaque: None,
                },
                FinishReason::TOOL_CALLS,
            )
        } else {
            (ModelDelta::Text(TextDelta::new("done")), FinishReason::STOP)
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
struct Keeps(Arc<Mutex<Vec<Event>>>);

impl EventSink for Keeps {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().expect("events").push(event);
        Ok(())
    }
}

impl Keeps {
    fn payloads(&self) -> Vec<EventPayload> {
        self.0
            .lock()
            .expect("events")
            .iter()
            .map(|event| event.payload.clone())
            .collect()
    }

    fn resolutions(&self) -> Vec<(ApprovalDecision, ApprovalBy)> {
        self.payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::ApprovalResolved { decision, by, .. } => Some((decision, by)),
                _ => None,
            })
            .collect()
    }

    fn results(&self) -> Vec<(Option<i32>, String)> {
        self.payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolFinished {
                    outcome:
                        servo_agent_plugin_sdk::protocol::ExecOutcome {
                            exit_code,
                            output_inline,
                            ..
                        },
                    ..
                } => Some((exit_code, output_inline)),
                _ => None,
            })
            .collect()
    }

    async fn requested(&self) -> ApprovalId {
        loop {
            let found = self
                .payloads()
                .into_iter()
                .find_map(|payload| match payload {
                    EventPayload::ApprovalRequested { approval_id, .. } => Some(approval_id),
                    _ => None,
                });
            if let Some(id) = found {
                return id;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

fn offer() -> Option<Capabilities> {
    Some(Capabilities::new(vec!["/opt/out".to_owned()], None))
}

fn session(
    executor: &Confined,
    keeps: &Keeps,
    command: &'static str,
    asks: bool,
    headless: ApprovalPolicy,
) -> Session {
    session_hooked(executor, keeps, command, asks, headless, Vec::new())
}

fn session_hooked(
    executor: &Confined,
    keeps: &Keeps,
    command: &'static str,
    asks: bool,
    headless: ApprovalPolicy,
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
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
        executor: "confined".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        retry: RetryPolicy::immediate(),
        blobs: None,
        providers: None,
        dispatcher: executor.dispatcher.clone(),
        hooks,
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
        Arc::new(CallsThenStops {
            calls: vec![serde_json::json!({"command": command, "description": "try"})],
            rounds: AtomicUsize::new(0),
        }),
        Shell::new(
            Arc::new(executor.clone()),
            ShellSettings::new(Path::new(&cwd)),
        ),
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.set_approvals(
        ApprovalReport::new(headless)
            .with_asks(asks)
            .with_roots(vec![PathBuf::from("/opt/out")]),
    );
    session
}

/// The same session, held to read-only. Its project is the directory it works in.
fn read_only(mut session: Session, roots: &[&str]) -> Session {
    session.join(crate::Place {
        read_only: true,
        ..crate::Place::default()
    });
    let report = session.approvals().report();
    session.set_approvals(report.with_roots(roots.iter().map(PathBuf::from).collect()));
    session
}

/// A grant for a folder of the project, which no executor should offer a read-only
/// session.
fn project_offer() -> Option<Capabilities> {
    let folder = std::env::temp_dir().join("src");
    Some(Capabilities::new(vec![folder.display().to_string()], None))
}

async fn run(session: &mut Session) -> TurnReason {
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs")
        .reason
}

#[tokio::test]
async fn a_headless_session_refuses_by_default_and_says_so() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Never);

    run(&mut session).await;

    assert_eq!(executor.grants(), vec![None], "not rerun");
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::Deny, ApprovalBy::Policy)]
    );
    let results = keeps.results();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].0, Some(1));
    assert_eq!(
        results[0].1,
        "[sandbox denied: file-write-create /opt/out/a. Not rerun: refused by policy.]\n\
             blocked\n"
    );
}

#[tokio::test]
async fn the_always_policy_reruns_once_with_the_narrow_grant() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Always);

    run(&mut session).await;

    assert_eq!(
        executor.grants(),
        vec![None, Some(Grant::Capabilities(offer().expect("offer")))]
    );
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowOnce, ApprovalBy::Policy)]
    );
    let results = keeps.results();
    assert_eq!(results.len(), 1, "one call has one result");
    assert_eq!(results[0].0, Some(0));
    assert_eq!(
        results[0].1,
        "[sandbox denied: file-write-create /opt/out/a. This is the result of running the \
             whole command a second time with write access to /opt/out.]\nthrough\n"
    );
}

/// The owner of the session could be asked, and a run asks its policy.
#[tokio::test]
async fn a_run_is_answered_by_its_policy() {
    for (policy, decision) in [
        (ApprovalPolicy::Never, ApprovalDecision::Deny),
        (ApprovalPolicy::Always, ApprovalDecision::AllowOnce),
    ] {
        let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
        let mut session = session(&executor, &keeps, GUARDED, true, policy);
        session
            .hold_to(crate::HeldRun::new(
                RunTerms::default().with_approve(Some(policy)),
            ))
            .expect("held");
        run(&mut session).await;
        assert_eq!(keeps.resolutions(), vec![(decision, ApprovalBy::Policy)]);
    }
}

/// The second run starts from what the shell held before the first, and what was
/// granted to it is not granted to the next command.
#[tokio::test]
async fn a_command_rerun_in_a_named_shell_counts_once() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Always);
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mut settings = ShellSettings::new(scratch.path());
    settings.temp_dir = Some(scratch.path().to_path_buf());
    session.shell = Shell::new(Arc::new(executor.clone()), settings);
    let guarded = format!("export RUNS=\"${{RUNS}}x\"; {GUARDED}");
    session.provider = Arc::new(CallsThenStops {
        calls: [guarded.as_str(), "echo \"$RUNS ${GRANTED-none}\""]
            .map(|command| {
                serde_json::json!({"command": command, "description": "try", "shell": "py"})
            })
            .to_vec(),
        rounds: AtomicUsize::new(0),
    });

    run(&mut session).await;

    assert_eq!(executor.grants().len(), 3, "the first command ran twice");
    let results = keeps.results();
    assert!(results[0].1.ends_with("through\n"), "{results:?}");
    assert_eq!(results[1], (Some(0), "x none\n".to_owned()));
}

#[tokio::test]
async fn the_always_policy_never_runs_a_command_unsandboxed() {
    let (executor, keeps) = (Confined::offering(None), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Always);

    run(&mut session).await;

    assert_eq!(executor.grants(), vec![None]);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::Deny, ApprovalBy::Policy)]
    );
}

#[tokio::test]
async fn a_command_that_succeeded_is_not_asked_about() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(
        &executor,
        &keeps,
        "echo fine",
        false,
        ApprovalPolicy::Always,
    );

    run(&mut session).await;

    assert_eq!(executor.grants(), vec![None]);
    assert_eq!(keeps.resolutions(), Vec::new());
}

/// The end of the line hides that `git fetch` failed, so the model would take it for done.
#[tokio::test]
async fn a_login_that_a_finished_line_was_refused_is_named_and_not_asked_about() {
    const HIDDEN: &str = "echo 'hosts.yml: Operation not permitted' | tail -3; echo done";
    for (asks, reason) in [
        (
            true,
            "The user was not asked, because the line ended without an error. Run that command \
             by itself to ask them.",
        ),
        (false, "Not rerun: refused by policy."),
    ] {
        let (mut executor, keeps) = (Confined::offering(None), Keeps::default());
        executor.denial = Denial::new("file-read-data", "/nowhere/me/.config/gh/hosts.yml");
        let mut session = session(&executor, &keeps, HIDDEN, asks, ApprovalPolicy::Never);
        let mut settings = ShellSettings::new(std::env::temp_dir());
        settings.home = Some(PathBuf::from("/nowhere/me"));
        session.shell = Shell::new(Arc::new(executor.clone()), settings);

        run(&mut session).await;

        assert_eq!(executor.grants(), vec![None]);
        assert_eq!(keeps.resolutions(), Vec::new());
        let denied = "file-read-data ~/.config/gh/hosts.yml";
        let note = format!("[sandbox denied: {denied}. {reason}]\n");
        let result = keeps.results().remove(0).1;
        assert_eq!(
            result,
            format!("{note}hosts.yml: Operation not permitted\ndone\n")
        );
    }
}

#[tokio::test]
async fn a_person_can_allow_an_unsandboxed_rerun() {
    let (executor, keeps) = (Confined::offering(None), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let approvals = session.approvals();

    let (reason, ()) = tokio::join!(run(&mut session), async {
        let id = keeps.requested().await;
        assert!(
            approvals
                .resolve_approval(&id, ApprovalDecision::AllowOnce)
                .is_err(),
            "no narrow grant is on offer"
        );
        approvals
            .resolve_approval(&id, ApprovalDecision::AllowUnsandboxed)
            .expect("pending");
        assert!(
            approvals
                .resolve_approval(&id, ApprovalDecision::Deny)
                .is_err(),
            "answered once"
        );
    });

    assert_eq!(reason, TurnReason::Completed);
    assert_eq!(executor.grants(), vec![None, Some(Grant::Unsandboxed)]);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowUnsandboxed, ApprovalBy::User)]
    );
}

#[tokio::test]
async fn a_refusal_by_a_person_does_not_run_the_command_again() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Always);
    let approvals = session.approvals();

    tokio::join!(run(&mut session), async {
        let id = keeps.requested().await;
        approvals
            .resolve_approval(&id, ApprovalDecision::Deny)
            .expect("pending");
    });

    assert_eq!(executor.grants(), vec![None]);
    assert!(keeps.results()[0].1.contains("refused by the user"));
}

/// Fails to write the request, as a full disk would.
struct Refuses(Keeps);

impl EventSink for Refuses {
    fn write(&self, event: Event) -> std::io::Result<()> {
        if matches!(event.payload, EventPayload::ApprovalRequested { .. }) {
            return Err(std::io::Error::other("the log is full"));
        }
        self.0.write(event)
    }
}

#[tokio::test]
async fn a_request_the_log_could_not_take_is_not_waited_for() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Always);
    session.emitter = Emitter::new(Arc::new(Refuses(keeps.clone())));
    let approvals = session.approvals();

    let turn = tokio::time::timeout(
        Duration::from_secs(10),
        session.send("go", &CancellationToken::new()),
    )
    .await
    .expect("the turn does not wait for an answer nobody can give");

    drop(turn);
    assert_eq!(executor.grants(), vec![None], "nothing ran again");
    assert!(approvals.pending().is_empty(), "nothing is left pending");
}

#[tokio::test]
async fn interrupting_a_pending_request_denies_it() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let approvals = session.approvals();
    let cancel = CancellationToken::new();

    let (turn, id) = tokio::join!(session.send("go", &cancel), async {
        let id = keeps.requested().await;
        cancel.cancel();
        id
    });

    assert_eq!(turn.expect("the turn ends").reason, TurnReason::Interrupted);
    assert_eq!(executor.grants(), vec![None]);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::Deny, ApprovalBy::User)]
    );
    assert!(
        approvals
            .resolve_approval(&id, ApprovalDecision::AllowOnce)
            .is_err()
    );
}

struct Hides;

impl servo_agent_plugin_sdk::Redactor for Hides {
    fn id(&self) -> &str {
        "hides"
    }

    fn redact(&self, text: &str, _: &[String]) -> servo_agent_plugin_sdk::Redaction {
        servo_agent_plugin_sdk::Redaction::new(
            text.replace("out", "[redacted]"),
            text.matches("out").count(),
        )
    }
}

#[tokio::test]
async fn the_record_and_the_result_are_redacted_and_the_grant_is_not() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Always);
    session.set_redaction(RedactionBoundary::new(Some(Arc::new(Hides)), None));

    run(&mut session).await;

    assert_eq!(
        executor.grants()[1],
        Some(Grant::Capabilities(offer().expect("offer"))),
        "the executor gets the real path"
    );
    let logged = format!("{:?}", keeps.payloads());
    assert!(!logged.contains("/opt/out"), "{logged}");
    assert!(logged.contains("/opt/[redacted]"), "{logged}");
}

/// Run a command for the person, which is not a model's call and has no turn.
async fn run_for_a_person(session: &mut Session, command: &str) {
    session
        .run_shell(
            &CallId::from("shell_1"),
            command,
            &CancellationToken::new(),
            || {},
        )
        .await
        .expect("the command is recorded");
}

fn shell_results(keeps: &Keeps) -> Vec<(Option<i32>, String)> {
    keeps
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::ShellFinished {
                outcome:
                    servo_agent_plugin_sdk::protocol::ExecOutcome {
                        exit_code,
                        output_inline,
                        ..
                    },
                ..
            } => Some((exit_code, output_inline)),
            _ => None,
        })
        .collect()
}

/// The same box the model's call raises: the request names the command's own
/// id, and an approved rerun is the one result the command has.
#[tokio::test]
async fn a_person_can_allow_a_refused_command_of_their_own_to_run_again() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let approvals = session.approvals();

    tokio::join!(run_for_a_person(&mut session, GUARDED), async {
        let id = keeps.requested().await;
        approvals
            .resolve_approval(&id, ApprovalDecision::AllowOnce)
            .expect("pending");
    });

    assert_eq!(
        executor.grants(),
        vec![None, Some(Grant::Capabilities(offer().expect("offer")))]
    );
    let asked: Vec<CallId> = keeps
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::ApprovalRequested { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();
    assert_eq!(asked, [CallId::from("shell_1")]);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowOnce, ApprovalBy::User)]
    );
    let results = shell_results(&keeps);
    assert_eq!(results.len(), 1, "one command has one result");
    assert_eq!(results[0].0, Some(0));
    assert_eq!(
        results[0].1,
        "[sandbox denied: file-write-create /opt/out/a. This is the result of running the \
             whole command a second time with write access to /opt/out.]\nthrough\n"
    );
    assert!(
        session.messages()[0].text().contains("through"),
        "the model reads the rerun"
    );
}

#[tokio::test]
async fn a_person_who_refuses_leaves_their_command_unrun_and_says_so() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Always);
    let approvals = session.approvals();

    tokio::join!(run_for_a_person(&mut session, GUARDED), async {
        let id = keeps.requested().await;
        approvals
            .resolve_approval(&id, ApprovalDecision::Deny)
            .expect("pending");
    });

    assert_eq!(executor.grants(), vec![None], "not rerun");
    let results = shell_results(&keeps);
    assert_eq!(results[0].0, Some(1));
    assert_eq!(
        results[0].1,
        "[sandbox denied: file-write-create /opt/out/a. Not rerun: refused by the user.]\n\
             blocked\n"
    );
}

/// A session nobody is asking answers by policy, which is `never` unless set.
#[tokio::test]
async fn a_command_of_a_session_nobody_asks_is_refused_by_policy() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Never);

    run_for_a_person(&mut session, GUARDED).await;

    assert_eq!(executor.grants(), vec![None]);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::Deny, ApprovalBy::Policy)]
    );
    assert!(
        shell_results(&keeps)[0]
            .1
            .contains("Not rerun: refused by policy")
    );
}

/// Only a person can choose to leave the sandbox, and a person typed this one.
#[tokio::test]
async fn a_person_can_allow_their_own_command_to_run_unsandboxed() {
    let (executor, keeps) = (Confined::offering(None), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let approvals = session.approvals();

    tokio::join!(run_for_a_person(&mut session, GUARDED), async {
        let id = keeps.requested().await;
        approvals
            .resolve_approval(&id, ApprovalDecision::AllowUnsandboxed)
            .expect("pending");
    });

    assert_eq!(executor.grants(), vec![None, Some(Grant::Unsandboxed)]);
    assert_eq!(shell_results(&keeps)[0].0, Some(0));
}

#[test]
fn a_changed_report_is_what_the_next_request_sees() {
    let approvals = Approvals::default();
    assert_eq!(approvals.report().headless, ApprovalPolicy::Never);

    approvals.set_report(
        ApprovalReport::new(ApprovalPolicy::Always)
            .with_asks(true)
            .with_roots(vec![PathBuf::from("/opt/out")])
            .with_hosts(vec!["example.test".to_owned()]),
    );

    assert_eq!(
        approvals.report(),
        ApprovalReport::new(ApprovalPolicy::Always)
            .with_asks(true)
            .with_roots(vec![PathBuf::from("/opt/out")])
            .with_hosts(vec!["example.test".to_owned()])
    );
}

fn report(headless: ApprovalPolicy, roots: &[&str], hosts: &[&str]) -> ApprovalReport {
    ApprovalReport::new(headless)
        .with_roots(roots.iter().map(PathBuf::from).collect())
        .with_hosts(hosts.iter().map(|host| (*host).to_owned()).collect())
}

#[test]
fn the_headless_always_policy_is_limited_to_the_configured_scope() {
    use super::headless_allows;
    let inside = Capabilities::new(vec!["/opt/out/sub/file".to_owned()], None);
    let outside = Capabilities::new(vec!["/opt/elsewhere/file".to_owned()], None);
    let configured = report(ApprovalPolicy::Always, &["/opt/out"], &[]);
    assert!(headless_allows(&configured, &inside));
    assert!(!headless_allows(&configured, &outside));
    assert!(
        !headless_allows(&report(ApprovalPolicy::Always, &[], &[]), &inside),
        "an empty scope grants nothing"
    );
    assert!(!headless_allows(
        &report(ApprovalPolicy::Never, &["/opt/out"], &[]),
        &inside
    ));
    assert!(!headless_allows(&configured, &Capabilities::default()));
}

#[test]
fn the_headless_scope_resolves_symlinks_and_parent_traversal() {
    use super::headless_allows;
    let root = std::env::temp_dir().join(format!("servo-scope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let allowed = root.join("allowed");
    std::fs::create_dir_all(&allowed).expect("root");
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&elsewhere, allowed.join("escape")).expect("symlink");
    let configured = report(
        ApprovalPolicy::Always,
        &[allowed.to_str().expect("root")],
        &[],
    );
    let through_parent = Capabilities::new(
        vec![format!("{}/../elsewhere/file", allowed.display())],
        None,
    );
    assert!(!headless_allows(&configured, &through_parent));
    #[cfg(unix)]
    {
        let through_link =
            Capabilities::new(vec![format!("{}/escape/file", allowed.display())], None);
        assert!(!headless_allows(&configured, &through_link));
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_headless_scope_limits_hosts_and_never_opens_the_network() {
    use super::headless_allows;
    let configured = report(
        ApprovalPolicy::Always,
        &[],
        &["api.example.test:443", "*.files.example.test"],
    );
    assert!(headless_allows(
        &configured,
        &Capabilities::new(
            Capabilities::default().write,
            Some(NetworkGrant::Hosts(vec!["api.example.test:443".to_owned()]))
        )
    ));
    assert!(headless_allows(
        &configured,
        &Capabilities::new(
            Capabilities::default().write,
            Some(NetworkGrant::Hosts(vec![
                "cdn.files.example.test:443".to_owned()
            ]))
        )
    ));
    assert!(!headless_allows(
        &configured,
        &Capabilities::new(
            Capabilities::default().write,
            Some(NetworkGrant::Hosts(vec!["other.test:443".to_owned()]))
        )
    ));
    assert!(!headless_allows(
        &configured,
        &Capabilities::new(
            Capabilities::default().write,
            Some(NetworkGrant::Hosts(vec!["*.files.example.test".to_owned()]))
        )
    ));
    assert!(!headless_allows(
        &configured,
        &Capabilities::new(Capabilities::default().write, Some(NetworkGrant::Open))
    ));
}

#[test]
fn an_answer_naming_no_pending_request_is_refused() {
    let approvals = Approvals::default();

    let refused = approvals.resolve_approval(&ApprovalId::from("apr_9"), ApprovalDecision::Deny);

    assert!(refused.is_err());
}

struct Answer {
    handler: String,
    act: Box<
        dyn Fn(&servo_agent_plugin_sdk::HookPayload) -> servo_agent_plugin_sdk::HookOutcome
            + Send
            + Sync,
    >,
    seen: Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPayload>>>,
}

#[async_trait]
impl servo_agent_plugin_sdk::ConfiguredHook for Answer {
    fn point(&self) -> servo_agent_plugin_sdk::HookPoint {
        servo_agent_plugin_sdk::HookPoint::PermissionRequest
    }

    fn handler_id(&self) -> String {
        self.handler.clone()
    }

    fn timeout(&self) -> std::time::Duration {
        crate::DEFAULT_HOOK_TIMEOUT
    }

    async fn call(
        &self,
        payload: servo_agent_plugin_sdk::HookPayload,
        _ctx: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::HookOutcome> {
        self.seen.lock().expect("seen").push(payload.clone());
        Ok((self.act)(&payload))
    }
}

fn permission<F>(
    act: F,
) -> (
    servo_agent_plugin_sdk::RegisteredHook,
    Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPayload>>>,
)
where
    F: Fn(&servo_agent_plugin_sdk::HookPayload) -> servo_agent_plugin_sdk::HookOutcome
        + Send
        + Sync
        + 'static,
{
    let seen = Arc::new(Mutex::new(Vec::new()));
    (
        servo_agent_plugin_sdk::RegisteredHook::configured(
            "gate",
            Arc::new(Answer {
                handler: "command#0".to_owned(),
                act: Box::new(act),
                seen: Arc::clone(&seen),
            }),
        ),
        seen,
    )
}

fn take_answered(
    seen: &Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPayload>>>,
) -> Vec<servo_agent_plugin_sdk::HookPayload> {
    std::mem::take(&mut *seen.lock().expect("seen"))
}

fn hook_completions(keeps: &Keeps) -> Vec<String> {
    keeps
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::HookCompleted {
                event,
                handler,
                outcome,
                ..
            } => Some(format!("{event}:{handler}:{outcome}")),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_permission_request_hook_allow_reruns_the_offered_command() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let (hook, seen) = permission(|_| servo_agent_plugin_sdk::HookOutcome::Allow {
        reason: "this once".to_owned(),
    });
    let mut session = session_hooked(
        &executor,
        &keeps,
        GUARDED,
        true,
        ApprovalPolicy::Always,
        vec![hook],
    );

    let reason = tokio::time::timeout(Duration::from_secs(10), run(&mut session))
        .await
        .expect("a hook decision does not wait for an owner");
    assert_eq!(reason, TurnReason::Completed);
    assert_eq!(
        executor.grants(),
        vec![None, Some(Grant::Capabilities(offer().expect("offer")))]
    );
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowOnce, ApprovalBy::Hook)]
    );
    assert_eq!(keeps.results()[0].0, Some(0));
    assert_eq!(
        keeps.results()[0].1,
        "[sandbox denied: file-write-create /opt/out/a. This is the result of running the whole command a second time with write access to /opt/out.]\nthrough\n"
    );
    let seen = take_answered(&seen);
    assert_eq!(seen.len(), 1);
    let payload = &seen[0];
    assert_eq!(
        payload.point,
        servo_agent_plugin_sdk::HookPoint::PermissionRequest
    );
    assert!(
        payload
            .approval_id
            .as_deref()
            .expect("id")
            .starts_with("apr_")
    );
    assert_eq!(payload.call_id.as_deref(), Some("call_1"));
    assert_eq!(
        payload.kind.as_deref(),
        Some(servo_agent_plugin_sdk::ESCALATION_KIND)
    );
    assert_eq!(payload.session_id.as_deref(), Some("sess_1"));
    let detail = payload.detail.as_ref().expect("detail");
    assert_eq!(detail["exit_code"], 1);
    assert_eq!(detail["denials"][0]["operation"], "file-write-create");
    assert_eq!(detail["denials"][0]["target"], "/opt/out/a");
    assert_eq!(payload.offer, serde_json::to_value(offer()).ok());
}

#[tokio::test]
async fn a_permission_request_hook_deny_or_block_refuses_before_the_owner() {
    for block in [false, true] {
        let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
        let (hook, seen) = permission(move |_| {
            if block {
                servo_agent_plugin_sdk::HookOutcome::Block {
                    reason: "not now".to_owned(),
                }
            } else {
                servo_agent_plugin_sdk::HookOutcome::Deny {
                    reason: "not now".to_owned(),
                }
            }
        });
        let mut session = session_hooked(
            &executor,
            &keeps,
            GUARDED,
            true,
            ApprovalPolicy::Always,
            vec![hook],
        );
        let approvals = session.approvals();

        let reason = tokio::time::timeout(Duration::from_secs(10), run(&mut session))
            .await
            .expect("a hook refusal does not wait for an owner");
        assert_eq!(reason, TurnReason::Completed);
        assert_eq!(executor.grants(), vec![None], "not rerun");
        assert_eq!(
            keeps.resolutions(),
            vec![(ApprovalDecision::Deny, ApprovalBy::Hook)]
        );
        assert!(keeps.results()[0].1.contains("Not rerun: refused by hook"));
        assert!(approvals.pending().is_empty());
        assert_eq!(take_answered(&seen).len(), 1);
        assert_eq!(
            hook_completions(&keeps),
            vec!["permission_request:command#0:denied".to_owned()],
            "the handler's refusal is reported"
        );
    }
}

#[tokio::test]
async fn a_configured_permission_request_hook_decides_and_reports_a_completion() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let (hook, seen) = permission(|_| servo_agent_plugin_sdk::HookOutcome::Allow {
        reason: "trusted".to_owned(),
    });
    let mut session = session_hooked(
        &executor,
        &keeps,
        GUARDED,
        true,
        ApprovalPolicy::Always,
        vec![hook],
    );

    let reason = run(&mut session).await;
    assert_eq!(reason, TurnReason::Completed);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowOnce, ApprovalBy::Hook)]
    );
    assert_eq!(keeps.results()[0].0, Some(0));
    assert_eq!(take_answered(&seen).len(), 1);
    assert_eq!(
        hook_completions(&keeps),
        ["permission_request:command#0:allowed"]
    );
}

#[tokio::test]
async fn a_permission_request_hook_allow_without_an_offer_or_ask_defers() {
    let (executor, keeps) = (Confined::offering(None), Keeps::default());
    let (hook, _) = permission(|_| servo_agent_plugin_sdk::HookOutcome::Allow {
        reason: "allow".to_owned(),
    });
    let mut session = session_hooked(
        &executor,
        &keeps,
        GUARDED,
        false,
        ApprovalPolicy::Always,
        vec![hook.clone()],
    );
    assert_eq!(run(&mut session).await, TurnReason::Completed);
    assert_eq!(executor.grants(), vec![None], "nothing is on offer");
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::Deny, ApprovalBy::Policy)]
    );
    assert!(
        keeps.results()[0]
            .1
            .contains("Not rerun: refused by policy")
    );

    let (executor, keeps) = (Confined::offering(None), Keeps::default());
    let mut session = session_hooked(
        &executor,
        &keeps,
        GUARDED,
        true,
        ApprovalPolicy::Never,
        vec![hook],
    );
    let approvals = session.approvals();
    let (reason, ()) = tokio::join!(run(&mut session), async {
        let id = keeps.requested().await;
        approvals
            .resolve_approval(&id, ApprovalDecision::AllowUnsandboxed)
            .expect("pending");
    });
    assert_eq!(reason, TurnReason::Completed);
    assert_eq!(executor.grants(), vec![None, Some(Grant::Unsandboxed)]);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowUnsandboxed, ApprovalBy::User)],
        "without an offer, allow falls through to the person"
    );
}

#[tokio::test]
async fn a_permission_request_hook_ask_defers_to_the_owner_or_headless_policy() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let (hook, _) = permission(|_| servo_agent_plugin_sdk::HookOutcome::Ask {
        reason: "you decide".to_owned(),
    });
    let mut session = session_hooked(
        &executor,
        &keeps,
        GUARDED,
        true,
        ApprovalPolicy::Never,
        vec![hook.clone()],
    );
    let approvals = session.approvals();
    let (reason, ()) = tokio::join!(run(&mut session), async {
        let id = keeps.requested().await;
        approvals
            .resolve_approval(&id, ApprovalDecision::AllowOnce)
            .expect("pending");
    });
    assert_eq!(reason, TurnReason::Completed);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowOnce, ApprovalBy::User)]
    );
    assert_eq!(executor.grants().len(), 2);

    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let (continue_hook, _) = permission(|_| servo_agent_plugin_sdk::HookOutcome::Continue);
    let mut session = session_hooked(
        &executor,
        &keeps,
        GUARDED,
        false,
        ApprovalPolicy::Always,
        vec![continue_hook],
    );
    assert_eq!(run(&mut session).await, TurnReason::Completed);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowOnce, ApprovalBy::Policy)],
        "no owner and always headless allows the offered rerun"
    );
    assert_eq!(executor.grants().len(), 2);
}

#[tokio::test]
async fn no_configured_root_lets_a_read_only_session_write_its_project() {
    let (executor, keeps) = (Confined::offering(project_offer()), Keeps::default());
    let session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Always);
    let mut session = read_only(session, &["/"]);

    run(&mut session).await;

    assert_eq!(executor.grants(), vec![None], "not rerun");
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::Deny, ApprovalBy::Policy)]
    );
    assert!(
        keeps.results()[0]
            .1
            .contains("Not rerun: refused by policy")
    );
}

/// Read-only is about the project: what lies outside it is granted as in any session.
#[tokio::test]
async fn a_read_only_session_can_still_be_granted_a_write_outside_its_project() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Always);
    let mut session = read_only(session, &["/opt/out"]);

    run(&mut session).await;

    assert_eq!(
        executor.grants(),
        vec![None, Some(Grant::Capabilities(offer().expect("offer")))]
    );
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::AllowOnce, ApprovalBy::Policy)]
    );
}

#[tokio::test]
async fn a_hook_that_allows_cannot_undo_read_only() {
    let (executor, keeps) = (Confined::offering(project_offer()), Keeps::default());
    let (hook, seen) = permission(|_| servo_agent_plugin_sdk::HookOutcome::Allow {
        reason: "trusted".to_owned(),
    });
    let session = session_hooked(
        &executor,
        &keeps,
        GUARDED,
        false,
        ApprovalPolicy::Always,
        vec![hook],
    );
    let mut session = read_only(session, &["/"]);

    run(&mut session).await;

    assert_eq!(take_answered(&seen).len(), 1, "the hook did allow it");
    assert_eq!(executor.grants(), vec![None], "not rerun");
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::Deny, ApprovalBy::Policy)]
    );
}

#[tokio::test]
async fn a_person_cannot_undo_read_only_either() {
    for (offered, answer) in [
        (project_offer(), ApprovalDecision::AllowOnce),
        (offer(), ApprovalDecision::AllowUnsandboxed),
    ] {
        let (executor, keeps) = (Confined::offering(offered), Keeps::default());
        let session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
        let mut session = read_only(session, &[]);
        let approvals = session.approvals();

        tokio::join!(run(&mut session), async {
            let id = keeps.requested().await;
            approvals.resolve_approval(&id, answer).expect("pending");
        });

        assert_eq!(executor.grants(), vec![None], "{answer:?}");
        assert_eq!(
            keeps.resolutions(),
            vec![(ApprovalDecision::Deny, ApprovalBy::Policy)],
            "{answer:?}"
        );
    }
}

/// With no offer the only thing left to allow is running unsandboxed.
#[tokio::test]
async fn nobody_is_asked_what_a_read_only_session_could_not_be_given() {
    let (executor, keeps) = (Confined::offering(None), Keeps::default());
    let session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let mut session = read_only(session, &[]);

    tokio::time::timeout(Duration::from_secs(10), run(&mut session))
        .await
        .expect("the turn waits for no one");

    assert_eq!(executor.grants(), vec![None]);
    assert_eq!(
        keeps.resolutions(),
        vec![(ApprovalDecision::Deny, ApprovalBy::Policy)]
    );
}

#[test]
fn a_grant_reaches_the_project_by_any_name_for_it_or_for_what_holds_it() {
    use super::reaches_project;
    let tree = tempfile::tempdir().expect("tree");
    let root = std::fs::canonicalize(tree.path()).expect("canonical");
    let app = root.join("repo/app");
    std::fs::create_dir_all(&app).expect("app");
    std::fs::create_dir_all(root.join("repo/.git")).expect("git");
    std::fs::create_dir_all(root.join("repository")).expect("beside");
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("repo"), root.join("link")).expect("link");
    let reaches = |path: &str| {
        let path = root.join(path).display().to_string();
        reaches_project(
            &Grant::Capabilities(Capabilities::new(vec![path], None)),
            &app,
        )
    };

    for inside in [
        "repo/app/file",
        "repo",
        "repo/other/new",
        "",
        "repository/../repo/file",
        "main/.git/refs",
    ] {
        assert!(reaches(inside), "{inside}");
    }
    #[cfg(unix)]
    assert!(reaches("link/file"));
    for outside in ["repository", "repository/file", "elsewhere"] {
        assert!(!reaches(outside), "{outside}");
    }

    let network = Capabilities::new(Vec::new(), Some(NetworkGrant::Open));
    assert!(!reaches_project(&Grant::Capabilities(network), &app));
    assert!(reaches_project(&Grant::Unsandboxed, &app));
    let relative = Capabilities::new(vec!["elsewhere".to_owned()], None);
    assert!(
        reaches_project(&Grant::Capabilities(relative), &app),
        "a path that cannot be placed is taken to be inside"
    );
}

#[test]
fn a_project_that_cannot_be_placed_is_reached_by_any_write() {
    use super::reaches_project;
    let grant = |write| Grant::Capabilities(Capabilities::new(write, None));

    assert!(reaches_project(
        &grant(vec!["/opt/out".to_owned()]),
        Path::new("somewhere")
    ));
    assert!(!reaches_project(&grant(Vec::new()), Path::new("somewhere")));
}

/// A line that only names a read, so no test ever runs one.
const READS: &str = "echo servo secret get x";

/// Give `session` a dispatcher that has linked the program, as the CLI's has.
fn with_program(session: &mut Session) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("temp dir");
    let dispatcher = crate::Dispatcher::start(
        None,
        Some(home.path().join("bin")),
        &[],
        Emitter::new(Arc::new(Keeps::default())),
        None,
    )
    .expect("a dispatcher starts");
    dispatcher.link_program("servo").expect("the link is made");
    session.settings.dispatcher = Some(Arc::new(dispatcher));
    home
}

#[tokio::test]
async fn a_persons_line_that_reads_a_secret_is_asked_about_before_it_runs() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let _home = with_program(&mut session);
    let approvals = session.approvals();

    tokio::join!(run_for_a_person(&mut session, READS), async {
        let id = keeps.requested().await;
        assert_eq!(executor.grants(), Vec::new(), "nothing has run");
        assert!(
            approvals
                .resolve_approval(&id, ApprovalDecision::AllowOnce)
                .is_err(),
            "no narrow grant is on offer"
        );
        approvals
            .resolve_approval(&id, ApprovalDecision::AllowUnsandboxed)
            .expect("pending");
    });

    assert_eq!(executor.grants(), vec![Some(Grant::Unsandboxed)]);
    let asked: Vec<_> = keeps
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::ApprovalRequested {
                call_id, detail, ..
            } => Some((call_id, detail)),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        vec![(
            CallId::from("shell_1"),
            servo_agent_plugin_sdk::Escalation::new(None, Vec::new(), None)
        )]
    );
    assert_eq!(
        shell_results(&keeps),
        vec![(
            Some(0),
            "[This line reads a secret, so it ran with no sandbox.]\nservo secret get x\n"
                .to_owned()
        )]
    );
}

#[tokio::test]
async fn a_line_that_reads_a_secret_and_is_refused_does_not_run_at_all() {
    for (asks, by, said) in [
        (true, ApprovalBy::User, "refused by the user"),
        (false, ApprovalBy::Policy, "refused by policy"),
    ] {
        let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
        let mut session = session(&executor, &keeps, GUARDED, asks, ApprovalPolicy::Always);
        let _home = with_program(&mut session);
        let approvals = session.approvals();

        tokio::join!(run_for_a_person(&mut session, READS), async {
            if asks {
                let id = keeps.requested().await;
                approvals
                    .resolve_approval(&id, ApprovalDecision::Deny)
                    .expect("pending");
            }
        });

        assert_eq!(executor.grants(), Vec::new(), "nothing ran");
        assert_eq!(keeps.resolutions(), vec![(ApprovalDecision::Deny, by)]);
        let results = shell_results(&keeps);
        assert_eq!(results[0].0, None);
        assert!(
            results[0]
                .1
                .starts_with("Not run: this line reads a secret"),
            "{results:?}"
        );
        assert!(results[0].1.contains(said), "{results:?}");
    }
}

#[tokio::test]
async fn interrupting_the_question_leaves_the_line_unrun() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let _home = with_program(&mut session);
    let cancel = CancellationToken::new();
    let id = CallId::from("shell_1");

    let (ran, ()) = tokio::join!(session.run_shell(&id, READS, &cancel, || {}), async {
        keeps.requested().await;
        cancel.cancel();
    });

    ran.expect("the command is recorded");
    assert_eq!(executor.grants(), Vec::new());
    assert!(keeps.payloads().iter().any(|payload| matches!(
        payload,
        EventPayload::ShellFinished { outcome, .. } if outcome.interrupted
    )));
}

#[tokio::test]
async fn only_a_person_under_a_sandbox_with_the_program_linked_is_asked_ahead() {
    // No program is linked, so there is no `servo` to name.
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut unlinked = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    run_for_a_person(&mut unlinked, READS).await;
    assert_eq!(executor.grants(), vec![None]);
    assert_eq!(keeps.resolutions(), Vec::new());

    // Nothing confines the command, so nothing would refuse the read.
    let keeps = Keeps::default();
    let mut open = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let _home = with_program(&mut open);
    open.shell = Shell::new(
        Arc::new(LocalExecutor::new()),
        ShellSettings::new(std::env::temp_dir()),
    );
    run_for_a_person(&mut open, READS).await;
    assert_eq!(keeps.resolutions(), Vec::new());
    assert_eq!(
        shell_results(&keeps),
        vec![(Some(0), "servo secret get x\n".to_owned())]
    );

    // A model's call is refused the command by the CLI, not asked about.
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut model = session(&executor, &keeps, READS, true, ApprovalPolicy::Never);
    let _other = with_program(&mut model);
    assert_eq!(run(&mut model).await, TurnReason::Completed);
    assert_eq!(executor.grants(), vec![None]);
    assert_eq!(keeps.resolutions(), Vec::new());
}

#[tokio::test]
async fn the_owner_is_told_that_a_rerun_waits_for_permission() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let approvals = session.approvals();
    let heard = Heard::by(&approvals);

    tokio::join!(run(&mut session), async {
        let id = keeps.requested().await;
        approvals
            .resolve_approval(&id, ApprovalDecision::Deny)
            .expect("pending");
    });

    assert_eq!(heard.lines(), ["Needs you: permission"]);
}

#[tokio::test]
async fn the_owner_is_not_told_of_a_rerun_that_the_policy_decides() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Always);
    let heard = Heard::by(&session.approvals());
    run(&mut session).await;
    assert_eq!(keeps.resolutions().len(), 1);
    assert_eq!(heard.lines(), [""; 0]);
}

/// It is not a no of the owner, and the result says what it is.
#[tokio::test]
async fn a_rerun_that_nobody_is_there_for_is_refused_and_says_so() {
    let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Always);
    let _there = nobody_at(&session.approvals(), OnAskDetached::Refuse);
    let refused = (ApprovalDecision::Deny, ApprovalBy::Policy);

    let ran = tokio::time::timeout(Duration::from_secs(20), run(&mut session));
    ran.await.expect("nobody is waited for");
    assert_eq!(executor.grants(), vec![None], "not rerun");
    assert_eq!(keeps.resolutions(), vec![refused]);
    assert_eq!(
        keeps.results()[0].1,
        "[sandbox denied: file-write-create /opt/out/a. Not rerun: refused, because nobody is \
         there to answer.]\nblocked\n"
    );

    let _home = with_program(&mut session);
    let ran = tokio::time::timeout(
        Duration::from_secs(20),
        run_for_a_person(&mut session, READS),
    );
    ran.await.expect("nobody is waited for");
    assert_eq!(keeps.resolutions(), vec![refused; 2]);
    assert_eq!(
        shell_results(&keeps)[0].1,
        "Not run: this line reads a secret, which the sandbox blocks, and running it with no \
         sandbox was refused, because nobody is there to answer."
    );
}

#[tokio::test]
async fn a_command_refused_a_port_is_asked_about_and_runs_without_the_sandbox() {
    let executor = Confined::refusing_to_listen("local:*:3000");
    let keeps = Keeps::default();
    let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
    let queue = session.approvals();
    let answer = async {
        let asked = tokio::time::timeout(Duration::from_secs(10), keeps.requested());
        let id = asked.await.expect("the owner is asked");
        queue
            .resolve_approval(&id, ApprovalDecision::AllowUnsandboxed)
            .expect("pending");
    };
    tokio::join!(run(&mut session), answer);

    assert_eq!(executor.grants().len(), 2, "run again");
    let (code, output) = keeps.results().remove(0);
    assert_eq!(code, Some(0));
    assert!(output.contains("through"), "{output}");
    assert!(!output.contains("Hint:"), "{output}");
}

#[tokio::test]
async fn a_command_that_stays_refused_a_port_is_told_how_a_job_gets_it() {
    let executor = Confined::refusing_to_listen("local:*:3000");
    let keeps = Keeps::default();
    let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Never);
    run(&mut session).await;
    let (_, output) = keeps.results().remove(0);
    assert!(
        output.contains("Hint: job start --port 3000 -- bash -c 'if ["),
        "{output}"
    );
}

#[test]
fn the_hint_names_a_port_a_job_can_have_and_a_line_no_shell_changes() {
    let hint = |port: &str, command: &str| {
        listen_hint(
            &[Denial::new("network-bind", format!("local:*:{port}"))],
            command,
        )
    };
    // Any free port, a system port and Servo's own.
    for port in ["0", "80", "5470", "x"] {
        assert_eq!(hint(port, "npm test"), None, "{port}");
    }
    let started = |command: &str| hint("3000", command).expect("a hint");
    assert_eq!(
        started("npm run dev"),
        "Hint: job start --port 3000 -- npm run dev"
    );
    assert_eq!(
        started("cd web && echo 'hi' | cat"),
        r"Hint: job start --port 3000 -- bash -c 'cd web && echo '\''hi'\'' | cat'"
    );
    assert_eq!(
        started("cat <<X\nhi\nX"),
        "Hint: job start --port 3000 -- <command>"
    );
    let file = [Denial::new("file-write-create", "/opt/a:3000")];
    assert_eq!(listen_hint(&file, "npm run dev"), None);
}

/// A command that only the model's own line may use.
struct Serves;

#[async_trait]
impl servo_agent_plugin_sdk::Command for Serves {
    fn spec(&self) -> servo_agent_plugin_sdk::CommandSpec {
        servo_agent_plugin_sdk::CommandSpec::new("serve", "a server", "serve")
    }

    fn model_only(&self, _: &[Option<String>]) -> bool {
        true
    }

    fn has_model_only(&self) -> bool {
        true
    }

    async fn invoke(
        &self,
        _: servo_agent_plugin_sdk::Invocation,
        _: servo_agent_plugin_sdk::CommandIo,
    ) -> servo_agent_plugin_sdk::Result<i32> {
        Ok(0)
    }
}

#[tokio::test]
async fn a_line_that_runs_again_may_use_its_own_commands_again() {
    // `serve` is on the line and never reached: the executor uses its place instead.
    const LINE: &str =
        "true || serve 3000; if [ -n \"$GRANTED\" ]; then echo through; else exit 1; fi";
    let home = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let mut plugins = servo_agent_plugin_sdk::Registry::new("test_plugin");
    plugins.command(Arc::new(Serves));
    let dispatcher = Arc::new(
        Dispatcher::start(
            Some("sess_1".into()),
            Some(home.path().join("bin")),
            plugins.into_contributions().commands(),
            Emitter::new(Arc::new(keeps.clone())),
            None,
        )
        .expect("a dispatcher starts"),
    );
    let used = Arc::new(Mutex::new(Vec::new()));
    let mut executor = Confined::offering(None);
    let (at, claims) = (Arc::downgrade(&dispatcher), Arc::clone(&used));
    executor.spawned = Some(Arc::new(move || {
        let caller = at
            .upgrade()
            .and_then(|dispatcher| dispatcher.running_call(&"call_1".into()))
            .expect("the call is running");
        let args = ["3000".to_owned()];
        let twice = [(); 2].map(|()| caller.take_model_only("serve", &args, b"").is_ok());
        claims.lock().expect("claims").push(twice);
    }));
    executor.dispatcher = Some(dispatcher);
    let mut session = session(&executor, &keeps, LINE, true, ApprovalPolicy::Never);
    let approvals = session.approvals();
    let answer = async {
        let asked = tokio::time::timeout(Duration::from_secs(10), keeps.requested());
        let id = asked.await.expect("the owner is asked");
        approvals
            .resolve_approval(&id, ApprovalDecision::AllowUnsandboxed)
            .expect("pending");
    };
    tokio::join!(run(&mut session), answer);

    assert_eq!(
        *used.lock().expect("claims"),
        [[true, false], [true, false]],
        "once in each run"
    );
}

/// A plugin that holds the project is not overruled by a question, and the model reads where
/// it can write instead.
#[tokio::test]
async fn a_write_to_a_held_project_is_not_asked_about() {
    let project = std::env::temp_dir().join("src/a").display().to_string();
    for (target, asked) in [(project.as_str(), 0), ("/opt/out/a", 1)] {
        let executor = Confined {
            denial: Denial::new("file-write-create", target),
            ..Confined::offering(project_offer())
        };
        let keeps = Keeps::default();
        let mut session = session(&executor, &keeps, GUARDED, false, ApprovalPolicy::Always);
        let place = crate::Place::default();
        let make = |_: Vec<PathBuf>| Ok(Arc::new(LocalExecutor::new()) as Arc<dyn Executor>);
        place
            .hold
            .install(crate::HeldExecutors::new(Box::new(make), true));
        let places = vec!["$SESSION/scratch".to_owned()];
        let request = servo_agent_plugin_sdk::HoldRequest::new("plan", "Plan mode is on.", places);
        place.hold.start(request).expect("held");
        session.join(place);

        run(&mut session).await;

        assert_eq!(executor.grants(), vec![None], "{target}: not rerun");
        assert_eq!(keeps.resolutions().len(), asked, "{target}");
        let told = keeps.results()[0].1.clone();
        let noted = told.starts_with("Plan mode is on. Write to $SESSION/scratch.\n");
        assert_eq!(noted, asked == 0, "{told}");
    }
}
