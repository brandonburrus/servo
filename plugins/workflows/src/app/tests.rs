use std::time::Duration;

use servo_agent_plugin_sdk::{SessionHandle, WorkflowState};

use super::*;
use crate::testing::{Reply, Stage};

const CONVERT: &str = "\
---
name: convert-files
description: Move files to TypeScript
inputs:
  folder (text, default src): Where they are
limits: { cost: 10, time: 2h }
---

# Find
- read only
- outputs: files (list)

List the files in {{folder}}.

# Convert
- for each: file in Find.files
- at once: 3

## Rewrite

Rewrite {{file}}.

## Test
- run: echo testing {{file}}; test {{file}} != b.js

# Tell

Say how it went.
";

async fn convert() -> (Arc<Stage>, App) {
    let stage = Stage::new("convert-files", CONVERT, |step, spec| {
        match step.split('#').next().unwrap_or(step) {
            "Find" => Reply::Gives("files=a.js\nfiles=b.js\nfiles=c.js"),
            "Rewrite" if spec.task.contains("c.js") => Reply::Works,
            _ => Reply::Says("Done with it."),
        }
    });
    let app = App(Arc::clone(&stage.workflows));
    (stage, app)
}

fn session(stage: &Arc<Stage>) -> Arc<dyn SessionHandle> {
    Arc::clone(stage) as Arc<dyn SessionHandle>
}

/// The run once `is` holds of it.
async fn once(app: &App, stage: &Arc<Stage>, is: impl Fn(&WorkflowRun) -> bool) -> WorkflowRun {
    for _ in 0..500 {
        let look = app.run(session(stage)).await.expect("it is read");
        if let Some(run) = look.run.filter(|run| is(run)) {
            return *run;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run never got there");
}

fn spelled(run: &WorkflowRun) -> Vec<String> {
    let rows = run.steps.iter().map(|step| {
        let indent = "  ".repeat(step.depth as usize);
        let input = step.input.as_deref().unwrap_or("-");
        let entries = step
            .entries
            .map(|it| format!(" {} of {}", it.ended, it.all));
        let entries = entries.unwrap_or_default();
        format!("{indent}{} {input} {:?}{entries}", step.name, step.state)
    });
    rows.collect()
}

fn failed_test(run: &WorkflowRun) -> Option<&RunStep> {
    run.steps.iter().find(|step| step.needs_repair)
}

#[tokio::test]
async fn a_run_is_seen_with_its_entries_and_a_step_of_it_is_repaired() {
    let (stage, app) = convert().await;
    let before = app.run(session(&stage)).await.expect("it is read");
    assert_eq!(before, WorkflowLook::new(None));

    let (code, said) = stage.workflow(&["start", "convert-files"]).await;
    assert_eq!(code, 0, "{said}");
    let both = |run: &WorkflowRun| {
        let mut entries = run.steps.iter().filter_map(|step| step.entries);
        failed_test(run).is_some() && entries.any(|entries| entries.ended == 1)
    };
    let run = once(&app, &stage, both).await;
    assert_eq!(
        spelled(&run),
        [
            "Find - Finished",
            "Convert - Running 1 of 3",
            "  Convert a.js Finished",
            "    Rewrite a.js Finished",
            "    Test a.js Finished",
            "  Convert b.js Running",
            "    Rewrite b.js Finished",
            "    Test b.js Failed",
            "  Convert c.js Running",
            "    Rewrite c.js Running",
            "    Test - Waiting",
            "Tell - Waiting",
        ]
    );
    assert_eq!((run.number, run.workflow.as_str()), (1, "convert-files"));
    assert_eq!(run.limits.cost_micros, Some(10_000_000));
    assert_eq!(run.limits.time_ms, Some(7_200_000));
    assert_eq!(run.inputs[0].value, "src");
    assert!(!run.can_save, "it is on a shelf already");
    let find = &run.steps[0];
    assert_eq!(find.says.as_deref(), Some("3 files"));
    assert!(find.agent.is_some() && find.ended_at_ms.is_some());

    let plan: Vec<_> = run
        .plan
        .iter()
        .map(|step| (step.depth, &*step.name))
        .collect();
    let names = [
        (0, "Find"),
        (0, "Convert"),
        (1, "Rewrite"),
        (1, "Test"),
        (0, "Tell"),
    ];
    assert_eq!(plan, names);
    assert_eq!(run.plan[0].notes, ["Read only", "Gives files"]);
    assert_eq!(run.plan[1].notes, ["For each file", "3 at once"]);
    assert_eq!(run.plan[1].each.as_deref(), Some("file"));
    assert_eq!(run.plan[2].text, "Rewrite {{file}}.");

    let id = failed_test(&run).and_then(|step| step.id.clone());
    let id = id.expect("the test of b.js");
    let asked = ReadWorkflowStep::new(&id);
    let detail = app.step(session(&stage), asked).await.expect("a step");
    let line = detail.line.expect("a line");
    assert!(
        line.contains("echo testing") && line.contains("b.js"),
        "{line}"
    );
    assert!(detail.why.is_some());

    let unknown = RepairWorkflowStep::new("Nothing");
    let refused = app.repair(session(&stage), unknown).await;
    assert!(refused.is_err());
    let skip = RepairWorkflowStep::new(&id).with_skip(true);
    app.repair(session(&stage), skip).await.expect("repaired");
    let run = once(&app, &stage, |run| failed_test(run).is_none()).await;
    assert_eq!(run.state, WorkflowState::Running);

    app.stop(session(&stage)).await.expect("stopped");
    let run = once(&app, &stage, |run| run.state.is_over()).await;
    assert_eq!(run.state, WorkflowState::Stopped);
    assert!(run.ended_at_ms.is_some());
    assert!(app.stop(session(&stage)).await.is_err());
    assert!(app.resume(session(&stage)).await.is_err());
}

const HUNT: &str = "\
---
name: hunt
description: Look for it in each file, until it is found
---

# List
- outputs: files (list)

List them.

# Hunt
- for each: file in List.files
- at once: 1
- stop when: any of Look.found = yes

## Look
- outputs: found (yes/no)

Look in {{file}}.

# Tell

Say how it went.
";

#[tokio::test]
async fn what_an_early_end_left_out_is_not_counted_as_done() {
    let stage = Stage::new("hunt", HUNT, |step, _| {
        match step.split('#').next().unwrap_or(step) {
            "List" => Reply::Gives("files=a.js\nfiles=b.js\nfiles=c.js"),
            "Look" => Reply::Gives("found=yes"),
            _ => Reply::Works,
        }
    });
    let app = App(Arc::clone(&stage.workflows));
    let (code, said) = stage.workflow(&["start", "hunt"]).await;
    assert_eq!(code, 0, "{said}");
    let is_over = |run: &WorkflowRun| run.steps[1].state == WorkflowStepState::Finished;
    let run = once(&app, &stage, is_over).await;
    assert_eq!(
        spelled(&run)[1..7],
        [
            "Hunt - Finished 1 of 3",
            "  Hunt a.js Finished",
            "    Look a.js Finished",
            "  Hunt b.js LeftOut",
            "    Look b.js LeftOut",
            "  Hunt c.js LeftOut",
        ]
    );
}
