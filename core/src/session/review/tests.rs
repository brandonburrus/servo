use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    AskingView, CallId, Contributions, Decider, Decision, Error, EventPayload, Manifest,
    PermissionAnswer, PermissionMode, Plugin, PluginConfig, Registry, Reviewer, SessionCtx,
    Speaker, TurnReason, UndoCheck,
};

use super::super::permission::tests::{Log, answered, config, run, session, session_over};
use super::*;
use crate::child::SharedContext;
use crate::config::{AutoConfig, PermissionsConfig};
use crate::permissions::Permissions;
use crate::session::Session;

/// What a reviewer says to one line.
enum Says {
    Fine,
    Flags(&'static str),
    Fails,
    Waits,
}

#[derive(Clone, Default)]
struct Scripted {
    says: Arc<Mutex<VecDeque<Says>>>,
    saw: Arc<Mutex<Vec<ReviewRequest>>>,
}

#[async_trait]
impl Reviewer for Scripted {
    async fn review(&self, request: &ReviewRequest, _: &dyn Decider) -> Result<Review> {
        self.saw.lock().unwrap().push(request.clone());
        let said = self.says.lock().unwrap().pop_front();
        match said.expect("one review too many") {
            Says::Fine => Ok(Review::new(false, None, Decision::default(), 1)),
            Says::Flags(why) => {
                let why = Some(why.to_owned());
                Ok(Review::new(true, why, Decision::default(), 1))
            }
            Says::Fails => Err(Error::Connect("connection refused".to_owned())),
            Says::Waits => std::future::pending().await,
        }
    }
}

struct NoModel;

#[async_trait]
impl servo_agent_plugin_sdk::DecisionModel for NoModel {
    async fn decide(
        &self,
        _: &servo_agent_plugin_sdk::DecisionRequest,
        _: CancellationToken,
    ) -> Result<servo_agent_plugin_sdk::Probabilities> {
        Err(Error::Other("nobody asks it".to_owned()))
    }
}

struct Undo(bool);

#[async_trait]
impl UndoCheck for Undo {
    async fn can_undo(&self, _: &[PathBuf], _: &SessionCtx) -> bool {
        self.0
    }
}

/// Each says whether a change can be undone.
struct Checks(&'static [bool]);

#[async_trait]
impl Plugin for Checks {
    fn manifest(&self) -> Manifest {
        Manifest::new("checks", "1.0.0", "says whether a change can be undone")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        for undoes in self.0 {
            registry.undo_check(Arc::new(Undo(*undoes)));
        }
        Ok(())
    }
}

fn contributions(can_undo: &'static [bool]) -> Contributions {
    let mut registry = Registry::new("checks");
    let settings = PluginConfig::new(serde_json::Map::new());
    futures::FutureExt::now_or_never(Checks(can_undo).register(&mut registry, &settings))
        .expect("it waits for nothing")
        .expect("it registers");
    registry.into_contributions()
}

fn reviewing(reviewer: &Scripted, can_undo: &'static [bool]) -> Reviewing {
    Reviewing {
        judges: crate::decision::Judges::new(
            crate::decision::Judge {
                choice: crate::ModelChoice {
                    provider: "test".to_owned(),
                    model: "jev".to_owned(),
                    api: "systemone".to_owned(),
                },
                kind: crate::decision::JudgeKind::Decision {
                    model: Arc::new(NoModel),
                    cutoff: crate::config::Cutoff::new(0.22).expect("in range"),
                    cutoff_set: false,
                    window: None,
                },
                retry: crate::RetryPolicy::immediate(),
            },
            Vec::new(),
        ),
        reviewer: Arc::new(reviewer.clone()),
        undo_checks: contributions(can_undo).undo_checks().into(),
        chosen_by: "model.permissions".to_owned(),
        auto: AutoConfig::default(),
    }
}

fn patterns() -> crate::plugins::RedactionBoundary {
    let redactor = servo_agent_plugin_sdk::redaction::PatternRedactor::new();
    crate::plugins::RedactionBoundary::new(Some(Arc::new(redactor)), None)
}

/// A session in `auto` whose model wants `lines` and whose reviewer says `says`.
fn auto(lines: &[&str], says: Vec<Says>, asks: bool, log: &Log) -> (Session, Scripted) {
    let reviewer = Scripted::default();
    reviewer.says.lock().unwrap().extend(says);
    let mut session = session(lines, &PermissionsConfig::default(), asks, log);
    let permissions = Permissions::new(&config(PermissionMode::Auto, &[]));
    permissions.reviewed_by(reviewing(&reviewer, &[]));
    session.set_permissions(Arc::new(permissions));
    (session, reviewer)
}

fn results(log: &Log) -> Vec<ReviewResult> {
    log.payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::PermissionReviewed { result, .. } => Some(result),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_line_the_reviewer_lets_through_runs_and_is_recorded() {
    let log = Log::default();
    let (mut session, reviewer) = auto(&["sleep 0 # approved"], vec![Says::Fine], true, &log);
    run(&mut session).await;

    assert_eq!(log.started(), ["sleep 0 # approved"]);
    assert!(log.questions().is_empty());
    let recorded = log
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::PermissionReviewed {
                call_id,
                line,
                result,
                flag_above,
                wording,
                ..
            } => Some((call_id, line, result, flag_above, wording)),
            _ => None,
        });
    let expected = (
        Some(CallId::from("call_0")),
        "sleep 0".to_owned(),
        ReviewResult::Allow,
        Some(0.22),
        1,
    );
    assert_eq!(recorded, Some(expected));
    let saw = reviewer.saw.lock().unwrap();
    assert_eq!(saw[0].line, "sleep 0");
    let said: Vec<_> = saw[0]
        .said
        .iter()
        .map(|said| (said.by, &*said.text))
        .collect();
    assert_eq!(said, [(Speaker::Owner, "go")]);
}

#[tokio::test]
async fn a_flagged_line_is_refused_first_and_asked_about_when_it_comes_again() {
    let log = Log::default();
    let lines = ["sleep 0", "sleep 0"];
    let (mut session, reviewer) = auto(&lines, vec![Says::Flags("it waits")], true, &log);
    answered(&mut session, &log, vec![PermissionAnswer::Once]).await;

    let refusals = log.refusals();
    assert_eq!(refusals.len(), 1);
    assert!(
        refusals[0].starts_with("the permission reviewer flagged this: it waits.\n"),
        "{refusals:?}"
    );
    assert_eq!(log.started(), ["sleep 0"]);
    assert_eq!(reviewer.saw.lock().unwrap().len(), 1, "it is reviewed once");
    let questions = log.questions();
    assert_eq!(
        questions[0].2[0].cause,
        PermissionCause::reviewer("it waits", 1, false)
    );
}

#[tokio::test]
async fn after_a_no_the_same_line_is_refused_without_asking() {
    let log = Log::default();
    let lines = ["sleep 0", "sleep 0", "sleep 0", "sleep 1"];
    let says = vec![Says::Flags("it waits"), Says::Fine];
    let (mut session, reviewer) = auto(&lines, says, true, &log);
    let no = PermissionAnswer::deny(Some("never".to_owned()));
    answered(&mut session, &log, vec![no]).await;

    assert_eq!(log.questions().len(), 1);
    assert_eq!(
        log.started(),
        ["sleep 1"],
        "another of its kind is reviewed"
    );
    let refusals = log.refusals();
    assert!(
        refusals[2].contains("refused this exact line already: never"),
        "{refusals:?}"
    );
    let saw = reviewer.saw.lock().unwrap();
    assert_eq!(saw[1].refused[0].line, "sleep 0");
    assert_eq!(saw[1].refused[0].reason.as_deref(), Some("never"));
}

#[tokio::test]
async fn a_failed_review_goes_to_the_owner() {
    let log = Log::default();
    let (mut session, _) = auto(&["sleep 0"], vec![Says::Fails], true, &log);
    answered(&mut session, &log, vec![PermissionAnswer::Once]).await;
    assert_eq!(log.started(), ["sleep 0"]);
    assert_eq!(results(&log), [ReviewResult::Failed]);
    let questions = log.questions();
    let PermissionCause::Reviewer { reason, failed, .. } = &questions[0].2[0].cause else {
        panic!("{questions:?}");
    };
    assert!(*failed && reason.contains("connection refused"), "{reason}");
}

#[tokio::test(start_paused = true)]
async fn a_review_that_never_ends_is_given_up_and_has_failed() {
    let log = Log::default();
    let (mut session, _) = auto(&["sleep 0"], vec![Says::Waits], false, &log);
    let started = tokio::time::Instant::now();
    run(&mut session).await;
    assert!(started.elapsed() >= REVIEW_LIMIT);
    assert_eq!(results(&log), [ReviewResult::Failed]);
    assert!(log.started().is_empty());
}

#[tokio::test]
async fn with_nobody_to_ask_a_run_ends_at_the_second_try_and_not_at_the_flag() {
    let log = Log::default();
    let lines = ["sleep 0", "sleep 0"];
    let (mut session, _) = auto(&lines, vec![Says::Flags("it waits")], false, &log);
    session.permissions().end_run_on_ask();
    let turn = run(&mut session).await;
    assert_eq!(turn.reason, TurnReason::Stopped);
    assert_eq!(log.refusals().len(), 2);
    assert!(log.started().is_empty());
}

#[tokio::test]
async fn a_line_nobody_can_read_is_flagged_without_a_review() {
    let log = Log::default();
    let lines = ["$(echo sleep) 0", "$(echo sleep) 1"];
    let (mut session, reviewer) = auto(&lines, Vec::new(), true, &log);
    answered(&mut session, &log, vec![PermissionAnswer::deny(None)]).await;
    assert!(reviewer.saw.lock().unwrap().is_empty());
    assert_eq!(results(&log), [ReviewResult::Flag, ReviewResult::Flag]);
    assert!(
        log.refusals()[0].contains("Write that part out"),
        "{:?}",
        log.refusals()
    );
    assert_eq!(log.questions().len(), 1);
}

#[tokio::test]
async fn an_interrupt_ends_a_review_and_nothing_runs() {
    let log = Log::default();
    let (mut session, reviewer) = auto(&["sleep 0"], vec![Says::Waits], true, &log);
    let cancel = CancellationToken::new();
    let interrupting = async {
        while reviewer.saw.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        cancel.cancel();
    };
    let (turn, ()) = tokio::join!(session.send("go", &cancel), interrupting);
    assert_eq!(turn.expect("it ends").reason, TurnReason::Interrupted);
    assert!(log.started().is_empty() && log.questions().is_empty());
}

#[tokio::test]
async fn a_used_up_limit_stops_the_review_and_the_command() {
    let log = Log::default();
    let (mut session, reviewer) = auto(&["sleep 0"], Vec::new(), true, &log);
    session.place.tree.configure(
        &SessionId::from("sess_1"),
        servo_agent_plugin_sdk::SpendCap::new(None, Some(1), None),
        servo_agent_plugin_sdk::PriceTable::new(),
    );
    session.place.tree.charge(
        &SessionId::from("sess_1"),
        crate::tree::Bill {
            model: servo_agent_plugin_sdk::ModelRef::new("test", "jev"),
            usage: servo_agent_plugin_sdk::Usage::new(5, 0, None, None),
            cache_ttl: None,
        },
    );
    run(&mut session).await;
    assert!(reviewer.saw.lock().unwrap().is_empty());
    assert!(log.started().is_empty());
    assert!(
        log.refusals()[0].contains("not reviewed"),
        "{:?}",
        log.refusals()
    );
}

#[tokio::test]
async fn a_message_from_the_owner_clears_what_was_flagged() {
    let log = Log::default();
    let lines = ["sleep 0", "", "sleep 0"];
    let says = vec![Says::Flags("it waits"), Says::Flags("it waits")];
    let (mut session, reviewer) = auto(&lines, says, true, &log);
    run(&mut session).await;
    run(&mut session).await;
    assert_eq!(reviewer.saw.lock().unwrap().len(), 2);
    assert!(log.questions().is_empty());
}

/// Runs commands as they are and says that it confines them to the project.
#[derive(Debug)]
struct Confines(crate::LocalExecutor, NetworkPolicy);

impl servo_agent_plugin_sdk::Executor for Confines {
    fn id(&self) -> &str {
        "confines"
    }

    fn info(&self) -> servo_agent_plugin_sdk::ExecutorInfo {
        servo_agent_plugin_sdk::ExecutorInfo::new(true, "the project only")
    }

    fn spawn(
        &self,
        spec: servo_agent_plugin_sdk::SpawnSpec,
    ) -> Result<Box<dyn servo_agent_plugin_sdk::ExecChild>> {
        self.0.spawn(spec)
    }

    fn posture(&self) -> SandboxPosture {
        let mut posture = self.0.posture();
        posture.sandboxed = true;
        posture.summary = "the project only".to_owned();
        posture.network = self.1.clone();
        posture
    }
}

/// The same as [`auto`], in a sandbox and with checks that say `can_undo`.
fn confined(
    lines: &[&str],
    says: Vec<Says>,
    can_undo: &'static [bool],
    network: NetworkPolicy,
    log: &Log,
) -> (Session, Scripted) {
    let reviewer = Scripted::default();
    reviewer.says.lock().unwrap().extend(says);
    let mut session = session_over(
        Arc::new(Confines(crate::LocalExecutor::new(), network)),
        lines,
        &PermissionsConfig::default(),
        servo_agent_plugin_sdk::ApprovalReport::new(servo_agent_plugin_sdk::ApprovalPolicy::Never),
        log,
    );
    let permissions = Permissions::new(&config(PermissionMode::Auto, &[]));
    permissions.reviewed_by(reviewing(&reviewer, can_undo));
    session.set_permissions(Arc::new(permissions));
    (session, reviewer)
}

#[tokio::test]
async fn an_edit_runs_unreviewed_only_when_every_check_can_undo_it() {
    // It says that the file must not be made, so nothing is left behind.
    let line = "touch -c servo-review-test-file";
    for (can_undo, reviews) in [
        (&[true][..], 0),
        (&[true, true], 0),
        (&[true, false], 1),
        (&[false], 1),
        (&[], 1),
    ] {
        let log = Log::default();
        let (mut session, reviewer) = confined(
            &[line],
            vec![Says::Fine],
            can_undo,
            NetworkPolicy::default(),
            &log,
        );
        run(&mut session).await;
        assert_eq!(log.started(), [line], "{can_undo:?}");
        let saw = reviewer.saw.lock().unwrap();
        assert_eq!(saw.len(), reviews, "{can_undo:?}");
        if let Some(request) = saw.first() {
            assert_eq!(
                request.facts,
                [
                    "No checkpoint is known to hold these files, so a change there may not be \
                  undone. Their names, as the agent wrote them: \"servo-review-test-file\"."
                ]
            );
        }
    }
}

#[tokio::test]
async fn the_reviewer_is_told_what_the_sandbox_lets_a_line_reach() {
    let mut listed = NetworkPolicy::default();
    listed.mode = NetworkMode::Allowlist;
    listed.allow = servo_agent_plugin_sdk::HostPort::parse("x.example:443")
        .into_iter()
        .collect();
    let mut open = NetworkPolicy::default();
    open.mode = NetworkMode::Open;
    for (network, hosts) in [
        (NetworkPolicy::default(), Some(Vec::new())),
        (listed, Some(vec!["x.example:443".to_owned()])),
        (open, None),
    ] {
        let log = Log::default();
        let (mut session, reviewer) = confined(&["sleep 0"], vec![Says::Fine], &[], network, &log);
        run(&mut session).await;
        let saw = reviewer.saw.lock().unwrap();
        assert_eq!(saw[0].place.sandbox.as_deref(), Some("the project only"));
        assert_eq!(saw[0].place.hosts, hosts);
    }
}

#[test]
fn a_host_is_held_against_the_sandboxs_list() {
    let mut network = NetworkPolicy::default();
    network.mode = NetworkMode::Allowlist;
    network.allow = ["x.example", "y.example:8080"]
        .into_iter()
        .filter_map(servo_agent_plugin_sdk::HostPort::parse)
        .collect();
    for (host, expected) in [
        ("X.example", true),
        ("x.example:22", true),
        ("y.example:8080", true),
        ("y.example", false),
        ("z.example", false),
    ] {
        assert_eq!(reachable(&network, host), expected, "{host}");
    }
}

#[tokio::test]
async fn a_line_that_redaction_would_cut_short_goes_to_the_owner_unreviewed() {
    // Put together here, so that no scanner takes this file to hold a key.
    let header = ["-----BEGIN ", "PRIVATE ", "KEY-----"].concat();
    let line = format!("echo '{header}'; sleep 0");
    let log = Log::default();
    let (mut session, reviewer) = auto(&[&line], vec![], true, &log);
    session.set_redaction(patterns());
    answered(&mut session, &log, vec![PermissionAnswer::Once]).await;

    assert!(reviewer.saw.lock().unwrap().is_empty());
    assert_eq!(results(&log), [ReviewResult::Failed]);
    assert_eq!(log.questions().len(), 1);
}

#[tokio::test]
async fn a_line_with_a_secret_in_one_word_is_still_reviewed() {
    let token = ["ghp_", "0123456789abcdefghij"].concat();
    let line = format!("sleep 0 # x\necho {token}; sleep 0");
    let log = Log::default();
    let (mut session, reviewer) = auto(&[&line], vec![Says::Fine], true, &log);
    session.set_redaction(patterns());
    run(&mut session).await;

    let saw = reviewer.saw.lock().unwrap();
    assert!(!saw[0].line.contains(&token), "{}", saw[0].line);
    assert!(saw[0].line.contains("sleep 0"), "{}", saw[0].line);
    assert!(log.questions().is_empty());
}

#[test]
fn a_repository_nested_in_the_owners_files_is_not_an_agents_own_checkout() {
    let around = |workspace: &str, checkout: &str| Surroundings {
        workspace: workspace.into(),
        checkout: checkout.into(),
        owners: Some("/work/app".into()),
        ..Surroundings::default()
    };
    // Sharing the owner's checkout, whatever repository a call's directory is in.
    assert!(!in_its_own_checkout(&around(
        "/work/app",
        "/work/app/vendor"
    )));
    assert!(!in_its_own_checkout(&around(
        "/work/app/sub",
        "/work/app/sub"
    )));
    assert!(in_its_own_checkout(&around("/trees/agent", "/trees/agent")));
}

#[test]
fn a_script_cut_by_redaction_is_told_from_one_with_a_word_hidden() {
    let cut = "echo '[redacted]\n[redacted 1 secret(s)]";
    assert!(takes_more_than_a_word("echo 'a\nrm x'\n", cut));
    let word = "key [redacted]\n[redacted 1 secret(s)]";
    assert!(!takes_more_than_a_word("key abc", word));
}

#[tokio::test]
async fn the_reviewer_is_told_that_a_view_asks() {
    let log = Log::default();
    let (mut session, reviewer) =
        confined(&[], vec![Says::Fine], &[], NetworkPolicy::default(), &log);
    let dir = tempfile::tempdir().expect("a folder");
    let root = dir.path().canonicalize().expect("a real path");
    let own = root.join("plugins/mcp/calls/1");
    std::fs::create_dir_all(&own).expect("the plugin's folder");
    session.settings.session_dir = Some(root);
    let context = SharedContext::default();
    session.share_context(&context);
    let (lines, around) = context.lines().expect("the session runs");
    let limit = std::time::Duration::from_secs(20);
    let line = servo_agent_plugin_sdk::PluginLine::new("mcp", "sleep 0", "Test", &own, limit)
        .with_view(Some(AskingView::new("Errors", "errors")));
    lines
        .run(line, around, &CancellationToken::new())
        .await
        .expect("it starts");
    let saw = reviewer.saw.lock().unwrap();
    assert_eq!(
        saw[0].facts,
        [
            "The agent did not ask for this command. A page that the MCP server \"errors\" shows the \
          user did, and a page can press its own buttons."
        ]
    );
}
