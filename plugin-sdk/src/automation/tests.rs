use super::{RunRequest, RunState, RunStatus, RunTells, StartRun};
use crate::protocol::{AutomationRun, PermissionMode};

#[test]
fn a_run_is_called_after_its_automation_until_it_has_a_title() {
    let session = RunRequest::new("/project")
        .with_worktree(true)
        .with_permissions(Some(PermissionMode::Manual));
    let run = StartRun::new(session.clone(), AutomationRun::new("news"), "Read the news");
    assert_eq!((run.title.as_str(), run.tells), ("news", RunTells::Always));
    let run = run
        .with_title("Read the news".to_owned())
        .with_tells(RunTells::Never);
    assert_eq!(run.title, "Read the news");
    assert_eq!(run.session, session);
}

#[test]
fn a_status_has_spent_nothing_until_it_says_so() {
    let status = RunStatus::new(RunState::Working)
        .with_tokens(7)
        .with_busy(true);
    assert_eq!(
        (status.cost_micros, status.tokens, status.busy),
        (0, 7, true)
    );
}
