use std::sync::atomic::Ordering;

use servo_agent_plugin_sdk::{FilledInputs, WorkflowState};

use super::*;
use crate::testing::{Desk, Reply, Stage, write};

const FIX: &str = "\
---
name: fix
description: Fix a file
inputs:
  file (file): The file to fix
  goal (text): What is wrong with it
---

# Fix

Fix {{file}}: {{goal}}.
";

fn stage() -> Arc<Stage> {
    let stage = Stage::new("fix", FIX, |_, _| Reply::Works);
    write(&stage.path("project/cart.rs"), "");
    write(&stage.path("project/car park.rs"), "");
    write(&stage.path("project/cars/one.rs"), "");
    write(
        &stage.path("home/workflows/tidy/WORKFLOW.md"),
        "---\nname: tidy\n---\n",
    );
    stage
}

fn session(stage: &Arc<Stage>) -> Arc<dyn SessionHandle> {
    Arc::clone(stage) as _
}

fn named(stage: &Stage) -> Start {
    let workflow = stage.workflows.known("fix").unwrap();
    Start::new(Arc::clone(&stage.workflows), workflow)
}

fn filled(sent: bool, pairs: &[(&str, &str)]) -> FilledInputs {
    let pairs = pairs.iter();
    let values = pairs.map(|(name, value)| ((*name).to_owned(), vec![(*value).to_owned()]));
    FilledInputs::new(sent, values.collect())
}

#[tokio::test]
async fn a_person_starts_one_without_a_question() {
    let stage = stage();
    let desk = Desk::plain();
    let run = named(&stage);
    run.run("file=cart.rs it adds up wrong", &desk, session(&stage))
        .await
        .unwrap();
    assert!(stage.asked.lock().unwrap().is_empty());
    stage.stands(WorkflowState::Running).await;
    let refused = run
        .run("file=cart.rs x", &desk, session(&stage))
        .await
        .unwrap_err();
    assert!(
        refused.message().contains("fix is still"),
        "{}",
        refused.message()
    );
    let manage = Manage::new(Arc::clone(&stage.workflows));
    manage.run("stop", &desk, session(&stage)).await.unwrap();
    stage.stands(WorkflowState::Stopped).await;
}

#[tokio::test]
async fn a_form_asks_for_what_is_missing_until_it_fits() {
    let stage = stage();
    let (desk, _acts) = Desk::new();
    desk.seen.fills.lock().unwrap().extend([
        filled(true, &[("file", "none.rs"), ("goal", "sums")]),
        filled(true, &[("file", "cart.rs"), ("goal", "sums")]),
    ]);
    named(&stage)
        .run("file=cart.rs", &desk, session(&stage))
        .await
        .unwrap();
    {
        let forms = desk.seen.forms.lock().unwrap();
        assert_eq!(forms.len(), 2);
        assert_eq!((&*forms[0].kind, &*forms[0].title), ("Workflows", "Fix"));
        assert_eq!(forms[0].inputs[0].values, ["cart.rs"]);
        // What is only missing has nothing wrong with it yet.
        assert_eq!(forms[0].inputs[1].wrong, None);
        assert!(forms[1].inputs[0].wrong.is_some());
    }
    stage.stands(WorkflowState::Running).await;
    // The conversation has the line with what the form added.
    let log = stage.heard.log.lock().unwrap();
    assert_eq!(log[0].0, "workflow.asked");
    assert_eq!(log[0].1["line"], "/fix file=cart.rs goal=sums");
    let given = |name, value| serde_json::json!({"name": name, "value": value});
    let inputs = [given("file", "cart.rs"), given("goal", "sums")];
    assert_eq!(log[0].1["inputs"], serde_json::json!(inputs));
    assert_eq!(log[1].0, "workflow.started");
}

#[tokio::test]
async fn a_form_that_is_left_puts_its_values_into_the_prompt() {
    let stage = stage();
    let (desk, _acts) = Desk::new();
    let left = filled(false, &[("goal", "the sum")]);
    desk.seen.fills.lock().unwrap().push_back(left);
    let manage = Manage::new(Arc::clone(&stage.workflows));
    manage
        .run("start fix", &desk, session(&stage))
        .await
        .unwrap();
    assert_eq!(
        *desk.seen.filled.lock().unwrap(),
        ["/workflows start fix goal=\"the sum\" "]
    );
    assert!(stage.tasks().is_empty());
}

#[tokio::test]
async fn a_surface_without_forms_says_what_is_missing() {
    let stage = stage();
    let refused = named(&stage)
        .run("", &Desk::plain(), session(&stage))
        .await
        .unwrap_err();
    let lines: Vec<&str> = refused.message().lines().collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].contains("file") && lines[1].contains("goal"),
        "{lines:?}"
    );
}

#[tokio::test]
async fn files_and_names_are_completed() {
    let stage = stage();
    let desk = Desk::plain();
    let start = named(&stage);
    let rows = start.completions("file=@car", &desk, session(&stage)).await;
    let of = |rows: &[Completion]| rows.iter().map(|row| row.value.clone()).collect::<Vec<_>>();
    // One with a space in its name would end at that.
    assert_eq!(of(&rows), ["file=cars/", "file=cart.rs "]);
    assert_eq!(rows[1].label.as_deref(), Some("@cart.rs"));

    let manage = Manage::new(Arc::clone(&stage.workflows));
    let offered = async |args: &str| of(&manage.completions(args, &desk, session(&stage)).await);
    assert_eq!(
        offered("").await,
        ["list", "start ", "save", "resume", "stop", "visualize "]
    );
    assert_eq!(offered("st").await, ["start ", "stop"]);
    // `tidy` cannot be read.
    assert_eq!(offered("start ").await, ["start fix "]);
    assert_eq!(offered("visualize f").await, ["visualize fix"]);
    // What stands for a verb is as good as the verb: there is nothing left to complete.
    assert_eq!(offered("vi").await, ["visualize "]);
    assert_eq!(offered("viz").await, [""; 0]);
    assert_eq!(offered("vis f").await, ["vis fix"]);
    assert_eq!(offered("start fix g").await, ["start fix goal="]);
    assert_eq!(offered("start none g").await, [""; 0]);
    assert_eq!(offered("stop now").await, [""; 0]);
}

#[tokio::test]
async fn workflows_are_listed_and_explained() {
    let stage = stage();
    let desk = Desk::plain();
    let manage = Manage::new(Arc::clone(&stage.workflows));
    for args in ["", "ls"] {
        manage.run(args, &desk, session(&stage)).await.unwrap();
    }
    {
        let printed = desk.seen.printed.lock().unwrap();
        assert_eq!(printed[0], printed[1]);
        assert!(printed[0].contains("fix") && printed[0].contains("does not work"));
    }
    for args in ["start", "stop", "start none", "dance"] {
        let refused = manage.run(args, &desk, session(&stage)).await;
        assert!(refused.is_err(), "{args}");
    }
    let section = manage.help_section().unwrap();
    assert_eq!(section.entries.len(), 1);
    assert_eq!(section.entries[0].insert, "/workflows start fix ");
    assert_eq!(manage.subcommands().len(), VERBS.len());
    let start = named(&stage);
    assert_eq!(start.usage(), "file, goal");
    assert_eq!(start.inputs(), ["file", "goal"]);
    assert!(start.details().contains("- `goal`: What is wrong with it"));
    assert!(start.details().contains("**Steps**\n\n- Fix"));
}

#[tokio::test]
async fn a_read_only_session_starts_none() {
    let stage = stage();
    stage.read_only.store(true, Ordering::Relaxed);
    let refused = named(&stage)
        .run("file=cart.rs x", &Desk::plain(), session(&stage))
        .await;
    assert!(refused.unwrap_err().message().contains("read-only"));
}

#[tokio::test]
async fn a_person_saves_a_run_and_goes_on_with_one() {
    let stage = stage();
    let desk = Desk::plain();
    let manage = Manage::new(Arc::clone(&stage.workflows));
    let refused = manage.run("resume", &desk, session(&stage)).await;
    assert!(refused.is_err(), "there is nothing to go on with");
    let refused = manage.run("save", &desk, session(&stage)).await;
    assert!(refused.is_err(), "there is nothing to save");

    let start = "start fix file=cart.rs it adds up wrong";
    manage.run(start, &desk, session(&stage)).await.unwrap();
    stage.stands(WorkflowState::Running).await;
    let refused = manage.run("save one two", &desk, session(&stage)).await;
    assert!(refused.unwrap_err().message().contains("takes one name"));
    manage
        .run("save mend", &desk, session(&stage))
        .await
        .unwrap();
    let saved = stage.path("project/.servo/workflows/mend/WORKFLOW.md");
    let text = std::fs::read_to_string(saved).unwrap();
    assert!(text.contains("name: mend"), "{text}");

    stage.reopen().await;
    assert!(crate::start::interrupted(stage.as_ref()).is_some());
    manage.run("resume", &desk, session(&stage)).await.unwrap();
    stage.stands(WorkflowState::Running).await;
}

/// The "Hand off to" list says how long a workflow is and what is asked for beside the
/// message, which goes in a text that it must have, or else in any that it takes.
#[test]
fn a_workflow_says_what_a_handoff_to_it_gets() {
    let of = |inputs: &str, body: &str| {
        let text = format!("---\nname: s\ndescription: d\n{inputs}---\n{body}");
        let workflow = crate::file::parse(&text);
        takes(&workflow.unwrap_or_else(|wrong| panic!("{wrong:?}")))
    };
    let both = of(
        "inputs:\n  file (file): F\n  goal (text): G\n  more (text, optional): M\n",
        "\n# Fix\n\nFix it.\n\n# Check\n\nCheck it.\n",
    );
    assert_eq!(both.about, "2 steps, asks for file");
    assert_eq!(both.inputs, ["goal"]);
    let one = of(
        "inputs:\n  more (text, optional): M\n",
        "\n# Fix\n\nFix it.\n",
    );
    assert_eq!(one.about, "1 step");
    assert_eq!(one.inputs, ["more"]);
    let two = of(
        "inputs:\n  goal (text): G\n  plan (text): P\n",
        "\n# Fix\n\nFix it.\n",
    );
    assert_eq!(two.about, "1 step, asks for goal, plan");
    assert_eq!(two.inputs, ["goal", "plan"]);
    let none = of("", "\n# Fix\n\nFix it.\n");
    assert_eq!((none.about.as_str(), none.inputs.len()), ("1 step", 0));
}
