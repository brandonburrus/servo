use servo_agent_plugin_sdk::WorkflowState;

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

#[tokio::test]
async fn a_start_that_was_cut_off_hides_no_run() {
    let stage = Stage::new("one", TEXT, |_, _| Reply::Says("Done."));
    stage.workflow(&["start", "one"]).await;
    stage.stands(WorkflowState::Finished).await;
    stage.reopen().await;
    let runs = runs(&stage.path("session/workflows"));
    // As one leaves it that ended while its question waited.
    fs::create_dir_all(runs.join("2/workflow")).unwrap();
    fs::copy(
        runs.join("1/workflow/WORKFLOW.md"),
        runs.join("2/workflow/WORKFLOW.md"),
    )
    .unwrap();
    let (code, said) = stage.workflow(&["show"]).await;
    assert!(code == 0 && said.starts_with("one: finished"), "{said}");
    let (code, said) = stage.workflow(&["save", "other"]).await;
    assert_eq!(code, 0, "{said}");

    // One that was written down and cannot be read is said.
    fs::create_dir_all(runs.join("3")).unwrap();
    fs::write(runs.join("3/run.json"), "{}").unwrap();
    let (_, said) = stage.workflow(&["show"]).await;
    assert!(said.starts_with("one: finished"), "{said}");
    for words in ["resume", "list"] {
        let (_, said) = stage.workflow(&[words]).await;
        assert!(said.contains("run 3 cannot be read"), "{said}");
    }

    // The next start removes the folder that is none, and nothing else.
    stage.workflow(&["start", "one"]).await;
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(numbers(&runs), [1, 3, 4]);
}
