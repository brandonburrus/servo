use servo_agent_sdk::WorkflowState;

use super::*;
use crate::testing::{Reply, Stage};

const TEXT: &str = "\
---
name: one
description: One step
---

# Do

Do it.
";

#[tokio::test]
async fn a_run_that_was_cut_off_is_news_once() {
    let stage = Stage::new("one", TEXT, |_, _| Reply::Works);
    stage.workflow(&["start", "one"]).await;
    stage.stands(WorkflowState::Running).await;
    let runs = runs(&stage.path("session/workflows"));
    // As a process that was killed leaves it.
    let copy = stage.path("copy/runs");
    fs::create_dir_all(copy.join("1/workflow")).unwrap();
    for file in ["1/run.json", "1/workflow/WORKFLOW.md"] {
        fs::copy(runs.join(file), copy.join(file)).unwrap();
    }
    for is_news in [true, false] {
        let (moment, news) = interrupted(&copy).expect("it was going");
        assert_eq!(moment.run.reason(), Some(EXITED));
        assert!(moment.goes_on(), "it can be resumed");
        assert_eq!(news, is_news);
    }
    let stored = load(&copy, 1).unwrap().stored;
    let at = stored.paused_at_ms.expect("a time");
    assert_eq!(stored.lasted_ms(at + 5_000), at - stored.started_ms);
}

#[test]
fn runs_are_numbered_and_what_cannot_be_read_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let runs = dir.path().join("runs");
    assert!(numbers(&runs).is_empty());
    assert!(interrupted(&runs).is_none());
    assert_eq!(next(&runs).unwrap().0, 1);
    fs::create_dir(runs.join("9")).unwrap();
    fs::create_dir(runs.join("other")).unwrap();
    let (number, at) = next(&runs).unwrap();
    assert_eq!(number, 10);
    assert_eq!(numbers(&runs), [1, 9, 10]);
    assert!(load(&runs, 10).is_err());
    fs::write(at.join("run.json"), "{}").unwrap();
    assert!(load(&runs, 10).is_err());
}
