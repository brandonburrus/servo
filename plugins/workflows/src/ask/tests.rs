use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use servo_agent_plugin_sdk::{SessionHandle, SlashCommand as _, WorkflowState};

use super::*;
use crate::slash::Manage;
use crate::testing::{Desk, Reply, Stage, write};

const JUDGE: &str = "\
---
name: judge-it
description: Judge the work
inputs:
  goal (text): What it is for
---

# Judge
- read only

Judge it by {{goal}}.
";

const LINE: &str = "/workflows start judge-it goal=\"less noise\"";

fn stage(text: &str) -> Arc<Stage> {
    Stage::new("judge-it", text, |_, _| Reply::Works)
}

/// One whose agents are held to nothing.
fn loose() -> Arc<Stage> {
    let stage = stage(JUDGE);
    stage.sandbox.is_off.store(true, Relaxed);
    stage
}

fn answers(stage: &Stage, answers: &[&'static str]) {
    stage.answers.lock().unwrap().extend(answers);
}

/// Type the start: what went into the prompt.
async fn typed(stage: &Arc<Stage>) -> Result<Vec<String>> {
    let desk = Desk::plain();
    let session: Arc<dyn SessionHandle> = Arc::clone(stage) as _;
    let manage = Manage::new(Arc::clone(&stage.workflows));
    let args = LINE.trim_start_matches("/workflows ");
    manage.run(args, &desk, session).await?;
    let filled = desk.seen.filled.lock().unwrap().clone();
    Ok(filled)
}

async fn started_by_the_model(stage: &Stage) -> (i32, String) {
    let words = ["start", "judge-it", "goal=less noise"];
    stage.workflow(&words).await
}

fn asked(stage: &Stage) -> Vec<QuestionRequest> {
    stage.questions.lock().unwrap().clone()
}

fn is_on(flag: &AtomicBool) -> bool {
    flag.load(Relaxed)
}

/// Whether the first agent may run without anything that holds it to reading.
async fn is_only_told(stage: &Stage) -> bool {
    loop {
        if let Some(agent) = stage.agents.lock().unwrap().first() {
            return agent.spec.allow_unenforced_read_only;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn nothing_is_asked_when_the_agents_are_held_to_reading() {
    let stage = stage(JUDGE);
    typed(&stage).await.unwrap();
    stage.stands(WorkflowState::Running).await;
    assert!(asked(&stage).is_empty());
    assert!(!is_only_told(&stage).await);
}

#[tokio::test]
async fn run_anyway_is_for_this_run_and_changes_no_setting() {
    let stage = loose();
    answers(&stage, &[RUN]);
    typed(&stage).await.unwrap();
    stage.stands(WorkflowState::Running).await;
    let asked = asked(&stage);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].question,
        "▲ Judge should only read, but the sandbox is off, so nothing keeps it from changing files."
    );
    assert_eq!(asked[0].title.as_deref(), Some("Judge It workflow"));
    assert_eq!(asked[0].choices, [RUN, FIX, CANCEL]);
    assert_eq!(asked[0].look.first, 1);
    assert!(!is_on(&stage.sandbox.is_set));
    let kinds = ["workflow.asked", "workflow.checked", "workflow.started"];
    assert_eq!(stage.logged(), kinds);
    assert!(is_only_told(&stage).await);
}

#[tokio::test]
async fn cancel_and_a_turned_down_question_put_the_line_back() {
    for answer in [CANCEL, ""] {
        let stage = loose();
        answers(&stage, &[answer]);
        let filled = typed(&stage).await.unwrap();
        assert_eq!(filled, [format!("{LINE} ")]);
        assert!(stage.tasks().is_empty());
        assert!(stage.logged().is_empty());
    }
}

#[tokio::test]
async fn nobody_there_is_a_refusal() {
    let stage = loose();
    let refused = typed(&stage).await.unwrap_err();
    assert!(refused.message().contains("should only read"), "{refused}");
    assert!(stage.tasks().is_empty());
}

#[tokio::test]
async fn the_sandbox_goes_on_and_the_start_goes_on_at_once() {
    let stage = loose();
    answers(&stage, &[FIX, TURN_ON]);
    typed(&stage).await.unwrap();
    stage.stands(WorkflowState::Running).await;
    assert_eq!(asked(&stage).len(), 2);
    assert!(is_on(&stage.sandbox.is_set));
    assert!(stage.turns.lock().unwrap().is_empty());
    assert!(!is_only_told(&stage).await);
}

#[tokio::test]
async fn the_sandbox_stays_off_when_the_owner_leaves_it() {
    let stage = loose();
    answers(&stage, &[FIX, "Leave it off"]);
    assert_eq!(typed(&stage).await.unwrap().len(), 1);
    assert!(!is_on(&stage.sandbox.is_set));
    assert!(stage.tasks().is_empty());
}

#[tokio::test]
async fn a_start_during_a_turn_goes_on_after_it_without_a_second_yes() {
    let stage = loose();
    stage.sandbox.is_busy.store(true, Relaxed);
    answers(&stage, &[FIX, TURN_ON]);
    typed(&stage).await.unwrap();
    assert!(stage.tasks().is_empty());
    {
        let turns = stage.turns.lock().unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].cause, "the check of a workflow");
        assert!(turns[0].text.contains(LINE), "{}", turns[0].text);
    }
    let (code, said) = started_by_the_model(&stage).await;
    assert_eq!(code, 0, "{said}");
    assert!(stage.asked.lock().unwrap().is_empty());
    stage.stands(WorkflowState::Running).await;
    // The yes was for one start.
    let state = stage.path("session").join(ID);
    let given = [("goal".to_owned(), vec!["less noise".to_owned()])];
    assert!(!Allowed::covers(
        &state,
        "judge-it",
        &given.into_iter().collect()
    ));
}

#[tokio::test]
async fn a_start_of_the_model_asks_the_owner_too() {
    let stage = loose();
    answers(&stage, &[CANCEL, FIX, TURN_ON]);
    let (code, said) = started_by_the_model(&stage).await;
    assert_ne!(code, 0);
    assert!(said.contains("change no setting"), "{said}");
    let (code, said) = started_by_the_model(&stage).await;
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("End your turn now"), "{said}");
    assert_eq!(stage.asked.lock().unwrap().len(), 2);
    assert_eq!(stage.turns.lock().unwrap().len(), 1);
    let (code, said) = started_by_the_model(&stage).await;
    assert_eq!(code, 0, "{said}");
    // No further question of either kind.
    assert_eq!(stage.asked.lock().unwrap().len(), 2);
    assert_eq!(asked(&stage).len(), 3);
}

#[tokio::test]
async fn without_a_sandbox_there_is_nothing_to_fix() {
    let stage = loose();
    stage.sandbox.is_missing.store(true, Relaxed);
    answers(&stage, &[CANCEL]);
    typed(&stage).await.unwrap();
    let asked = asked(&stage);
    assert_eq!(asked[0].choices, [RUN, CANCEL]);
    assert_eq!(asked[0].look.first, 1);
    assert!(asked[0].question.contains("no sandbox on this computer"));
}

#[tokio::test]
async fn a_step_that_would_fail_can_run_anyway_or_be_fixed() {
    let text = JUDGE.replace("- read only", "- agent: nobody");
    let stage = stage(&text);
    answers(&stage, &[FIX]);
    typed(&stage).await.unwrap();
    let first = asked(&stage).remove(0);
    assert_eq!(first.choices, [RUN, FIX, CANCEL]);
    assert_eq!(
        first.question,
        "▲ WORKFLOW.md, line 8 (Judge): no agent is called nobody"
    );
    let turn = stage.turns.lock().unwrap().remove(0);
    let at = stage.path("project/.servo/workflows/judge-it/WORKFLOW.md");
    assert!(turn.text.contains("no agent is called nobody"));
    assert!(turn.asked.is_some_and(|it| it.starts_with("Repair")));
    assert!(
        turn.text.contains(at.parent().unwrap().to_str().unwrap()),
        "{}",
        turn.text
    );
    // The model repairs its own mistake without a question to the owner.
    let (code, said) = started_by_the_model(&stage).await;
    assert_ne!(code, 0);
    assert!(said.contains("no agent is called nobody"), "{said}");
    write(&at, JUDGE);
    let (code, said) = started_by_the_model(&stage).await;
    assert_eq!(code, 0, "{said}");
    assert!(stage.asked.lock().unwrap().is_empty());
    assert_eq!(asked(&stage).len(), 1);
}

#[tokio::test]
async fn a_workflow_that_cannot_be_read_can_only_be_fixed() {
    let stage = stage("---\nname: judge-it\n---\n");
    answers(&stage, &[""]);
    assert_eq!(typed(&stage).await.unwrap(), [LINE]);
    let asked = asked(&stage);
    assert_eq!(asked[0].choices, [FIX, CANCEL]);
    let (code, _) = started_by_the_model(&stage).await;
    assert_ne!(code, 0);
    assert_eq!(stage.questions.lock().unwrap().len(), 1);
}

#[test]
fn several_steps_are_named_in_one_line() {
    let names =
        |names: &[&str]| listed(&names.iter().map(|it| (*it).to_owned()).collect::<Vec<_>>());
    assert_eq!(names(&["A", "B"]), "A and B");
    assert_eq!(names(&["A", "B", "C"]), "A, B, and C");
}
