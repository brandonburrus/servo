use std::sync::Arc;

use servo_agent_plugin_sdk::WorkflowState;

use crate::live::of;
use crate::testing::{Reply, Stage, write};

const TEXT: &str = "---\nname: one\ndescription: Find the best\ninputs:\n  start (text): a\n---\n\
                    # Try\n- next: next.py\n- at most: 3 steps\n- outputs: best (text)\n\
                    ## Measure\n- inputs: from (text)\n- outputs: score (number)\n\
                    - run: score.py {{from}}\n# End\nTake {{Try.best}}.\n";

const SCORE: &str = "import json, sys\nprint(json.dumps({'score': len(sys.argv[1])}))\n";

const NEXT: &str = "from servo_workflow import run\nprint('not the answer')\n\
                    done = run.done('Measure')\n\
                    if run.steps_left == 0 and not run.running('Measure'):\n    \
                    run.finish(best=run.highest('Measure', by='score')[0]['from'])\n\
                    else:\n    \
                    run.keep_running('Measure', 2, each=[{'from': run.inputs.start * n} for n in (1, 3, 2)])\n";

fn stage(next: &str) -> Arc<Stage> {
    let stage = Stage::new("one", TEXT, |_, _| Reply::Says("Done."));
    let scripts = stage.path("project/.servo/workflows/one/scripts");
    write(&scripts.join("next.py"), next);
    write(&scripts.join("score.py"), SCORE);
    stage
}

#[tokio::test]
async fn a_script_with_the_module_runs_a_group() {
    let stage = stage(NEXT);
    let (code, said) = stage.workflow(&["start", "one", "start=ab"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(
        stage.tasks(),
        [("End".to_owned(), "Take ababab.".to_owned())]
    );
    let (_, shown) = stage.workflow(&["show", "Try"]).await;
    assert!(shown.contains("not the answer"), "{shown}");
    assert!(
        shown.contains("best: ababab") || shown.contains("ababab"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_script_that_fails_is_told_with_what_it_said() {
    let stage = stage("from servo_workflow import run\nrun.start('Other')\n");
    stage.workflow(&["start", "one", "start=a"]).await;
    stage.stands(WorkflowState::Blocked).await;
    let moment = of(stage.as_ref()).expect("a run").moment();
    assert_eq!(moment.run.why(0), "its script exited with code 1");
    let said = moment.stored.steps[&0].said.clone().unwrap_or_default();
    assert!(said.contains("no step `Other`; there is Measure"), "{said}");
    let news = stage.news();
    let facts = news[0].facts.join("\n");
    assert!(facts.contains("workflow redo Try"), "{facts}");

    // A corrected script takes over.
    let edited = stage.path("session/tmp/runs/1/one/scripts/next.py");
    write(&edited, NEXT);
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 0, "{said}");
    let (code, said) = stage.workflow(&["redo", "Try"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
}

#[tokio::test]
async fn a_workflow_that_another_uses_is_copied_and_trusted_with_it() {
    let text = "---\nname: one\ndescription: x\nuses: { workflows: [two] }\n---\n\
                # Use\n- workflow: two\n- with: topic = tea\n";
    let stage = Stage::new("one", text, |_, _| Reply::Says("Done."));
    let two = stage.path("project/.servo/workflows/two");
    let used = "---\nname: two\ndescription: x\ninputs:\n  topic (text): a\n---\n\
                # Go\nLook at {{topic}} by [this](references/how.md).\n# Print\n- run: say.py\n";
    write(&two.join("WORKFLOW.md"), used);
    write(&two.join("references/how.md"), "So.");
    write(&two.join("scripts/say.py"), "print('hello')\n");
    let (code, said) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    let about = stage.asked.lock().expect("a lock")[0].about.join("\n");
    assert!(
        about.contains("The workflow two is new in this project."),
        "{about}"
    );
    assert!(about.contains("Use: the workflow two\n  Go"), "{about}");
    assert_eq!(*stage.trusted.lock().expect("a lock"), ["one", "two"]);
    let (step, task) = stage.tasks().remove(0);
    assert_eq!(step, "Use/Go");
    let how = "runs/1/workflow.uses/two/references/how.md).";
    assert!(
        task.starts_with("Look at tea by [this](/") && task.ends_with(how),
        "{task}"
    );
    let (_, shown) = stage.workflow(&["show"]).await;
    assert!(
        shown.contains("hello") || shown.contains("Use/Print"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_script_that_fails_again_is_told_again() {
    let stage = stage("raise SystemExit(3)\n");
    stage.workflow(&["start", "one", "start=a"]).await;
    stage.stands(WorkflowState::Blocked).await;
    assert_eq!(stage.news().len(), 1);
    let (code, said) = stage.workflow(&["redo", "Try"]).await;
    assert_eq!(code, 0, "{said}");
    stage.told(2).await;

    // What was told before is no news after a restart.
    stage.reopen().await;
    let (code, said) = stage.workflow(&["resume"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Blocked).await;
    assert_eq!(stage.news().len(), 2);
}

#[tokio::test]
async fn a_command_that_fails_is_told_to_the_script_as_failed() {
    let next = "from servo_workflow import run\n\
                over = len(run.done('Measure')) + len(run.failed('Measure'))\n\
                if over < 2:\n    run.start('Measure', **{'from': 'ab' * over})\n\
                else:\n    names = [one['from'] for one in run.failed('Measure')]\n    \
                best = run.highest('Measure', by='score')\n    \
                run.finish(best='%s-%s' % (len(names), best[0].score))\n";
    let stage = stage(next);
    let score = "import json, sys\nif not sys.argv[1]: sys.exit(1)\n\
                 print(json.dumps({'score': 2}))\n";
    write(
        &stage.path("project/.servo/workflows/one/scripts/score.py"),
        score,
    );
    let (code, said) = stage.workflow(&["start", "one", "start=a"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(stage.tasks()[0].1, "Take 1-2.");
}

#[tokio::test]
async fn a_command_can_print_more_than_a_list_holds_when_nobody_reads_its_lines() {
    let next = "from servo_workflow import run\n\
                if run.done('Print'):\n    run.finish(best='all' if 'lines' in run.done('Print')[0] else 'none')\n\
                else:\n    run.start('Print')\n";
    let text = "---\nname: one\ndescription: x\n---\n# Try\n- next: next.py\n- at most: 3 steps\n\
                - outputs: best (text)\n## Print\n- run: seq 2000\n# End\nTake {{Try.best}}.\n";
    let stage = Stage::new("one", text, |_, _| Reply::Says("Done."));
    write(
        &stage.path("project/.servo/workflows/one/scripts/next.py"),
        next,
    );
    let (code, said) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(stage.tasks()[0].1, "Take none.");
}
