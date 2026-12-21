//! Asking to run a command again after the sandbox refused it.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use servo_agent_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalReport, CallId, Capabilities,
    Denial, ESCALATION_KIND, Error, Escalation, EventPayload, Grant, HostPort, NetworkGrant,
    Result,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::Session;
use crate::shell::{Outcome, OutputTap, ShellCall, ShellError};

/// The refusals named in a result, at most.
const NAMED_DENIALS: usize = 5;

struct Pending {
    /// Whether a narrow grant was offered, without which `allow_once` means
    /// nothing.
    offered: bool,
    answer: oneshot::Sender<ApprovalDecision>,
}

/// The requests a session is waiting on, shared with the handle that answers
/// them.
pub(crate) struct Approvals {
    report: Mutex<ApprovalReport>,
    pending: Mutex<HashMap<ApprovalId, Pending>>,
}

/// A session nobody configured asks no one and refuses.
impl Default for Approvals {
    fn default() -> Self {
        Self::new(ApprovalReport {
            asks: false,
            headless: ApprovalPolicy::Never,
            roots: Vec::new(),
            hosts: Vec::new(),
        })
    }
}

impl Approvals {
    pub(crate) fn new(report: ApprovalReport) -> Self {
        Self {
            report: Mutex::new(report),
            pending: Mutex::default(),
        }
    }

    /// Who answers.
    pub(crate) fn report(&self) -> ApprovalReport {
        self.report
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Change who answers, for the requests that come after.
    pub(crate) fn set_report(&self, report: ApprovalReport) {
        *self.report.lock().unwrap_or_else(PoisonError::into_inner) = report;
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, HashMap<ApprovalId, Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_for(&self, id: ApprovalId, offered: bool) -> oneshot::Receiver<ApprovalDecision> {
        let (answer, receiver) = oneshot::channel();
        self.pending().insert(id, Pending { offered, answer });
        receiver
    }

    fn forget(&self, id: &ApprovalId) {
        self.pending().remove(id);
    }

    /// Answer the request named `id`, and only that one.
    pub(crate) fn resolve(&self, id: &ApprovalId, decision: ApprovalDecision) -> Result<()> {
        let mut pending = self.pending();
        let Some(offered) = pending.get(id).map(|request| request.offered) else {
            return Err(Error::Invalid(format!("no approval {id} is pending")));
        };
        if decision == ApprovalDecision::AllowOnce && !offered {
            return Err(Error::Invalid(format!(
                "approval {id} offers no narrow grant"
            )));
        }
        if let Some(request) = pending.remove(id) {
            // The waiting turn may have just been cancelled.
            let _ = request.answer.send(decision);
        }
        Ok(())
    }
}

/// Whether the headless `always` policy covers everything `offer` asks for.
///
/// Writes must stay inside the user's configured roots and hosts must be named
/// by the configured host rules. An empty scope covers nothing, and an open
/// network is never auto-granted.
fn headless_allows(report: &ApprovalReport, offer: &Capabilities) -> bool {
    if report.headless != ApprovalPolicy::Always || offer.is_empty() {
        return false;
    }
    if !offer
        .write
        .iter()
        .all(|path| write_within_roots(path, &report.roots))
    {
        return false;
    }
    match &offer.network {
        None => true,
        Some(NetworkGrant::Open) => false,
        Some(NetworkGrant::Hosts(hosts)) => {
            !hosts.is_empty()
                && hosts
                    .iter()
                    .all(|host| host_within_scope(host, &report.hosts))
        }
    }
}

fn write_within_roots(path: &str, roots: &[PathBuf]) -> bool {
    let Some(target) = resolve_for_scope(Path::new(path)) else {
        return false;
    };
    roots
        .iter()
        .any(|root| resolve_for_scope(root).is_some_and(|root| target.starts_with(root)))
}

fn resolve_for_scope(path: &Path) -> Option<PathBuf> {
    let path = normalize_absolute(path)?;
    let mut probe = path.clone();
    let mut tail: Vec<OsString> = Vec::new();
    loop {
        if let Ok(base) = std::fs::canonicalize(&probe) {
            let mut resolved = base;
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return Some(resolved);
        }
        let name = probe.file_name()?.to_os_string();
        tail.push(name);
        if !probe.pop() {
            return None;
        }
    }
}

fn normalize_absolute(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::RootDir => out.push(Path::new("/")),
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                if out == Path::new("/") || !out.pop() {
                    return None;
                }
            }
            Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn host_within_scope(offered: &str, configured: &[String]) -> bool {
    let Some(offered) = HostPort::parse(offered) else {
        return false;
    };
    if offered.host.starts_with("*.") {
        return false;
    }
    let port = offered.port.unwrap_or(0);
    configured
        .iter()
        .filter_map(|rule| HostPort::parse(rule))
        .any(|rule| rule.matches(&offered.host, port))
}

/// What became of a refused command.
pub(super) struct Escalated {
    pub(super) outcome: std::result::Result<Outcome, ShellError>,
    /// What the result says about the refusal, ahead of the output.
    pub(super) note: String,
}

impl Session {
    /// Ask whether `call`, which `outcome` says was refused, should run again,
    /// and run it again if so.
    pub(super) async fn escalate(
        &self,
        call_id: &CallId,
        call: ShellCall<'_>,
        outcome: Outcome,
        cancel: &CancellationToken,
        live: &dyn OutputTap,
    ) -> Escalated {
        let offer = self.shell.grant_for(&outcome.denials);
        let approval_id = ApprovalId::new(self.mint("apr"));
        let report = self.approvals.report();
        // Registered before the request is recorded: whoever reads the record
        // can answer it at once.
        let answer = report.asks.then(|| {
            self.approvals
                .wait_for(approval_id.clone(), offer.is_some())
        });
        self.emitter.commit(EventPayload::ApprovalRequested {
            approval_id: approval_id.clone(),
            call_id: call_id.clone(),
            kind: ESCALATION_KIND.to_owned(),
            detail: self.redacted(Escalation {
                exit_code: outcome.status.code,
                denials: outcome.denials.clone(),
                grant: offer.clone(),
            }),
        });
        // A request the log could not take is never shown, so nobody will
        // answer it: waiting would hold the turn for good.
        let unrecorded = self.emitter.failure().is_some();
        let (decision, by) = match answer.filter(|_| !unrecorded) {
            Some(answer) => {
                let decision = tokio::select! {
                    biased;
                    () = cancel.cancelled() => None,
                    decision = answer => decision.ok(),
                };
                (decision.unwrap_or(ApprovalDecision::Deny), ApprovalBy::User)
            }
            None => {
                let allowed = offer
                    .as_ref()
                    .is_some_and(|offer| headless_allows(&report, offer));
                let decision = if allowed {
                    ApprovalDecision::AllowOnce
                } else {
                    ApprovalDecision::Deny
                };
                (decision, ApprovalBy::Policy)
            }
        };
        self.approvals.forget(&approval_id);
        self.emitter.commit(EventPayload::ApprovalResolved {
            approval_id,
            decision,
            by,
        });

        let denied = named(&outcome.denials);
        let grant = match (decision, offer) {
            (ApprovalDecision::AllowUnsandboxed, _) => Some(Grant::Unsandboxed),
            (ApprovalDecision::AllowOnce, Some(offer)) => Some(Grant::Capabilities(offer)),
            _ => None,
        };
        let refusal = match by {
            ApprovalBy::User => "refused by the user",
            ApprovalBy::Policy => "refused by policy",
        };
        // Nothing runs on an approval the log does not hold.
        let Some(grant) =
            grant.filter(|_| !cancel.is_cancelled() && self.emitter.failure().is_none())
        else {
            return Escalated {
                outcome: Ok(outcome),
                note: format!("[sandbox denied: {denied}. Not rerun: {refusal}.]"),
            };
        };
        let note = format!(
            "[sandbox denied: {denied}. This is the result of running the whole command a second \
             time with {}.]",
            described(&grant)
        );
        let call = ShellCall {
            grant: Some(&grant),
            ..call
        };
        let redaction = self.redaction.pass();
        Escalated {
            outcome: self
                .shell
                .run_with_redaction(call, cancel, Some(live), redaction.as_ref())
                .await,
            note,
        }
    }

    /// The copy of `detail` the log keeps.
    fn redacted(&self, mut detail: Escalation) -> Escalation {
        let Some(pass) = self.redaction.pass() else {
            return detail;
        };
        for denial in &mut detail.denials {
            pass.text(&mut denial.target);
        }
        if let Some(grant) = &mut detail.grant {
            for path in &mut grant.write {
                pass.text(path);
            }
            if let Some(NetworkGrant::Hosts(hosts)) = &mut grant.network {
                for host in hosts {
                    pass.text(host);
                }
            }
        }
        detail
    }
}

fn named(denials: &[Denial]) -> String {
    let mut names: Vec<String> = denials
        .iter()
        .take(NAMED_DENIALS)
        .map(|denial| format!("{} {}", denial.operation, denial.target))
        .collect();
    if denials.len() > NAMED_DENIALS {
        names.push(format!("and {} more", denials.len() - NAMED_DENIALS));
    }
    names.join(", ")
}

fn described(grant: &Grant) -> String {
    let Grant::Capabilities(Capabilities { write, network }) = grant else {
        return "no sandbox".to_owned();
    };
    let mut parts = Vec::new();
    if !write.is_empty() {
        parts.push(format!("write access to {}", write.join(", ")));
    }
    match network {
        Some(NetworkGrant::Open) => parts.push("network access".to_owned()),
        Some(NetworkGrant::Hosts(hosts)) => {
            parts.push(format!("network access to {}", hosts.join(", ")));
        }
        None => {}
    }
    parts.join(" and ")
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use futures::stream::BoxStream;
    use servo_agent_sdk::{
        ApprovalBy, ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalReport, Capabilities,
        Denial, Event, EventPayload, ExecChild, Executor, ExecutorInfo, ExitStatus, FinishReason,
        Grant, ModelDelta, ModelRequest, NetworkGrant, PromptEnv, Signal, SpawnSpec, Usage,
        WireRequest,
    };
    use servo_agent_sdk::{CallId, Provider, TurnReason};
    use tokio_util::sync::CancellationToken;

    use super::Approvals;
    use crate::plugins::RedactionBoundary;
    use crate::{
        Emitter, EventSink, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
        SessionSettings, Shell, ShellSettings,
    };

    /// Fails unless it was granted something, and says what refused it.
    const GUARDED: &str =
        "if [ -n \"$GRANTED\" ]; then echo through; else echo blocked; exit 1; fi";

    #[derive(Clone)]
    struct Confined {
        grants: Arc<Mutex<Vec<Option<Grant>>>>,
        offer: Option<Capabilities>,
    }

    impl Confined {
        fn offering(offer: Option<Capabilities>) -> Self {
            Self {
                grants: Arc::default(),
                offer,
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

        fn spawn(&self, mut spec: SpawnSpec) -> servo_agent_sdk::Result<Box<dyn ExecChild>> {
            let grant = spec.grant.take();
            self.grants.lock().expect("grants").push(grant.clone());
            if grant.is_some() {
                spec.env.push(("GRANTED".to_owned(), "1".to_owned()));
            }
            Ok(Box::new(Refused {
                inner: LocalExecutor::new().spawn(spec)?,
                granted: grant.is_some(),
            }))
        }

        fn grant_for(&self, _: &[Denial]) -> Option<Capabilities> {
            self.offer.clone()
        }
    }

    struct Refused {
        inner: Box<dyn ExecChild>,
        granted: bool,
    }

    #[async_trait]
    impl ExecChild for Refused {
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
            if self.granted {
                Vec::new()
            } else {
                vec![Denial::new("file-write-create", "/opt/out/a")]
            }
        }
    }

    /// Asks for one command, then says it is done.
    struct CallsThenStops {
        command: &'static str,
        rounds: AtomicUsize,
    }

    #[async_trait]
    impl Provider for CallsThenStops {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(&self, _: &ModelRequest) -> servo_agent_sdk::Result<WireRequest> {
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _: WireRequest,
            _: CancellationToken,
        ) -> servo_agent_sdk::Result<BoxStream<'static, servo_agent_sdk::Result<ModelDelta>>>
        {
            let (delta, reason) = if self.rounds.fetch_add(1, Ordering::SeqCst) == 0 {
                (
                    ModelDelta::ToolCall {
                        index: 0,
                        id: Some(CallId::from("call_1")),
                        name: Some("bash".to_owned()),
                        arguments: Some(
                            serde_json::json!({"command": self.command, "description": "try"})
                                .to_string(),
                        ),
                    },
                    FinishReason::TOOL_CALLS,
                )
            } else {
                (
                    ModelDelta::Text {
                        text: "done".to_owned(),
                    },
                    FinishReason::STOP,
                )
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
                        exit_code,
                        output_inline,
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
        Some(Capabilities {
            write: vec!["/opt/out".to_owned()],
            network: None,
        })
    }

    fn session(
        executor: &Confined,
        keeps: &Keeps,
        command: &'static str,
        asks: bool,
        headless: ApprovalPolicy,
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
            executor: "confined".to_owned(),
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
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(CallsThenStops {
                command,
                rounds: AtomicUsize::new(0),
            }),
            Shell::new(
                Arc::new(executor.clone()),
                ShellSettings::new(Path::new(&cwd)),
            ),
            Emitter::new(Arc::new(keeps.clone())),
        );
        session.set_approvals(ApprovalReport {
            asks,
            headless,
            roots: vec![PathBuf::from("/opt/out")],
            hosts: Vec::new(),
        });
        session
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

    #[tokio::test]
    async fn a_person_can_allow_an_unsandboxed_rerun() {
        let (executor, keeps) = (Confined::offering(None), Keeps::default());
        let mut session = session(&executor, &keeps, GUARDED, true, ApprovalPolicy::Never);
        let approvals = session.approvals();

        let (reason, ()) = tokio::join!(run(&mut session), async {
            let id = keeps.requested().await;
            assert!(
                approvals.resolve(&id, ApprovalDecision::AllowOnce).is_err(),
                "no narrow grant is on offer"
            );
            approvals
                .resolve(&id, ApprovalDecision::AllowUnsandboxed)
                .expect("pending");
            assert!(
                approvals.resolve(&id, ApprovalDecision::Deny).is_err(),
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
                .resolve(&id, ApprovalDecision::Deny)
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
        assert!(approvals.resolve(&id, ApprovalDecision::AllowOnce).is_err());
    }

    struct Hides;

    impl servo_agent_sdk::Redactor for Hides {
        fn id(&self) -> &str {
            "hides"
        }

        fn redact(&self, text: &str, _: &[String]) -> servo_agent_sdk::Redaction {
            servo_agent_sdk::Redaction {
                count: text.matches("out").count(),
                text: text.replace("out", "[redacted]"),
            }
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
                    exit_code,
                    output_inline,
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
                .resolve(&id, ApprovalDecision::AllowOnce)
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
                .resolve(&id, ApprovalDecision::Deny)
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
                .resolve(&id, ApprovalDecision::AllowUnsandboxed)
                .expect("pending");
        });

        assert_eq!(executor.grants(), vec![None, Some(Grant::Unsandboxed)]);
        assert_eq!(shell_results(&keeps)[0].0, Some(0));
    }

    #[test]
    fn a_changed_report_is_what_the_next_request_sees() {
        let approvals = Approvals::default();
        assert_eq!(approvals.report().headless, ApprovalPolicy::Never);

        approvals.set_report(ApprovalReport {
            asks: true,
            headless: ApprovalPolicy::Always,
            roots: vec![PathBuf::from("/opt/out")],
            hosts: vec!["example.test".to_owned()],
        });

        assert_eq!(
            approvals.report(),
            ApprovalReport {
                asks: true,
                headless: ApprovalPolicy::Always,
                roots: vec![PathBuf::from("/opt/out")],
                hosts: vec!["example.test".to_owned()],
            }
        );
    }

    fn report(headless: ApprovalPolicy, roots: &[&str], hosts: &[&str]) -> ApprovalReport {
        ApprovalReport {
            asks: false,
            headless,
            roots: roots.iter().map(PathBuf::from).collect(),
            hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        }
    }

    #[test]
    fn the_headless_always_policy_is_limited_to_the_configured_scope() {
        use super::headless_allows;
        let inside = Capabilities {
            write: vec!["/opt/out/sub/file".to_owned()],
            network: None,
        };
        let outside = Capabilities {
            write: vec!["/opt/elsewhere/file".to_owned()],
            network: None,
        };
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
        let through_parent = Capabilities {
            write: vec![format!("{}/../elsewhere/file", allowed.display())],
            network: None,
        };
        assert!(!headless_allows(&configured, &through_parent));
        #[cfg(unix)]
        {
            let through_link = Capabilities {
                write: vec![format!("{}/escape/file", allowed.display())],
                network: None,
            };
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
            &Capabilities {
                network: Some(NetworkGrant::Hosts(vec!["api.example.test:443".to_owned()])),
                ..Capabilities::default()
            }
        ));
        assert!(headless_allows(
            &configured,
            &Capabilities {
                network: Some(NetworkGrant::Hosts(vec![
                    "cdn.files.example.test:443".to_owned()
                ])),
                ..Capabilities::default()
            }
        ));
        assert!(!headless_allows(
            &configured,
            &Capabilities {
                network: Some(NetworkGrant::Hosts(vec!["other.test:443".to_owned()])),
                ..Capabilities::default()
            }
        ));
        assert!(!headless_allows(
            &configured,
            &Capabilities {
                network: Some(NetworkGrant::Hosts(vec!["*.files.example.test".to_owned()])),
                ..Capabilities::default()
            }
        ));
        assert!(!headless_allows(
            &configured,
            &Capabilities {
                network: Some(NetworkGrant::Open),
                ..Capabilities::default()
            }
        ));
    }

    #[test]
    fn an_answer_naming_no_pending_request_is_refused() {
        let approvals = Approvals::default();

        let refused = approvals.resolve(&ApprovalId::from("apr_9"), ApprovalDecision::Deny);

        assert!(refused.is_err());
    }
}
