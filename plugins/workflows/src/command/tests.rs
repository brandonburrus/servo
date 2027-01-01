use std::sync::atomic::Ordering;

use servo_agent_plugin_sdk::WorkflowState;

use super::*;
use crate::testing::{Reply, Stage, write};

const TWO: &str = "\
---
name: two
description: Plan it, then try it
inputs:
  what (text): What to do
  times (number, default 2): How often
---

# Plan
- outputs: tasks (list), size (number)

Plan {{what}}.

# Try
- for each: task in Plan.tasks

## Rounds
- repeat: up to {{times}} times, until Check.passed = yes

### Work

Do {{task}}.

### Check
- run: test -n {{task}}

# Tell

Say how it went: {{all Work.answer}}
";

fn two(step: &str) -> Reply {
    match step.split('#').next().unwrap_or(step) {
        "Plan" => Reply::Gives("tasks=one\ntasks=two\nsize=2"),
        "Work" => Reply::Says("worked"),
        _ => Reply::Says("It went well."),
    }
}

#[tokio::test]
async fn a_workflow_runs_from_start_to_end() {
    let stage = Stage::new("two", TWO, |step, _| two(step));
    let (code, said) = stage.workflow(&["start", "two", "what=a cart"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(said.starts_with("Started two."), "{said}");
    stage.stands(WorkflowState::Finished).await;

    let tasks = stage.tasks();
    let steps: Vec<&str> = tasks.iter().map(|(step, _)| step.as_str()).collect();
    assert_eq!(steps.len(), 4, "{steps:?}");
    assert_eq!(steps[0], "Plan");
    assert!(tasks[0].1.contains("a cart"), "{}", tasks[0].1);
    assert_eq!(steps[3], "Tell");

    let news = stage.news();
    let [news] = news.as_slice() else {
        panic!("{news:?}");
    };
    assert!(news.wakes);
    assert!(news.facts[0].contains("two has finished"), "{news:?}");
    assert!(
        news.words
            .as_deref()
            .is_some_and(|it| it.contains("It went well.")),
        "{news:?}"
    );
    assert_eq!(stage.logged(), ["workflow.started", "workflow.ended"]);

    let (_, table) = stage.workflow(&["show"]).await;
    assert!(table.contains("Plan"), "{table}");
    let (_, step) = stage.workflow(&["show", "Tell"]).await;
    assert!(step.contains("It went well."), "{step}");
    let (code, json) = stage.workflow(&["show", "--json"]).await;
    assert_eq!(code, 0);
    let graph: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(graph["state"], "finished");
    assert_eq!(graph["steps"][0]["id"], "Plan");
    assert_eq!(graph["steps"][0]["outputs"]["size"], 2);
    let (_, list) = stage.workflow(&["list"]).await;
    assert!(list.contains("what, [times]"), "{list}");
    assert!(list.contains("finished"), "{list}");
}

#[tokio::test]
async fn the_owner_is_asked_first_and_nothing_is_left_of_a_no() {
    let stage = Stage::new("two", TWO, |step, _| two(step));
    stage.says_no.store(true, Ordering::Relaxed);
    let (code, said) = stage.workflow(&["start", "two", "what=it"]).await;
    assert_eq!((code, said.as_str()), (2, "error: the owner said no\n"));
    {
        let asked = stage.asked.lock().expect("a lock");
        assert_eq!(asked[0].question, "Start Two workflow?");
        assert!(asked[0].keeps && !asked[0].asks);
        let start = asked[0].workflow.as_ref().expect("in parts");
        assert_eq!(start.inputs.len(), 2);
        assert!(start.diagram.contains("{{\""), "{}", start.diagram);
        let about = asked[0].about.join("\n");
        for part in [
            "Plan it, then try it",
            "what = it",
            "times = 2",
            "    Check: runs",
            "No limit on cost or time",
        ] {
            assert!(about.contains(part), "{part} is not in\n{about}");
        }
    }
    assert!(!stage.path("session/workflows/runs/1").exists());
    assert!(stage.tasks().is_empty());
}

#[tokio::test]
async fn a_workflow_that_is_new_is_trusted_with_the_yes() {
    let stage = Stage::new("two", TWO, |step, _| two(step));
    stage.trusted.lock().expect("a lock").clear();
    let (code, _) = stage.workflow(&["start", "two", "what=it"]).await;
    assert_eq!(code, 0);
    let asked = stage.asked.lock().expect("a lock").clone();
    assert!(asked[0].asks && asked[0].keeps);
    assert!(asked[0].about[1].contains("new in this project"));
    assert_eq!(*stage.trusted.lock().expect("a lock"), ["two"]);
}

#[tokio::test]
async fn inputs_that_do_not_fit_are_all_named() {
    let stage = Stage::new("two", TWO, |step, _| two(step));
    let (code, said) = stage
        .workflow(&["start", "two", "times=0", "color=red"])
        .await;
    assert_eq!(code, 2);
    for part in ["`what` is missing", "color is no input"] {
        assert!(said.contains(part), "{said}");
    }
    let (_, said) = stage.workflow(&["start", "two", "what=x", "times=0"]).await;
    assert!(
        said.contains("times has to be a whole number from 1"),
        "{said}"
    );
    let (_, said) = stage.workflow(&["start", "none"]).await;
    assert!(
        said.contains("no workflow called none; there are two"),
        "{said}"
    );
}

const ONE: &str = "\
---
name: one
description: One command that fails, and what comes after it
---

# Test
- run: echo it broke; exit 3

# After

Go on.
";

#[tokio::test]
async fn a_failed_step_is_reported_and_repaired() {
    let stage = Stage::new("one", ONE, |_, _| Reply::Says("fine"));
    stage.workflow(&["start", "one"]).await;
    stage.stands(WorkflowState::Blocked).await;
    let news = stage.news();
    assert_eq!(news.len(), 1);
    assert!(news[0].facts[0].contains("exited with code 3"), "{news:?}");
    assert_eq!(news[0].words.as_deref(), Some("it broke"));

    // One workflow at a time, also while it waits.
    let (code, said) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("one is still blocked"), "{said}");

    let (code, said) = stage.workflow(&["show", "After"]).await;
    assert_eq!(
        (code, said.contains("has not started")),
        (2, true),
        "{said}"
    );
    let (code, _) = stage.workflow(&["redo", "test"]).await;
    assert_eq!(code, 0);
    // It is blocked before the redo and after it, so its news say when it is.
    for _ in 0..200 {
        if stage.news().len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(stage.news()[1].facts[0].contains("Test#2"));
    let (code, said) = stage.workflow(&["skip", "Test#2"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(stage.tasks().len(), 1);
    assert_eq!(
        stage.logged(),
        [
            "workflow.started",
            "workflow.step_failed",
            "workflow.step_failed",
            "workflow.ended"
        ]
    );
}

#[tokio::test]
async fn an_agent_that_works_is_stopped_with_its_run() {
    let text = "---\nname: long\ndescription: It takes long\n---\n\n# Work\n\nWork.\n";
    let stage = Stage::new("long", text, |_, _| Reply::Works);
    stage.workflow(&["start", "long"]).await;
    for _ in 0..200 {
        if !stage.tasks().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let (code, said) = stage.workflow(&["stop"]).await;
    assert_eq!((code, said.as_str()), (0, "Stopped long.\n"));
    stage.stands(WorkflowState::Stopped).await;
    // Whoever stopped it knows.
    assert!(stage.news().is_empty());
    // The session ends later, and the run has ended only once.
    stage.reopen().await;
    let logged = stage.logged();
    let ended = logged.iter().filter(|kind| *kind == "workflow.ended");
    assert_eq!(ended.count(), 1, "{logged:?}");
    let (code, said) = stage.workflow(&["stop"]).await;
    assert_eq!((code, said.contains("no workflow is running")), (2, true));
    // The next one gets the next number, and the first can still be looked at.
    stage.workflow(&["start", "long"]).await;
    let (_, first) = stage.workflow(&["show", "--run", "1"]).await;
    assert!(first.contains("stopped"), "{first}");
}

#[tokio::test]
async fn a_result_that_does_not_fit_fails_the_step() {
    let text = "---\nname: score\ndescription: Give a score\n---\n\n# Rate\n- outputs: score \
                (number)\n\nRate it.\n";
    let stage = Stage::new("score", text, |step, _| match step {
        "Rate" => Reply::Gives("score=high"),
        "Rate#2" => Reply::Says("I could not."),
        _ => Reply::Fails("the provider is down"),
    });
    stage.workflow(&["start", "score"]).await;
    let reasons = [
        "was refused",
        "without handing back",
        "the provider is down",
    ];
    for (at, reason) in reasons.iter().enumerate() {
        for _ in 0..200 {
            if stage.news().len() > at {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let news = stage.news()[at].clone();
        assert!(news.facts[0].contains(reason), "{news:?}");
        if at < 2 {
            let step = if at == 0 { "Rate" } else { "Rate#2" };
            stage.workflow(&["redo", step]).await;
        }
    }
    let (code, said) = stage.workflow(&["finish", "Rate#3", "score=nine"]).await;
    assert_eq!(
        (code, said.contains("has to be a number")),
        (2, true),
        "{said}"
    );
    let (code, _) = stage
        .line(&["finish", "Rate#3", "score=-"], Some("9\n"))
        .await;
    assert_eq!(code, 0);
    stage.stands(WorkflowState::Finished).await;
}

#[tokio::test]
async fn a_step_hands_back_with_the_same_command() {
    let text = "---\nname: score\ndescription: Give a score\n---\n\n# Rate\n- outputs: score \
                (number), notes (list)\n\nRate it.\n";
    let stage = Stage::new("score", text, |_, _| Reply::Works);
    stage.workflow(&["start", "score"]).await;
    let assignment = loop {
        let agents = stage.agents.lock().expect("a lock").first().cloned();
        if let Some(agent) = agents {
            break agent.spec.assignment.clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    let closing = assignment.as_ref().and_then(|it| it.closing());
    assert!(closing.is_some_and(|it| it.contains("finish score=<number> notes=<text>")));
    // From here on the session is the step's.
    *stage.assignment.lock().expect("a lock") = assignment;
    let (code, said) = stage.workflow(&["finish", "score=two"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("error: score has to be a number"), "{said}");
    assert!(said.contains("hint: nothing was handed back"), "{said}");
    let (code, _) = stage
        .workflow(&["finish", "score=2", "notes=a", "notes=b"])
        .await;
    assert_eq!(code, 0);
    let (code, said) = stage.workflow(&["start", "score"]).await;
    assert_eq!((code, said.contains("only hand back")), (2, true));
}

#[tokio::test]
async fn a_file_has_to_be_there_and_to_be_readable() {
    let text = "---\nname: read\ndescription: Read a file\ninputs:\n  file (file): The \
                file\n---\n\n# Read\n- run: cat {{file}}\n";
    let stage = Stage::new("read", text, |_, _| Reply::Works);
    write(&stage.path("project/a b.txt"), "hello");
    write(&stage.path("project/secret/key"), "hidden");
    for (file, why) in [
        ("file=none", "cannot be read"),
        ("file=.", "has to be a file"),
        ("file=secret/key", "may not read"),
    ] {
        let (code, said) = stage.workflow(&["start", "read", file]).await;
        assert_eq!((code, said.contains(why)), (2, true), "{said}");
    }
    let (code, said) = stage.workflow(&["start", "read", "file=@a b.txt"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(stage.news()[0].words.as_deref(), Some("hello"));
}

#[tokio::test]
async fn a_draft_in_the_temporary_folder_runs_and_is_always_asked_for() {
    let stage = Stage::new("one", ONE, |_, _| Reply::Says("fine"));
    let draft = stage.path("session/tmp/draft");
    let text = "---\nname: draft\ndescription: A draft\n---\n\n# Say\n- run: echo hi\n";
    write(&draft.join("WORKFLOW.md"), text);
    let path = draft.to_str().expect("text");
    let (code, said) = stage.workflow(&["check", path]).await;
    assert_eq!((code, said.as_str()), (0, "draft is right.\n"));
    let (code, _) = stage.workflow(&["start", path]).await;
    assert_eq!(code, 0);
    assert!(!stage.asked.lock().expect("a lock")[0].keeps);
    stage.stands(WorkflowState::Finished).await;
    write(&draft.join("WORKFLOW.md"), "# Say\n- agent: nobody\n");
    let (code, said) = stage.workflow(&["check", path]).await;
    assert_eq!(code, 1, "{said}");
    let project = stage.path("project/.servo/workflows/one");
    let (code, _) = stage
        .workflow(&["check", project.to_str().expect("text")])
        .await;
    assert_eq!(code, 2);
}

#[test]
fn a_line_is_read_or_refused() {
    let read = |line: &str| parse_line(&line.split(' ').map(str::to_owned).collect::<Vec<_>>());
    assert_eq!(read("ls"), Ok(Request::List));
    let show = |step: Option<&str>, run, json| Request::Show {
        step: step.map(str::to_owned),
        run,
        json,
    };
    assert_eq!(read("show"), Ok(show(None, None, false)));
    assert_eq!(
        read("show Test --run 2"),
        Ok(show(Some("Test"), Some(2), false))
    );
    assert_eq!(read("show --run=2 --json"), Ok(show(None, Some(2), true)));
    for wrong in [
        "",
        "run",
        "list all",
        "start",
        "start --now",
        "redo",
        "redo a b",
        "show --run",
        "show \
         --run x",
        "show a b",
        "show --all",
        "show a --json",
    ] {
        assert!(read(wrong).is_err(), "{wrong}");
    }
}

/// A model that wants to see a workflow need not look for its file.
#[tokio::test]
async fn read_prints_the_file_of_a_workflow_and_where_it_is() {
    let stage = Stage::new("one", ONE, |_, _| Reply::Works);
    let (code, list) = stage.workflow(&["list"]).await;
    assert_eq!(code, 0, "{list}");
    assert!(list.contains("`workflow read <name>`"), "{list}");
    let (code, said) = stage.workflow(&["read", "one"]).await;
    assert_eq!(code, 0, "{said}");
    let (path, text) = said.split_once("\n\n").expect("a path and a text");
    let (text, wanted) = (text.trim_end(), ONE.trim_end());
    assert!(path.ends_with("/one/WORKFLOW.md"), "{path}");
    assert_eq!(text, wanted);

    let folder = std::path::Path::new(path).parent().expect("a folder");
    write(&folder.join("scripts/check.py"), "print(1)");
    let (_, said) = stage.workflow(&["read", "one"]).await;
    let files = "\n\nOther files:\n- scripts/check.py";
    assert!(said.trim_end().ends_with(files), "{said}");

    let (code, said) = stage.workflow(&["read", "none"]).await;
    assert_eq!(code, 2, "{said}");
    let found = stage.workflows.find("one", None).expect("a workflow");
    let denied = definition(&found, &Closed::new(vec![found.at.path()], None)).unwrap_err();
    assert!(denied.message().contains("may not read"), "{denied:?}");
}

#[test]
fn the_guide_has_an_example_that_works() {
    let workflow = guides_example();
    assert_eq!(crate::check(&workflow), []);
}

#[tokio::test]
async fn a_start_asks_by_itself_and_only_a_redo_acts() {
    let stage = Stage::new("one", ONE, |_, _| Reply::Works);
    let command = WorkflowCommand::new(Arc::clone(&stage.workflows));
    let effect = async |line: &str| {
        let argv: Vec<String> = line.split(' ').map(str::to_owned).collect();
        command.effect(&argv).await
    };
    assert_eq!(effect("start one").await, CommandEffect::Session);
    assert_eq!(effect("redo --help").await, CommandEffect::Session);
    assert_eq!(effect("redo Test").await, CommandEffect::Acts);
}
