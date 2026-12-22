//! Asking to run a command again after the sandbox refused it.

use servo_agent_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, ApprovalPolicy, CallId, Capabilities, Denial,
    ESCALATION_KIND, Escalation, EventPayload, Grant, NetworkGrant,
};
use tokio_util::sync::CancellationToken;

use super::Session;
use crate::shell::{CallClock, Outcome, OutputTap, ShellCall, ShellError};

/// The refusals named in a result, at most.
const NAMED_DENIALS: usize = 5;

pub(crate) use super::owner::OwnerRequests as Approvals;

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
        call: ShellCall<'_>,
        outcome: Outcome,
        cancel: &CancellationToken,
        live: &dyn OutputTap,
        clock: Option<&CallClock>,
    ) -> Escalated {
        let offer = self.shell.grant_for(&outcome.denials);
        let approval_id = ApprovalId::new(self.mint("apr"));
        let report = self.approvals.report();
        let detail = self.redacted(Escalation {
            exit_code: outcome.status.code,
            denials: outcome.denials.clone(),
            grant: offer.clone(),
        });
        let mut verdict = crate::hooks::Verdict::Continue;
        if self
            .hooks
            .has(servo_agent_sdk::HookPoint::PermissionRequest)
        {
            let mut payload = self.hook_payload(servo_agent_sdk::HookPoint::PermissionRequest);
            payload.approval_id = Some(approval_id.to_string());
            payload.call_id = Some(call.call_id.to_owned());
            payload.kind = Some(ESCALATION_KIND.to_owned());
            payload.detail = serde_json::to_value(&detail).ok();
            payload.offer = offer
                .as_ref()
                .and_then(|offer| serde_json::to_value(offer).ok());
            verdict = self.observe(payload, Some(cancel)).await;
        }
        let decided_by_hook = match verdict {
            crate::hooks::Verdict::Allow { .. } if offer.is_some() => {
                Some((ApprovalDecision::AllowOnce, ApprovalBy::Hook))
            }
            crate::hooks::Verdict::Deny { .. } | crate::hooks::Verdict::Block { .. } => {
                Some((ApprovalDecision::Deny, ApprovalBy::Hook))
            }
            _ => None,
        };
        // Registered before the request is recorded: whoever reads the record
        // can answer it at once. A hook decision is already made, so there is
        // no owner question to register.
        let answer = (decided_by_hook.is_none() && report.asks).then(|| {
            self.approvals
                .wait_for(approval_id.clone(), offer.is_some())
        });
        self.emitter.commit(EventPayload::ApprovalRequested {
            approval_id: approval_id.clone(),
            call_id: CallId::from(call.call_id),
            kind: ESCALATION_KIND.to_owned(),
            detail,
        });
        // A request the log could not take is never shown, so nobody will
        // answer it: waiting would hold the turn for good.
        let unrecorded = self.emitter.failure().is_some();
        let (decision, by) = if let Some(decided) = decided_by_hook {
            decided
        } else {
            match answer.filter(|_| !unrecorded) {
                Some(answer) => {
                    let decision = tokio::select! {
                        biased;
                        () = cancel.cancelled() => None,
                        decision = answer => decision.ok(),
                    };
                    (decision.unwrap_or(ApprovalDecision::Deny), ApprovalBy::User)
                }
                None => {
                    let allowed = report.headless == ApprovalPolicy::Always && offer.is_some();
                    let decision = if allowed {
                        ApprovalDecision::AllowOnce
                    } else {
                        ApprovalDecision::Deny
                    };
                    (decision, ApprovalBy::Policy)
                }
            }
        };
        self.approvals.forget_approval(&approval_id);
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
            ApprovalBy::Hook => "refused by hook",
            _ => "refused",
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
        Escalated {
            outcome: self
                .shell
                .run_with_clock(call, cancel, Some(live), clock)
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
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use futures::stream::BoxStream;
    use servo_agent_sdk::{
        ApprovalBy, ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalReport, Capabilities,
        Denial, Event, EventPayload, ExecChild, Executor, ExecutorInfo, ExitStatus, FinishReason,
        Grant, ModelDelta, ModelRequest, PromptEnv, Signal, SpawnSpec, Usage, WireRequest,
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
        session_hooked(executor, keeps, command, asks, headless, Vec::new())
    }

    fn session_hooked(
        executor: &Confined,
        keeps: &Keeps,
        command: &'static str,
        asks: bool,
        headless: ApprovalPolicy,
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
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
            hooks,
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
        session.set_approvals(ApprovalReport { asks, headless });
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

        approvals.set_report(ApprovalReport {
            asks: true,
            headless: ApprovalPolicy::Always,
        });

        assert_eq!(
            approvals.report(),
            ApprovalReport {
                asks: true,
                headless: ApprovalPolicy::Always
            }
        );
    }

    #[test]
    fn an_answer_naming_no_pending_request_is_refused() {
        let approvals = Approvals::default();

        let refused =
            approvals.resolve_approval(&ApprovalId::from("apr_9"), ApprovalDecision::Deny);

        assert!(refused.is_err());
    }

    struct Answer {
        handler: String,
        configured: bool,
        act: Box<
            dyn Fn(&servo_agent_sdk::HookPayload) -> servo_agent_sdk::HookOutcome + Send + Sync,
        >,
        seen: Arc<Mutex<Vec<servo_agent_sdk::HookPayload>>>,
    }

    #[async_trait]
    impl servo_agent_sdk::Hook for Answer {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::PermissionRequest
        }

        fn configured_handler(&self) -> bool {
            self.configured
        }

        fn handler_id(&self) -> Option<String> {
            Some(self.handler.clone())
        }

        async fn call_payload(
            &self,
            payload: &servo_agent_sdk::HookPayload,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            self.seen.lock().expect("seen").push(payload.clone());
            Ok((self.act)(payload))
        }

        async fn call(
            &self,
            event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            let servo_agent_sdk::HookEvent::Observed { payload } = event else {
                panic!("permission_request observes a payload");
            };
            self.seen.lock().expect("seen").push((*payload).clone());
            Ok((self.act)(payload))
        }
    }

    fn permission<F>(
        configured: bool,
        act: F,
    ) -> (
        servo_agent_sdk::RegisteredHook,
        Arc<Mutex<Vec<servo_agent_sdk::HookPayload>>>,
    )
    where
        F: Fn(&servo_agent_sdk::HookPayload) -> servo_agent_sdk::HookOutcome
            + Send
            + Sync
            + 'static,
    {
        let seen = Arc::new(Mutex::new(Vec::new()));
        (
            servo_agent_sdk::RegisteredHook::new(
                "gate",
                Arc::new(Answer {
                    handler: "command#0".to_owned(),
                    configured,
                    act: Box::new(act),
                    seen: Arc::clone(&seen),
                }),
            ),
            seen,
        )
    }

    fn take_answered(
        seen: &Arc<Mutex<Vec<servo_agent_sdk::HookPayload>>>,
    ) -> Vec<servo_agent_sdk::HookPayload> {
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
        let (hook, seen) = permission(false, |_| servo_agent_sdk::HookOutcome::Allow {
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
        assert_eq!(payload.point, servo_agent_sdk::HookPoint::PermissionRequest);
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
            Some(servo_agent_sdk::ESCALATION_KIND)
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
            let (hook, seen) = permission(false, move |_| {
                if block {
                    servo_agent_sdk::HookOutcome::Block {
                        reason: "not now".to_owned(),
                    }
                } else {
                    servo_agent_sdk::HookOutcome::Deny {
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
            assert!(
                hook_completions(&keeps).is_empty(),
                "internal hooks do not report completions"
            );
        }
    }

    #[tokio::test]
    async fn a_configured_permission_request_hook_decides_and_reports_a_completion() {
        let (executor, keeps) = (Confined::offering(offer()), Keeps::default());
        let (hook, seen) = permission(true, |_| servo_agent_sdk::HookOutcome::Allow {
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
        let (hook, _) = permission(false, |_| servo_agent_sdk::HookOutcome::Allow {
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
        let (hook, _) = permission(false, |_| servo_agent_sdk::HookOutcome::Ask {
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
        let (continue_hook, _) = permission(false, |_| servo_agent_sdk::HookOutcome::Continue);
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
}
