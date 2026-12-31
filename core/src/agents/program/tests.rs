use std::path::Path;

use servo_agent_sdk::{ChildSpec, ProgramDriver, ReasoningEffort, SpendLimits, Transcript};

use super::super::tests::{Top, World, in_state};
use super::*;

/// The program of a test: a shell script, whose lines are its news.
struct Scripted;

impl ProgramDriver for Scripted {
    fn tell(&mut self, text: &str) -> ProgramStep {
        ProgramStep::default().with_input(text.replace('\n', " "))
    }

    fn read(&mut self, line: &str) -> ProgramStep {
        let (kind, text) = line.split_once(' ').unwrap_or((line, ""));
        let text = text.to_owned();
        ProgramStep::default().with_news(match kind {
            "done" => ProgramNews::Done(Some(text)),
            "failed" => ProgramNews::Failed(text),
            "limited" => ProgramNews::Limited {
                why: text,
                until: None,
            },
            "wants" => ProgramNews::Asks(ProgramQuestion::new(
                "1",
                ProgramWants::Use {
                    tool: "Fetch".to_owned(),
                    input: text,
                },
                None,
            )),
            _ => ProgramNews::Said(line.to_owned()),
        })
    }

    fn answer(&mut self, _: &str, answer: std::result::Result<(), String>) -> ProgramStep {
        ProgramStep::default().with_input(answer.map_or_else(|why| why, |()| "yes".to_owned()))
    }
}

pub(in crate::agents) fn scripted(script: &str, cwd: &Path) -> ProgramLaunch {
    let args = vec!["-c".to_owned(), script.to_owned()];
    ProgramLaunch::new("/bin/sh", cwd, Box::new(Scripted)).with_args(args)
}

/// A session whose owner lets a program that is `script` work at `allowed`.
async fn top(allowed: Option<ProgramPlace>, script: &str) -> Top {
    let world = Arc::new(World::default());
    let found = ProgramFound {
        version: ProgramVersion::new(AgentProgram::ClaudeCode, "2.1.0"),
        allowed,
        in_git: false,
    };
    *world.program.lock().unwrap() = Some((found, script.to_owned()));
    Top::over(world).await
}

fn spec() -> ChildSpec {
    ChildSpec::new("look").with_program(Some(AgentProgram::ClaudeCode))
}

async fn refusal(top: &Top, spec: ChildSpec) -> String {
    match top.model.start_child(spec).await {
        Ok(_) => panic!("it started"),
        Err(error) => error.to_string(),
    }
}

#[tokio::test]
async fn what_nothing_can_hold_a_program_to_is_refused() {
    let top = top(Some(ProgramPlace::Folder), "true").await;
    let mut limits = SpendLimits::default();
    limits.tokens = Some(5);
    for (spec, why) in [
        (spec().with_read_only(true), "it cannot be read-only"),
        (spec().with_fork(true), "a copy of this conversation"),
        (spec().with_model("opus"), "its own settings"),
        (
            spec().with_effort(Some(ReasoningEffort::parse("high").unwrap())),
            "its own settings",
        ),
        (spec().with_limits(limits), "no price for a task"),
        (spec().with_step(Some("a".to_owned())), "a workflow"),
    ] {
        let refusal = refusal(&top, spec).await;
        assert!(refusal.contains(why), "{refusal}");
        assert!(refusal.contains("Claude Code"), "{refusal}");
    }
}

#[tokio::test]
async fn one_that_may_only_have_a_worktree_needs_a_repository() {
    let top = top(Some(ProgramPlace::Worktree), "true").await;
    let refusal = refusal(&top, spec()).await;
    assert!(refusal.contains("not in a git repository"), "{refusal}");
}

#[tokio::test]
async fn a_first_start_with_nobody_to_ask_is_refused() {
    let top = top(None, "true").await;
    let refusal = refusal(&top, spec()).await;
    assert!(refusal.contains("nobody is here to ask"), "{refusal}");
}

/// The first state it ends in, and why.
async fn ends(script: &str, state: AgentState) -> String {
    let top = top(Some(ProgramPlace::Folder), script).await;
    let agent = top.model.start_child(spec()).await.unwrap();
    let info = in_state(&agent, state).await;
    info.reason.unwrap_or_default()
}

#[tokio::test]
async fn how_it_ends_says_what_happened() {
    let why = ends("echo oh no >&2; exit 3", AgentState::Failed).await;
    assert!(why.contains("ended with exit code 3"), "{why}");
    assert!(why.contains("oh no"), "{why}");
    let why = ends("kill -9 $$", AgentState::Failed).await;
    assert!(why.contains("was ended by signal 9"), "{why}");
    let why = ends(
        "read a; echo failed no such model; read a",
        AgentState::Failed,
    )
    .await;
    assert_eq!(why, "no such model");
    let why = ends(
        "read a; echo limited come back; read a",
        AgentState::Limited,
    )
    .await;
    assert_eq!(why, "its plan limit is reached: come back");
}

#[tokio::test]
async fn a_question_that_nobody_can_answer_is_a_no() {
    let script = "read a; echo wants a page; read a; echo \"done $a\"; read a";
    let top = top(Some(ProgramPlace::Folder), script).await;
    let agent = top.model.start_child(spec()).await.unwrap();
    in_state(&agent, AgentState::Finished).await;
    let events = agent.events().await.unwrap();
    let shown = format!("{:?}", Transcript::from_events_ref(&events));
    assert!(!shown.contains("done yes"), "{shown}");
}

#[test]
fn a_long_command_is_put_on_one_short_line() {
    assert_eq!(one_line("a\n  b"), "a b");
    let long = one_line(&"é".repeat(300));
    assert_eq!(long.chars().count(), 201);
    assert!(long.ends_with('…'));
}

#[tokio::test]
async fn a_line_is_read_without_its_end_and_the_last_needs_none() {
    let mut from = BufReader::new(&b"one\ntwo"[..]);
    assert_eq!(next_line(&mut from).await, Ok(Some("one".to_owned())));
    assert_eq!(next_line(&mut from).await, Ok(Some("two".to_owned())));
    assert_eq!(next_line(&mut from).await, Ok(None));
}
