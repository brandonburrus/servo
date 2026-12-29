use super::*;
use crate::testing::{Reply, Stage};

const TEXT: &str = "\
---
name: fix
description: Fix one thing
inputs:
  what (text): What to fix
  plan (file, optional): What to go by
---

# Fix

Fix {{what}}.
";

fn stage(text: &str) -> (Arc<Stage>, HostContext) {
    let stage = Stage::new("fix", text, |_, _| Reply::Says("done"));
    let support = stage.workflows.host().expect("a host").clone();
    let host = HostContext::new()
        .with_project(stage.path("project"), true)
        .with_extension(support);
    (stage, host)
}

async fn ready(stage: &Stage, host: &HostContext, words: &[&str]) -> Result<Ready> {
    let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    Ready::new(host, &stage.path("project"), "fix", &words).await
}

#[tokio::test]
async fn it_starts_and_says_how_it_stands() {
    let (stage, host) = stage(TEXT);
    assert!(stands(stage.as_ref()).is_none());
    let fix = ready(&stage, &host, &["what=the cart"])
        .await
        .expect("it is right");
    fix.start(Arc::clone(&stage) as _).await.expect("it starts");
    stage.stands(WorkflowState::Finished).await;
    let (state, reason) = stands(stage.as_ref()).expect("a run");
    assert_eq!((state, reason), (WorkflowState::Finished, None));
    assert_eq!(stage.tasks()[0].1, "Fix the cart.");
    assert_eq!(stage.logged()[0], "workflow.asked");
}

#[tokio::test]
async fn what_keeps_it_from_starting_is_said_before() {
    let refused = |text: String, words: &'static [&'static str]| async move {
        let (stage, host) = stage(&text);
        match ready(&stage, &host, words).await {
            Ok(_) => panic!("it is ready"),
            Err(refused) => refused.message().to_owned(),
        }
    };
    let is_in = |said: String, why: &str| assert!(said.contains(why), "{said}");
    is_in(refused(TEXT.to_owned(), &[]).await, "`what` is missing");
    is_in(refused(TEXT.to_owned(), &["it"]).await, "not `name=value`");
    let no_file = refused(TEXT.to_owned(), &["what=a", "plan=none.md"]).await;
    is_in(no_file, "a file that cannot be read");
    is_in(
        refused(TEXT.replace("{{what}}", "{{who}}"), &["what=a"]).await,
        "who",
    );
    let nobody = TEXT.replace("# Fix\n", "# Fix\n\n- agent: nobody\n");
    is_in(
        refused(nobody, &["what=a"]).await,
        "no agent is called nobody",
    );
    let asks = TEXT.replace(
        "# Fix\n",
        "# All\n\n## Sure\n\n- ask: yes, no\n\nSure?\n\n## Fix\n",
    );
    is_in(
        refused(asks, &["what=a"]).await,
        "asks the user something at Sure",
    );
}
