use std::fs;
use std::sync::atomic::Ordering::Relaxed;

use servo_agent_plugin_sdk::WorkflowState;

use super::*;
use crate::testing::{Reply, Stage, write};

const FILE_TEXT: &str = "\
---
name: tidy
description: Tidy up
limits: { requests: 10 }
---

# Look

- run: sleep 60

# Report

Report {{Look.output}}.
";

async fn begun(text: &str) -> Arc<Stage> {
    let stage = Stage::new("tidy", text, |_, _| Reply::Says("Done."));
    let (code, said) = stage.workflow(&["start", "tidy"]).await;
    assert_eq!(code, 0, "{said}");
    stage.asked.lock().unwrap().clear();
    stage
}

fn edit(stage: &Stage, from: &str, to: &str) {
    let at = stage.path("session/tmp/runs/1/tidy/WORKFLOW.md");
    let text = fs::read_to_string(&at).unwrap();
    assert!(text.contains(from), "{text}");
    fs::write(at, text.replace(from, to)).unwrap();
}

#[tokio::test]
async fn a_run_goes_on_by_the_workflow_that_its_session_edited() {
    let stage = begun(FILE_TEXT).await;
    let (_, said) = stage.workflow(&["show"]).await;
    assert!(said.contains("session/tmp/runs/1/tidy"), "{said}");
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(
        (code, said.trim()),
        (0, "Nothing differs from what the run goes by.")
    );

    edit(
        &stage,
        "Report {{Look.output}}.",
        "Report {{Look.nothing}}.",
    );
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("tidy/WORKFLOW.md:"), "{said}");
    assert!(!stage.path("session/workflows/runs/1/workflow-1").exists());

    edit(
        &stage,
        "Report {{Look.nothing}}.",
        "Tell of it.\n\n# More\n\nMore.",
    );
    write(&stage.path("session/tmp/runs/1/tidy/assets/new.txt"), "x");
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(
        said.contains("- Report: text\n- More is new\n- files: assets/new.txt"),
        "{said}"
    );
    assert!(stage.asked.lock().unwrap().is_empty());
    assert_eq!(stage.logged().last().unwrap(), "workflow.changed");
    assert!(
        stage
            .path("session/workflows/runs/1/workflow-1/assets/new.txt")
            .is_file()
    );
    let session: Arc<dyn SessionOps> = Arc::clone(&stage) as _;
    stage.workflows.stop(session.as_ref(), false).await.unwrap();
    assert_eq!(stage.workflow(&["change"]).await.0, 2);
}

#[tokio::test]
async fn only_the_owner_raises_a_limit() {
    let stage = begun(FILE_TEXT).await;
    edit(&stage, "requests: 10", "requests: 20");
    stage.says_no.store(true, Relaxed);
    assert_eq!(stage.workflow(&["change"]).await.0, 2);
    assert_eq!(stage.heard.limits.lock().unwrap().requests, Some(10));
    stage.says_no.store(false, Relaxed);
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(
        said.contains("- limits: 20 requests, before 10 requests"),
        "{said}"
    );
    assert_eq!(stage.heard.limits.lock().unwrap().requests, Some(20));
    let asked = stage.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].question, "Raise the limits of the workflow tidy?");
    assert!(!asked[0].keeps);
}

#[tokio::test]
async fn a_run_is_changed_while_it_is_interrupted() {
    let stage = begun(FILE_TEXT).await;
    stage.reopen().await;
    fs::remove_dir_all(stage.path("session/tmp/runs")).unwrap();
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("so edit it there"), "{said}");
    edit(&stage, "sleep 60", "echo hello");
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("`workflow resume`"), "{said}");
    assert_eq!(stage.workflow(&["resume"]).await.0, 0);
    stage.stands(WorkflowState::Finished).await;
    assert!(stage.tasks()[0].1.contains("hello"));
}

#[tokio::test]
async fn a_change_does_not_leave_the_sessions_folder() {
    let stage = begun(FILE_TEXT).await;
    let at = stage.path("session/tmp/runs/1/tidy");
    fs::remove_dir_all(&at).unwrap();
    let elsewhere = stage.path("elsewhere");
    write(&elsewhere.join("WORKFLOW.md"), FILE_TEXT);
    std::os::unix::fs::symlink(&elsewhere, &at).unwrap();
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("is a link"), "{said}");
}

#[tokio::test]
async fn a_workflow_is_saved_after_a_yes() {
    let stage = begun(FILE_TEXT).await;
    edit(&stage, "Report {{Look.output}}.", "Tell of it.");
    assert_eq!(stage.workflow(&["change"]).await.0, 0);
    let saved = |name: &str| {
        let at = format!("project/.servo/workflows/{name}/WORKFLOW.md");
        fs::read_to_string(stage.path(&at)).unwrap_or_default()
    };
    assert!(!saved("tidy").contains("Tell of it."));
    stage.says_no.store(true, Relaxed);
    assert_eq!(stage.workflow(&["save"]).await.0, 2);
    assert!(!saved("tidy").contains("Tell of it."));
    stage.says_no.store(false, Relaxed);
    let (code, said) = stage.workflow(&["save"]).await;
    assert_eq!(
        (code, said.trim()),
        (0, "Saved it to .servo/workflows/tidy.")
    );
    assert!(saved("tidy").contains("Tell of it."));

    assert_eq!(stage.workflow(&["save", "neat"]).await.0, 0);
    assert!(saved("neat").starts_with("---\nname: neat\n"));
    assert!(stage.trusted.lock().unwrap().contains(&"neat".to_owned()));
    let (code, said) = stage.workflow(&["check", "neat"]).await;
    assert_eq!(code, 0, "{said}");
    let (code, said) = stage.workflow(&["save", "neat"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("called neat already"), "{said}");
    assert_eq!(stage.workflow(&["save", "../x"]).await.0, 2);
    let shelf = fs::read_dir(stage.path("project/.servo/workflows")).unwrap();
    assert_eq!(shelf.count(), 2, "nothing is left beside them");

    let session = stage.as_ref();
    let global = stage
        .workflows
        .save(session, Some("own"), Scope::User, None);
    global.await.unwrap();
    assert!(stage.path("home/workflows/own/WORKFLOW.md").is_file());
}

const LOOP: &str = "\
---
name: tidy
description: Tidy up
---

# Loop

- repeat: 3 times

## Fix

- keep agent
- outputs: note

Fix it. {{Look.output}}

## Look

- run: printf 'worse than before' && sleep 0.2
";

/// Each agent, with what it was told after its first task.
fn agents(stage: &Stage) -> Vec<Vec<String>> {
    let agents = stage.agents.lock().unwrap();
    let told = agents
        .iter()
        .map(|agent| agent.told.lock().unwrap().clone());
    told.collect()
}

async fn told(stage: &Stage, count: usize) {
    let all = |agents: Vec<Vec<String>>| agents.iter().map(|told| told.len() + 1).sum::<usize>();
    while all(agents(stage)) < count {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn one_agent_does_every_round() {
    let stage = Stage::new("tidy", LOOP, |_, _| Reply::Gives("note=done"));
    stage.workflow(&["start", "tidy"]).await;
    stage.stands(WorkflowState::Finished).await;
    let agents = agents(&stage);
    let [told] = agents.as_slice() else {
        panic!("{agents:?}");
    };
    assert_eq!(told.len(), 2);
    assert!(
        told[0].starts_with("Fix it. `Look.output` (below)"),
        "{told:?}"
    );
    assert!(told[0].contains("worse than before"), "{told:?}");
    assert!(told[0].contains("workflow finish note=<text>"), "{told:?}");
}

#[tokio::test]
async fn it_goes_on_after_a_restart_and_a_new_text() {
    let stage = Stage::new("tidy", LOOP, |_, spec| {
        match spec.task.contains("worse") && !spec.task.contains("Mend") {
            true => Reply::Works,
            false => Reply::Gives("note=done"),
        }
    });
    stage.workflow(&["start", "tidy"]).await;
    told(&stage, 2).await;
    stage.reopen().await;
    stage.workflow(&["show"]).await;
    edit(&stage, "Fix it.", "Mend it.");
    assert_eq!(stage.workflow(&["change"]).await.0, 0);
    let (code, said) = stage.workflow(&["resume"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    let agents = agents(&stage);
    assert_eq!(agents.len(), 1, "{agents:?}");
    assert_eq!(agents[0].len(), 3);
    assert!(agents[0][1].starts_with("Mend it."), "{agents:?}");
}

#[tokio::test]
async fn another_setting_needs_a_new_agent() {
    let stage = Stage::new("tidy", LOOP, |_, _| Reply::Gives("note=done"));
    stage.workflow(&["start", "tidy"]).await;
    told(&stage, 1).await;
    stage.workflow(&["show"]).await;
    edit(&stage, "- keep agent", "- keep agent\n- effort: high");
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    let agents = agents(&stage);
    assert_eq!(agents.len(), 2, "{agents:?}");
    assert_eq!(agents[0].len() + agents[1].len(), 1);
}

#[tokio::test]
async fn what_a_run_uses_stays_as_it_was_when_it_started() {
    let text = "---\nname: tidy\ndescription: x\nuses: { workflows: [two] }\n---\n\
                # Look\n- run: sleep 60\n# Use\n- workflow: two\n# End\n\nTell.\n";
    let used = "---\nname: two\ndescription: x\n---\n# Go\n- run: say.py\n";
    let stage = Stage::new("tidy", text, |_, _| Reply::Says("Done."));
    let two = stage.path("project/.servo/workflows/two");
    write(&two.join("WORKFLOW.md"), used);
    write(&two.join("scripts/say.py"), "print('before')\n");
    let (code, said) = stage.workflow(&["start", "tidy"]).await;
    assert_eq!(code, 0, "{said}");

    write(&two.join("scripts/say.py"), "print('after')\n");
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(
        (code, said.trim()),
        (0, "Nothing differs from what the run goes by.")
    );
    // Also when it would not work any more.
    write(&two.join("WORKFLOW.md"), "broken");
    edit(&stage, "Tell.", "Tell more.");
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(!said.contains("say.py"), "{said}");
    let runs = stage.path("session/workflows/runs/1");
    let script = runs.join("workflow-1.uses/two/scripts/say.py");
    assert_eq!(fs::read_to_string(script).unwrap(), "print('before')\n");

    // One that the change adds comes from where it is.
    let three = stage.path("project/.servo/workflows/three");
    write(
        &three.join("WORKFLOW.md"),
        &used.replace("two", "three").replace("say.py", "true"),
    );
    edit(&stage, "[two]", "[two, three]");
    edit(&stage, "# End\n", "# More\n- workflow: three\n# End\n");
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(runs.join("workflow-2.uses/three/WORKFLOW.md").is_file());
}
