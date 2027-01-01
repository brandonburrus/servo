use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::WorkflowRepair;
use servo_agent_plugin_sdk::{
    AgentWorkspace, JobSpent, SessionRef as _, Spend, SpendCap, SpendLimit, WorkflowState,
};

use super::*;
use crate::testing::{Reply, Stage};

fn text(limits: &str, step: &str) -> String {
    format!("---\nname: one\ndescription: One step\n{limits}---\n\n# Do\n{step}\n")
}

async fn begun(text: &str, script: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Arc<Stage> {
    let stage = Stage::new("one", text, move |step, _| script(step));
    let (code, said) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 0, "{said}");
    stage
}

fn why(stage: &Stage) -> String {
    let moment = of(stage).unwrap().moment();
    let step = moment.run.record.works.len() - 1;
    moment.run.why(step)
}

#[tokio::test]
async fn a_run_stops_at_its_limit_of_time() {
    let stage = begun(&text("limits: { time: 1s }\n", "\nDo it."), |_| {
        Reply::Works
    })
    .await;
    stage.stands(WorkflowState::Limited).await;
    let moment = of(stage.as_ref()).unwrap().moment();
    let reason = moment.run.reason().unwrap_or_default().to_owned();
    assert_eq!(reason, "it has reached its limit of 1s");
    assert!(moment.stored.worked_ms >= 1_000);
    let facts = stage.news()[0].facts.join(" ");
    assert!(
        facts.contains("has stopped at a limit") && facts.contains("workflow change"),
        "{facts}"
    );
    let (code, said) = stage.workflow(&["resume"]).await;
    assert_eq!(code, 2);
    assert!(
        said.contains("reached its limit of 1s, so nothing"),
        "{said}"
    );
    let (_, said) = stage.workflow(&["show"]).await;
    assert!(said.starts_with("one: limited"), "{said}");
    assert!(said.contains("interrupted"), "{said}");
}

#[tokio::test]
async fn a_run_goes_on_after_the_limit_that_stopped_its_agent() {
    let stopped = std::sync::atomic::AtomicBool::new(false);
    let stage = Stage::new("one", &text("", "\nDo it."), move |_, _| {
        match stopped.swap(true, std::sync::atomic::Ordering::Relaxed) {
            false => Reply::Fails("stopped"),
            true => Reply::Says("Done."),
        }
    });
    let limit = SpendLimit::new(None, true, SpendCap::new(Some(2), None, None));
    let reached = limit.reached(Spend::new(2, 0, 0));
    *stage.heard.spent.lock().unwrap() = JobSpent::default().with_reached(reached);
    stage.workflow(&["start", "one"]).await;
    stage.stands(WorkflowState::Limited).await;
    let moment = of(stage.as_ref()).unwrap().moment();
    assert_eq!(
        moment.run.reason(),
        Some("it has reached its limit: 2 of 2 requests")
    );
    assert!(
        stage
            .workflow(&["resume"])
            .await
            .1
            .contains("raise it first")
    );
    *stage.heard.spent.lock().unwrap() = JobSpent::default();
    let (code, said) = stage.workflow(&["resume"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    let steps: Vec<String> = stage.tasks().into_iter().map(|(step, _)| step).collect();
    assert_eq!(steps, ["Do", "Do"], "the same time that it ran");
    let logged = stage.logged();
    let paused = ["paused", "resumed", "ended"].map(|kind| format!("workflow.{kind}"));
    assert_eq!(logged[1..], paused);
    assert_eq!(stage.workflow(&["resume"]).await.0, 2);
}

#[tokio::test]
async fn a_run_goes_on_after_a_restart_with_what_it_had() {
    let text =
        text("limits: { cost: 5 }\n", "- run: echo first") + "\n# Then\n\nTell of {{Do.output}}.\n";
    let stage = begun(&text, |_| Reply::Works).await;
    while stage.tasks().is_empty() {
        tokio::task::yield_now().await;
    }
    *stage.heard.spent.lock().unwrap() = JobSpent::new(3, 900, Some(1_500));
    stage.reopen().await;

    let (_, said) = stage.workflow(&["show"]).await;
    assert!(said.starts_with("one: interrupted"), "{said}");
    for refused in [&["start", "one"][..], &["redo", "Then"]] {
        let (code, said) = stage.workflow(refused).await;
        assert_eq!(code, 2);
        assert!(said.contains("`workflow resume`"), "{said}");
    }
    let (code, said) = stage.workflow(&["resume"]).await;
    assert_eq!(code, 0, "{said}");
    while stage.tasks().len() < 2 {
        tokio::task::yield_now().await;
    }
    let tasks = stage.tasks();
    assert_eq!(tasks[0].0, tasks[1].0);
    assert_eq!(
        *stage.heard.before.lock().unwrap(),
        JobSpent::new(3, 900, Some(1_500))
    );
    assert!(stage.heard.limits.lock().unwrap().cost_micros.is_some());

    // One that nobody goes on with can be ended too.
    stage.reopen().await;
    let session: Arc<dyn SessionOps> = Arc::clone(&stage) as _;
    stage.workflows.stop(session.as_ref(), true).await.unwrap();
    assert_eq!(stage.logged().last().unwrap(), "workflow.ended");
    assert!(
        stage
            .workflow(&["show"])
            .await
            .1
            .starts_with("one: stopped")
    );
    assert_eq!(stage.workflow(&["stop"]).await.0, 2);
    assert_eq!(stage.workflow(&["start", "one"]).await.0, 0);
}

#[tokio::test]
async fn a_step_ends_at_its_own_limit_of_time() {
    let stage = begun(&text("", "- time limit: 1s\n\nDo it."), |_| Reply::Works).await;
    stage.stands(WorkflowState::Blocked).await;
    assert_eq!(why(&stage), "it took longer than its time limit of 1s");
}

#[tokio::test]
async fn a_step_fails_with_its_agent() {
    for (reply, reason) in [
        (Reply::Fails("no model"), "its agent failed: no model"),
        (Reply::Says("  "), "its agent said nothing"),
    ] {
        let stage = Stage::new("one", &text("", "\nDo it."), move |_, _| match reply {
            Reply::Fails(why) => Reply::Fails(why),
            _ => Reply::Says("  "),
        });
        stage.workflow(&["start", "one"]).await;
        stage.stands(WorkflowState::Blocked).await;
        assert_eq!(why(&stage), reason);
    }
}

#[tokio::test]
async fn a_command_fails_by_its_code_and_by_what_it_prints() {
    for (step, reason) in [
        ("- run: echo no >&2; exit 3", "it exited with code 3"),
        ("- run: kill -9 $$", "it did not end by itself"),
        (
            "- run: echo size=big\n- outputs: size (number)",
            "what it printed does not fit its `outputs`",
        ),
    ] {
        let stage = begun(&text("", step), |_| Reply::Works).await;
        stage.stands(WorkflowState::Blocked).await;
        assert_eq!(why(&stage), reason);
    }
    let gives = "- run: echo '{\"size\": 3}'\n- outputs: size (number)";
    let stage = begun(&text("", gives), |_| Reply::Works).await;
    stage.stands(WorkflowState::Finished).await;
    let said = stage.workflow(&["show", "Do"]).await.1;
    assert!(said.contains("size: 3"), "{said}");
}

const ASKS: &str = "\
---
name: one
description: Ask first
---

# Look
- run: echo three files

# Approve
- ask: go ahead, change it

Merge {{Look.output}}?

# Merge
- if: Approve.answer = go ahead
- run: printf %s {{Approve.comment}}
";

#[tokio::test]
async fn a_question_goes_to_the_owner_and_its_answer_to_later_steps() {
    let stage = Stage::new("one", ASKS, |_, _| Reply::Works);
    let answers = ["go ahead: as one commit"];
    stage.answers.lock().unwrap().extend(answers);
    stage.workflow(&["start", "one"]).await;
    stage.stands(WorkflowState::Finished).await;
    let asked = stage.questions.lock().unwrap()[0].clone();
    assert_eq!(asked.question.trim(), "Merge three files?");
    assert_eq!(asked.choices, ["go ahead", "change it"]);
    let (_, merged) = stage.workflow(&["show", "Merge"]).await;
    assert!(merged.contains("as one commit"), "{merged}");
    let log = stage.heard.log.lock().unwrap();
    let news: Vec<_> = log.iter().map(|(kind, _)| kind.as_str()).collect();
    assert_eq!(
        news,
        [
            "workflow.started",
            "workflow.question",
            "workflow.answered",
            "workflow.ended"
        ]
    );
    assert_eq!(log[2].1["answer"], "go ahead: as one commit");
}

#[tokio::test]
async fn a_question_without_an_answer_is_only_asked_again() {
    let stage = Stage::new("one", ASKS, |_, _| Reply::Works);
    stage.answers.lock().unwrap().push_back("");
    stage.workflow(&["start", "one"]).await;
    // Until it is closed it waits for the owner too, so the news tells when it was.
    while stage.news().is_empty() {
        tokio::task::yield_now().await;
    }
    stage.stands(WorkflowState::Blocked).await;
    assert_eq!(why(&stage), CLOSED);
    let news = stage.news().remove(0);
    assert!(!news.wakes, "the owner knows that they closed it");
    let facts = news.facts.join(" ");
    assert!(facts.contains("Only the user can answer it"), "{facts}");

    let (code, said) = stage
        .workflow(&["finish", "Approve", "answer=go ahead"])
        .await;
    assert_ne!(code, 0, "{said}");
    stage.answers.lock().unwrap().push_back("change it");
    let (code, said) = stage.workflow(&["redo", "Approve"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(stage.questions.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_question_that_reaches_nobody_wakes_the_session() {
    let stage = Stage::new("one", ASKS, |_, _| Reply::Works);
    stage.workflow(&["start", "one"]).await;
    while stage.news().is_empty() {
        tokio::task::yield_now().await;
    }
    assert_eq!(why(&stage), "nobody was there to answer it");
    assert!(stage.news()[0].wakes);
}

#[tokio::test]
async fn the_owner_repairs_and_stops_and_the_session_hears_of_it() {
    let stage = begun(&text("", "\nDo it."), |step| match step {
        "Do" => Reply::Fails("no"),
        _ => Reply::Works,
    })
    .await;
    stage.stands(WorkflowState::Blocked).await;
    let live = of(stage.as_ref()).unwrap();
    live.repair("Do", WorkflowRepair::Redo).unwrap();
    assert!(live.repair("Do", WorkflowRepair::Skip).is_err());
    live.stop_for_owner().await;
    stage.stands(WorkflowState::Stopped).await;
    assert_eq!(
        *stage.heard.notes.lock().unwrap(),
        [
            "The user had the step Do run again in the workflow one.",
            "The user stopped the workflow one.",
        ]
    );
    let log = stage.heard.log.lock().unwrap();
    let (_, ended) = log.last().unwrap();
    assert_eq!(ended["by_owner"], true, "{ended}");
}

#[tokio::test]
async fn a_session_that_ends_interrupts_its_run() {
    for (why, reason) in [
        (JobStop::SessionEnded, "the session ended"),
        (JobStop::Exiting, store::EXITED),
    ] {
        let stage = begun(&text("", "\nDo it."), |_| Reply::Works).await;
        let work = stage.hosted_work(crate::ID).unwrap();
        assert!(work.beside_message().unwrap().contains("Do"));
        work.stop(why).await;
        let moment = of(stage.as_ref()).unwrap().moment();
        assert_eq!(moment.run.reason(), Some(reason));
        assert_eq!(moment.run.state(), State::Interrupted);
        assert!(!of(stage.as_ref()).unwrap().has_session());
    }
}

#[tokio::test]
async fn past_runs_can_be_shown() {
    let stage = begun(&text("", "- run: echo first"), |_| Reply::Works).await;
    stage.stands(WorkflowState::Finished).await;
    stage.workflow(&["start", "one"]).await;
    stage.stands(WorkflowState::Finished).await;
    let (_, list) = stage.workflow(&["list"]).await;
    let runs: Vec<&str> = list
        .lines()
        .skip_while(|line| !line.starts_with("RUN"))
        .collect();
    assert!(
        runs[1].starts_with("2 ") && runs[2].starts_with("1 "),
        "{list}"
    );
    let (code, first) = stage.workflow(&["show", "--run", "1"]).await;
    assert_eq!(code, 0);
    assert!(first.starts_with("one: finished"), "{first}");
    let (code, none) = stage.workflow(&["show", "--run", "7"]).await;
    assert_eq!(code, 2);
    assert!(none.contains("there is no run 7"), "{none}");
}

#[test]
fn a_long_text_keeps_its_end() {
    let long = "é".repeat(crate::value::TEXT_MAX);
    let short = kept(&long);
    assert!(short.starts_with("[the start is cut off]\né"));
    assert!(short.len() <= crate::value::TEXT_MAX);
    assert_eq!(kept("all"), "all");
    assert_eq!(script_line("ls -l", Path::new("/w")), "ls -l");
    assert_eq!(
        script_line("count.py --all", Path::new("/w")),
        "python3 '/w/scripts/count.py' --all"
    );
}

#[tokio::test]
async fn a_run_that_goes_well_is_told_of_after_so_many_steps() {
    let text = "---\nname: one\ndescription: x\nprogress: 2 steps\nlimits: { requests: 50 }\n---\n\
                # Do\n- repeat: 5 times\n\nDo it.\n";
    let stage = begun(text, |_| Reply::Says("Done.")).await;
    stage.stands(WorkflowState::Finished).await;
    let news = stage.news();
    assert_eq!(news.len(), 3, "after 2 and 4, and the end: {news:?}");
    assert!(news[0].is_look && news[1].is_look && !news[2].is_look);
    assert_eq!(
        news[0].facts[0],
        "The workflow one is running: 2 finished, 1 running."
    );
    assert!(news[0].facts[1].contains("0 of 50 requests"), "{news:?}");
    assert!(news[0].facts[2].contains("after every 2 steps"));
    assert_eq!(stage.workflow(&["progress", "3"]).await.0, 2, "it is over");
}

#[tokio::test]
async fn the_session_says_how_often_it_is_told() {
    let text = "---\nname: one\ndescription: x\n---\n# Do\n- run: sleep 60\n";
    let stage = begun(text, |_| Reply::Works).await;
    let (_, said) = stage.workflow(&["progress", "25", "steps"]).await;
    assert_eq!(
        said.trim(),
        "You will be told after every 25 steps. The next time is after 25 more."
    );
    let (_, said) = stage.workflow(&["progress", "off"]).await;
    assert!(said.contains("only when a step needs you"), "{said}");
    for wrong in ["0", "often", "3 days"] {
        assert_eq!(stage.workflow(&["progress", wrong]).await.0, 2, "{wrong}");
    }
    stage.reopen().await;
    let (moment, _) = crate::start::interrupted(stage.as_ref()).unwrap();
    assert_eq!(moment.stored.progress, Some(0), "it holds after a restart");
}

fn trees(body: &str) -> String {
    format!("---\nname: one\ndescription: One step\n---\n\n{body}")
}

#[tokio::test]
async fn the_steps_of_a_group_share_a_worktree_and_its_branch_is_handed_on() {
    let body = "\
# Work
- worktree

## Write
- run: echo new > made

## Look
Look.

## Read
- run: cat made && touch done

# End
- run: echo {{Work.branch}} {{Read.output}}
";
    let stage = begun(&trees(body), |_| Reply::Says("Seen.")).await;
    stage.stands(WorkflowState::Finished).await;
    let moment = of(stage.as_ref()).unwrap().moment();
    let last = moment.stored.steps.values().next_back().unwrap();
    assert_eq!(last.said.as_deref(), Some("1 new"));
    assert_eq!(*stage.trees.lock().unwrap(), ["one Work"]);
    let shared = stage.agents.lock().unwrap()[0].spec.workspace.clone();
    let AgentWorkspace::Shared(shared) = shared else {
        panic!("it works in {shared:?}");
    };
    assert_eq!(shared.branch, "1");
    // It is no longer there, and the project never had the file.
    assert!(!stage.path("trees/1").exists());
    assert!(!stage.path("project/made").exists());
    assert!(moment.stored.trees.is_empty());
    let notes = stage.heard.notes.lock().unwrap().join("\n");
    assert!(
        notes.contains("The worktree of one Work: submodules are empty"),
        "{notes}"
    );
    let (_, said) = stage.workflow(&["show", "Work"]).await;
    assert!(said.contains("BRANCH\n1"), "{said}");
}

#[tokio::test]
async fn the_session_is_told_of_a_worktree_with_files_that_nobody_committed() {
    let body = "# Work\n- worktree\n\n## Write\n- run: touch loose\n";
    let stage = begun(&trees(body), |_| Reply::Works).await;
    stage.stands(WorkflowState::Finished).await;
    let facts = stage.news().last().unwrap().facts.join("\n");
    let told =
        "Work of the workflow one left 1 file uncommitted in its worktree. Its worktree stays.";
    assert!(facts.contains(told), "{facts}");
    assert!(stage.path("trees/1/loose").exists());
}

#[tokio::test]
async fn a_worktree_that_cannot_be_made_fails_the_step() {
    let body = "# Barred\n- worktree\n\nDo it.\n";
    let stage = begun(&trees(body), |_| Reply::Works).await;
    stage.stands(WorkflowState::Blocked).await;
    assert_eq!(
        why(&stage),
        "its worktree could not be made: this is no repository"
    );
}

#[tokio::test]
async fn a_run_that_was_cut_off_goes_on_in_the_worktree_that_it_had() {
    let begun_once = std::sync::atomic::AtomicBool::new(false);
    let body = "# Work\n- worktree\n\n## First\n- run: touch done\n\n## Then\nDo it.\n";
    let stage = Stage::new("one", &trees(body), move |_, _| {
        match begun_once.swap(true, std::sync::atomic::Ordering::Relaxed) {
            false => Reply::Works,
            true => Reply::Says("Done."),
        }
    });
    let (code, said) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 0, "{said}");
    while stage.agents.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stage.reopen().await;
    assert!(stage.path("trees/1/done").exists());
    let (code, said) = stage.workflow(&["resume"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(stage.trees.lock().unwrap().len(), 1);
    let task = stage.tasks().pop().unwrap().1;
    assert!(
        task.contains("was started before and was cut off"),
        "{task}"
    );
}

#[tokio::test]
async fn a_run_that_is_stopped_while_it_is_cut_off_ends_its_worktree() {
    let body = "# Work\n- worktree\n\nDo it.\n";
    let stage = begun(&trees(body), |_| Reply::Works).await;
    while stage.agents.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stage.reopen().await;
    assert!(stage.path("trees/1").exists());
    let (code, said) = stage.workflow(&["stop"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(!stage.path("trees/1").exists());
}

#[tokio::test]
async fn a_step_fails_when_its_worktree_does_not_have_a_file_of_the_run() {
    let text = "---\nname: one\ndescription: One step\ninputs:\n  plan (file): It\n---\n\n\
                # Work\n- worktree\n\nRead {{plan}}.\n";
    let stage = Stage::new("one", text, |_, _| Reply::Works);
    crate::testing::write(&stage.path("project/ignored/plan.md"), "It.");
    let (code, said) = stage
        .workflow(&["start", "one", "plan=ignored/plan.md"])
        .await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Blocked).await;
    let why = why(&stage);
    assert!(
        why.contains("its worktree has no file ignored/plan.md"),
        "{why}"
    );
}

#[tokio::test]
async fn an_agent_that_was_cut_off_has_no_say_in_the_step_that_started_again() {
    let stage = begun(
        &(text("", "\nDo it.") + "# Then\n\nTell of {{Do.answer}}.\n"),
        |step| match step {
            "Do" => Reply::Works,
            _ => Reply::Says("Told."),
        },
    )
    .await;
    while of(stage.as_ref()).unwrap().agent(0).is_none() {
        tokio::task::yield_now().await;
    }
    stage.reopen().await;
    let (code, said) = stage.workflow(&["resume"]).await;
    assert_eq!(code, 0, "{said}");
    while of(stage.as_ref()).unwrap().agent(0).is_none() {
        tokio::task::yield_now().await;
    }
    let agents = stage.agents.lock().unwrap().clone();
    // Somebody goes on with the first one, which then ends.
    agents[0].send("Go on.").await.unwrap();
    agents[0].stop().await.unwrap();
    let live = of(stage.as_ref()).unwrap();
    assert!(live.agent(0).is_some(), "the second one still works");
    assert_eq!(live.moment().run.working(), [0]);
    agents[1].answer(Reply::Says("By the second.")).await;
    stage.stands(WorkflowState::Finished).await;
    assert!(stage.tasks()[2].1.contains("By the second."));
}

#[tokio::test]
async fn a_run_that_works_is_not_resumed_and_says_so_at_once() {
    let stage = begun(&text("", "\nDo it."), |_| Reply::Works).await;
    let resume = stage.workflow(&["resume"]);
    let (code, said) = tokio::time::timeout(Duration::from_secs(5), resume)
        .await
        .expect("it does not wait for the step");
    assert_eq!(code, 2);
    assert!(said.contains("it is not interrupted"), "{said}");
}
