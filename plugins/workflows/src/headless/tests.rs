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

const REVIEW: &str = "\
---
name: fix
description: Review one pull request
inputs:
  url (text): Its address
  size (number, default 2): How large it is
  plan (file, optional): What to go by
progress: 3 steps
limits: { time: 10m }
---

# Look

Look at {{url}}.

# Say
- run: printf 'saw %s' {{url}}
";

fn begins(inputs: &[(&str, &str, bool)]) -> RunWorkflow {
    let inputs = inputs.iter();
    let inputs = inputs.map(|(name, value, from_item)| {
        RunInput::new(*name, vec![(*value).to_owned()]).with_from_item(*from_item)
    });
    RunWorkflow::new("fix", inputs.collect())
}

async fn look(
    stage: &Stage,
    host: &HostContext,
    run: &RunWorkflow,
) -> Result<(Ready, WorkflowOutlook)> {
    Ready::of_run(host, &stage.path("project"), run).await
}

#[tokio::test]
async fn an_automation_starts_what_was_approved_and_nothing_else() {
    let (stage, host) = stage(REVIEW);
    let before = begins(&[("url", "{{item.url}}", true)]);
    let (_, known) = look(&stage, &host, &before).await.expect("it is right");
    assert_eq!(known.steps, ["Look", "Say: runs printf 'saw %s' {{url}}"]);
    assert_eq!(known.limits, "10m");
    let progress = known.progress.as_deref();
    assert_eq!(
        progress,
        Some("after every 3 steps, which the limits do not count")
    );

    let hostile = "x'; echo gone > here #";
    let run = begins(&[("url", hostile, true)]).with_sha256(Some(known.sha256.clone()));
    let (ready, again) = look(&stage, &host, &run).await.expect("it is right");
    assert_eq!(again.sha256, known.sha256);
    ready
        .start(Arc::clone(&stage) as _)
        .await
        .expect("it starts");
    stage.stands(WorkflowState::Finished).await;
    let task = stage.tasks()[0].1.clone();
    assert!(task.starts_with("Look at `url` (below)."), "{task}");
    assert!(task.contains("from outside"), "{task}");
    assert!(!stage.path("project/here").exists());

    // Between the look and the start somebody changed a file.
    let (late, _) = look(&stage, &host, &run).await.expect("it is right");
    let file = stage.path("project/.servo/workflows/fix/notes.md");
    std::fs::write(file, "more").expect("written");
    let said = late.start(Arc::clone(&stage) as _).await;
    let said = said.expect_err("it is another one").message().to_owned();
    assert_eq!(said, "the workflow fix is not the one that was approved");
    let (_, other) = look(&stage, &host, &before).await.expect("it is right");
    assert_ne!(other.sha256, known.sha256);
}

#[tokio::test]
async fn an_automation_cannot_have_every_workflow() {
    let (stage, host) = stage(REVIEW);
    let refused = |run: RunWorkflow| {
        let (stage, host) = (Arc::clone(&stage), host.clone());
        async move {
            match look(&stage, &host, &run).await {
                Ok(_) => panic!("it is ready"),
                Err(refused) => refused.message().to_owned(),
            }
        }
    };
    let is_in = |said: String, why: &str| assert!(said.contains(why), "{said}");
    is_in(refused(begins(&[])).await, "`url` is missing");
    let file = begins(&[("url", "a", false), ("plan", "{{item.text}}", true)]);
    is_in(
        refused(file).await,
        "plan is file, and what a check found can only",
    );
    let other = begins(&[("url", "a", false), ("who", "{{item.id}}", true)]);
    is_in(refused(other).await, "who is no input");
    let size = begins(&[("url", "a", false), ("size", "big", false)]);
    is_in(refused(size).await, "size has to be a number");
    is_in(
        refused(RunWorkflow::new("../fix", Vec::new())).await,
        "not the name",
    );
    stage.trusted.lock().expect("a lock").clear();
    let new = begins(&[("url", "a", false)]);
    is_in(
        refused(new).await,
        "is new in this project and not trusted yet",
    );
}

/// Nobody is there to say that it may run anyway.
#[tokio::test]
async fn an_automation_is_not_started_past_what_its_check_found() {
    let text = REVIEW.replace("Look at", "- read only\n\nLook at");
    let (stage, host) = stage(&text.replace("# Look\n\n-", "# Look\n-"));
    let run = begins(&[("url", "a", false)]);
    let (ready, _) = look(&stage, &host, &run).await.expect("it is right");
    let loose = ready.unconfined().await.expect_err("nothing holds it");
    assert!(loose.message().contains("Look should only read"));
    stage
        .sandbox
        .is_off
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let said = ready.start(Arc::clone(&stage) as _).await;
    let said = said.expect_err("nothing holds it").message().to_owned();
    assert!(said.contains("Look should only read"), "{said}");
    assert!(stage.questions.lock().expect("a lock").is_empty());
}
