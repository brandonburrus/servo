use servo_agent_sdk::{CancellationToken, WorkflowState};

use super::*;
use crate::testing::{Reply, Stage, write};

const COUNT: &str = "\
---
name: count
description: Count in a file
inputs:
  file (file): Where to count
  rounds (number, default 2): How many times
---

# Look
- repeat: {{rounds}} times

Count in {{file}}.
";

fn given(pairs: &[(&str, &str)]) -> Given {
    let pairs = pairs.iter();
    pairs
        .map(|(name, value)| ((*name).to_owned(), vec![(*value).to_owned()]))
        .collect()
}

fn stage() -> Arc<Stage> {
    let stage = Stage::new("count", COUNT, |_, _| Reply::Works);
    write(&stage.path("project/list.txt"), "one");
    stage
}

async fn start(stage: &Arc<Stage>, name: &str, pairs: &[(&str, &str)]) -> Result<Arc<Live>> {
    let session: Arc<dyn SessionOps> = Arc::clone(stage) as _;
    let who = Who::Person {
        line: "/count",
        is_news: true,
    };
    match stage
        .workflows
        .start(session, who, name, &given(pairs))
        .await?
    {
        Begun::Runs(live) => Ok(live),
        _ => panic!("it did not start"),
    }
}

async fn refused(stage: &Arc<Stage>, name: &str, pairs: &[(&str, &str)]) -> String {
    match start(stage, name, pairs).await {
        Ok(_) => panic!("it started"),
        Err(error) => error.message().to_owned(),
    }
}

#[tokio::test]
async fn every_wrong_input_is_said_at_once_and_nothing_is_left() {
    let stage = stage();
    let said = refused(&stage, "count", &[("rounds", "0"), ("colour", "red")]).await;
    assert!(
        said.contains("colour is no input; there are file, rounds"),
        "{said}"
    );
    assert!(said.contains("file"), "{said}");
    let said = refused(&stage, "count", &[("file", "list.txt"), ("rounds", "0")]).await;
    assert_eq!(said, "rounds has to be a whole number from 1, not 0");
    let runs = store::runs(&stage.path("session").join("plugins").join(ID));
    assert!(fs::read_dir(runs).map_or(0, Iterator::count) == 0);
}

#[tokio::test]
async fn a_file_has_to_be_one_that_can_be_read() {
    let stage = stage();
    let said = refused(&stage, "count", &[("file", "gone.txt")]).await;
    assert!(said.contains("cannot be read: gone.txt"), "{said}");
    let said = refused(&stage, "count", &[("file", ".")]).await;
    assert!(said.contains("has to be a file"), "{said}");
    // The `@` of a mention, and a path from the root, are the same file.
    let whole = stage.path("project/list.txt");
    let whole = whole.to_str().expect("UTF-8");
    for named in ["@list.txt", whole] {
        let session: Arc<dyn SessionOps> = Arc::clone(&stage) as _;
        let value = file(named, session.as_ref(), &Closed::default()).expect("a file");
        assert_eq!(value, Value::Text("list.txt".to_owned()));
        let denied = Closed::new(vec![stage.path("project")], None);
        let said = file(named, session.as_ref(), &denied).expect_err("it is denied");
        assert!(said.contains("may not read"), "{said}");
    }
}

#[tokio::test]
async fn a_yes_of_the_person_trusts_a_new_one() {
    let stage = stage();
    stage.trusted.lock().expect("a lock").clear();
    let live = start(&stage, "count", &[("file", "list.txt")]).await;
    assert!(live.is_ok());
    assert_eq!(*stage.trusted.lock().expect("a lock"), ["count"]);
    assert!(stage.asked.lock().expect("a lock").is_empty());
    stage.stands(WorkflowState::Running).await;
}

#[tokio::test]
async fn a_no_to_the_model_trusts_nothing() {
    let stage = stage();
    stage.trusted.lock().expect("a lock").clear();
    stage
        .says_no
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let session: Arc<dyn SessionOps> = Arc::clone(&stage) as _;
    let who = Who::Model {
        call: None,
        cancel: &CancellationToken::new(),
    };
    let given = given(&[("file", "list.txt")]);
    let begun = stage.workflows.start(session, who, "count", &given).await;
    assert!(begun.is_err());
    assert!(stage.trusted.lock().expect("a lock").is_empty());
}

#[tokio::test]
async fn one_that_is_not_there_is_answered_with_those_that_are() {
    let stage = stage();
    let said = refused(&stage, "cuont", &[]).await;
    assert_eq!(said, "there is no workflow called cuont; there are count");
}
