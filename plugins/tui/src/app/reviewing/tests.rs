use servo_agent_plugin_sdk::protocol::ExecOutcome;
use servo_agent_plugin_sdk::{
    ApprovalBy, CommittedPayload, PermissionCause, PermissionDecision, PermissionItem,
    PermissionMode, PermissionVerdict, ReviewContext,
};

use super::*;
use crate::app::permission::tests::{app, drawn, event, report};
use crate::app::{App, Block};

fn reviewed(line: &str, result: ReviewResult, reason: Option<&str>) -> CommittedPayload {
    CommittedPayload::PermissionReviewed {
        call_id: Some("call_1".into()),
        line: line.to_owned(),
        context: ReviewContext::Commands,
        answers: Vec::new(),
        flag_above: None,
        result,
        reason: reason.map(str::to_owned),
        wording: 1,
        latency_ms: 5,
        req_ids: Vec::new(),
        error: None,
    }
}

fn vetoed() -> CommittedPayload {
    CommittedPayload::ToolVetoed {
        call_id: "call_1".into(),
        plugin: PERMISSIONS_ID.to_owned(),
        reason: "the rest is for the model".to_owned(),
        content: Some("Not run: the rest is for the model.".to_owned()),
    }
}

fn in_auto() -> App {
    let mut app = app();
    app.permitted(&report(PermissionMode::Auto, None));
    app
}

#[test]
fn a_flagged_command_adds_nothing_to_the_transcript() {
    let mut app = in_auto();
    app.apply(event(reviewed(
        "git push --force",
        ReviewResult::Flag,
        Some("it rewrites history"),
    )));
    app.apply(event(vetoed()));
    assert!(app.blocks.is_empty(), "a first flag is not shown");

    // The next refusal is not the reviewer's, so it is shown.
    app.apply(event(vetoed()));
    assert!(matches!(&app.blocks[..], [Block::Failure { .. }]));
}

/// The person said no to that one, and the session says so in its own words.
#[test]
fn a_flagged_command_the_person_refused_is_theirs() {
    let mut app = in_auto();
    app.apply(event(reviewed(
        "git push",
        ReviewResult::Flag,
        Some("it publishes"),
    )));
    let cause = PermissionCause::reviewer("it publishes", 2, false);
    app.apply(event(CommittedPayload::PermissionRequested {
        shell: None,
        view: None,
        permission_id: "perm_1".into(),
        call_id: Some("call_1".into()),
        line: "git push".to_owned(),
        items: vec![PermissionItem::command(
            vec![Some("git".to_owned()), Some("push".to_owned())],
            PermissionVerdict::Ask,
            cause,
        )],
        unreadable: None,
        rerun: false,
        agent: None,
    }));
    let screen = crate::app::permission::tests::drawn(&mut app, 100, 30);
    assert!(
        screen.contains("flagged by the permission reviewer, after 1 other command: it publishes"),
        "{screen}"
    );
    app.apply(event(CommittedPayload::PermissionResolved {
        keyed: Vec::new(),
        permission_id: "perm_1".into(),
        answer: PermissionDecision::Deny,
        by: ApprovalBy::User,
        reason: None,
    }));
    app.apply(event(vetoed()));
    assert!(
        app.blocks.iter().any(|block| matches!(
            block,
            Block::Failure { problem, .. } if problem.starts_with("Not run:")
        )),
        "the session's words are shown"
    );
}

#[test]
fn a_reviewer_that_does_not_answer_is_said_under_the_prompt() {
    let mut app = in_auto();
    let said = "The permission reviewer is not answering";
    let failed = || event(reviewed("make", ReviewResult::Failed, None));
    app.apply(failed());
    app.apply(failed());
    assert!(!drawn(&mut app, 100, 24).contains(said));
    app.apply(failed());
    assert!(drawn(&mut app, 100, 24).contains(said));
    app.apply(event(reviewed("make", ReviewResult::Allow, None)));
    assert!(!drawn(&mut app, 100, 24).contains(said));
}

#[test]
fn a_call_that_waits_for_the_reviewer_says_so() {
    let mut app = in_auto();
    let mut waits = |since: Option<Instant>| {
        app.reviews.waiting = since;
        drawn(&mut app, 100, 24).contains("Reviewing the command")
    };
    let ago = |ms| Instant::now().checked_sub(Duration::from_millis(ms));
    assert!(waits(ago(1100)));
    assert!(!waits(ago(100)));
    assert!(!waits(None));

    app.apply(event(reviewed("make", ReviewResult::Allow, None)));
    app.apply(event(vetoed()));
    assert!(app.reviews.waiting.is_some(), "the next call is up");
    let mut replayed = in_auto();
    replayed.replay([event(vetoed())], &[]);
    assert!(replayed.reviews.waiting.is_none());

    app.reviews.waiting = ago(1100);
    app.permitted(&report(PermissionMode::Manual, None));
    assert!(!drawn(&mut app, 100, 24).contains("Reviewing the command"));
}

/// Nothing reviews what the person runs with `!`, and no call of the model's follows it.
#[test]
fn a_command_of_the_persons_is_not_one_the_reviewer_looks_at() {
    let started = || {
        event(CommittedPayload::ShellStarted {
            shell_id: "shell_1".into(),
            command: "ls".to_owned(),
            timeout_s: 120,
        })
    };
    let finished = || {
        event(CommittedPayload::ShellFinished {
            shell_id: "shell_1".into(),
            msg_id: "msg_1".into(),
            command: "ls".to_owned(),
            outcome: ExecOutcome::new(4, String::new()).with_exit_code(Some(0)),
        })
    };
    let mut app = in_auto();
    app.apply(started());
    app.apply(finished());
    assert!(app.reviews.waiting.is_none(), "nothing is up for review");

    let since = Instant::now().checked_sub(Duration::from_millis(1100));
    app.reviews.waiting = since;
    app.apply(started());
    app.apply(finished());
    assert_eq!(
        app.reviews.waiting, since,
        "a call of the model's still waits"
    );
}
