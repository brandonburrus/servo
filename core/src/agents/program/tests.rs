use std::path::Path;
use std::sync::atomic::Ordering;

use servo_agent_plugin_sdk::{
    AgentWorkspace, ChildHandle, ChildSpec, EventPayload, PermissionAnswer, ProgramDriver,
    ReasoningEffort, SpendLimits, Transcript, Warning,
};

use super::super::tests::{Top, World, eventually, in_state};
use super::*;

/// The program of a test: a shell script, whose lines are its news.
struct Scripted;

fn asks(id: &str, wants: ProgramWants) -> ProgramNews {
    ProgramNews::Asks(ProgramQuestion::new(id, wants, Some("to see".to_owned())))
}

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
            "wants" => asks(
                "1",
                ProgramWants::Use {
                    tool: "Fetch".to_owned(),
                    input: text,
                },
            ),
            "runs" => asks("1", ProgramWants::Run(text)),
            "edits" => asks("1", ProgramWants::Edit(vec![text])),
            "withdrew" => ProgramNews::Withdrew(text),
            "session" => ProgramNews::Session(text),
            "used" => ProgramNews::Used {
                input: 10,
                output: 2,
            },
            "began" => ProgramNews::Began {
                id: "c".to_owned(),
                what: text,
                about: "Look".to_owned(),
            },
            "ended" => ProgramNews::Ended {
                id: "c".to_owned(),
                output: text,
                failed: false,
            },
            _ => ProgramNews::Said(line.to_owned()),
        })
    }

    fn read_side(&mut self, line: &str) -> ProgramStep {
        ProgramStep::default()
            .with_side(format!("heard {line}"))
            .with_input(line)
    }

    fn interrupt(&mut self) -> ProgramStep {
        ProgramStep::default().with_input("interrupt")
    }

    fn answer(&mut self, _: &str, answer: std::result::Result<(), String>) -> ProgramStep {
        ProgramStep::default().with_input(answer.map_or_else(|why| why, |()| "yes".to_owned()))
    }
}

pub(in crate::agents) fn scripted(
    script: &str,
    cwd: &Path,
    open: &ProgramOpen<'_>,
) -> ProgramLaunch {
    let args = vec!["-c".to_owned(), script.to_owned()];
    let env = [
        ("SIDE", open.side.display().to_string()),
        ("SESSION", open.session.unwrap_or("none").to_owned()),
    ];
    let env = env.map(|(name, value)| (name.to_owned(), value));
    // Without a script there is nothing to run.
    let program = match script {
        "" => "/nowhere/at/all",
        _ => "/bin/sh",
    };
    ProgramLaunch::new(program, cwd, Box::new(Scripted))
        .with_args(args)
        .with_env(env.to_vec())
        .with_side(Some(open.side.clone()))
        .with_about("You are an agent.".to_owned())
        .with_notes(vec!["Your worktree is new.".to_owned()])
        .with_warnings(vec![Warning::new("a.local was not copied", "copy it")])
}

/// A session whose owner lets a program that is `script` work at `allowed`.
async fn top(allowed: Option<ProgramPlace>, script: &str) -> Top {
    top_in(World::default(), allowed, script).await
}

/// The same with somebody who can be asked.
async fn attended(allowed: Option<ProgramPlace>, script: &str) -> Top {
    let world = World::default();
    world.attended.store(true, Ordering::SeqCst);
    top_in(world, allowed, script).await
}

async fn top_in(world: World, allowed: Option<ProgramPlace>, script: &str) -> Top {
    let world = Arc::new(world);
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

/// The next thing that the owner is asked, as `id` picks it.
async fn asked<T>(top: &Top, id: impl Fn(&EventPayload) -> Option<T>) -> T {
    eventually(|| {
        top.events()
            .iter()
            .rev()
            .find_map(|event| id(&event.payload))
    })
    .await
}

async fn start_answered(top: &Top, reply: QuestionReply) -> Result<Arc<dyn ChildHandle>> {
    let answers = async {
        let id = asked(top, |payload| match payload {
            EventPayload::QuestionRequested { question_id, .. } => Some(question_id.clone()),
            _ => None,
        });
        let id = id.await;
        top.session.resolve_question(&id, reply).await.unwrap();
    };
    let (started, ()) = tokio::join!(top.model.start_child(spec()), answers);
    started
}

fn chose(choice: &str) -> QuestionReply {
    QuestionReply::AnsweredChoices {
        choices: vec![choice.to_owned()],
        context: None,
    }
}

#[tokio::test]
async fn the_owner_says_whether_it_may_work_there() {
    let script = "read a; echo done fine; read a";
    let top = attended(None, script).await;
    let agent = start_answered(&top, chose(IN_FOLDER)).await.unwrap();
    in_state(&agent, AgentState::Finished).await;
    for reply in [chose(NO), QuestionReply::Declined] {
        let top = attended(None, script).await;
        let refused = start_answered(&top, reply).await.err().unwrap();
        assert!(
            refused.to_string().contains("the user said no"),
            "{refused}"
        );
    }
}

async fn answers(top: &Top, answer: PermissionAnswer) -> String {
    let (id, line) = asked(top, |payload| match payload {
        EventPayload::PermissionRequested {
            permission_id,
            line,
            ..
        } => Some((permission_id.clone(), line.clone())),
        _ => None,
    })
    .await;
    top.session.resolve_permission(&id, answer).await.unwrap();
    line
}

#[tokio::test]
async fn what_it_asks_goes_to_the_owner_and_the_answer_back() {
    for (asks, shown, answer, back) in [
        ("runs make x", "make x", PermissionAnswer::Once, "yes"),
        ("edits a b", "edit a b", PermissionAnswer::Once, "yes"),
        (
            "wants page",
            "Fetch page",
            PermissionAnswer::deny(Some("use pnpm".to_owned())),
            "use pnpm",
        ),
    ] {
        let script = format!("read a; echo {asks}; read a; echo \"done $a\"; read a");
        let top = attended(Some(ProgramPlace::Folder), &script).await;
        let agent = top.model.start_child(spec()).await.unwrap();
        assert_eq!(answers(&top, answer).await, shown);
        let answered = agent.wait().await.unwrap().answer.unwrap_or_default();
        assert!(answered.contains(back), "{answered}");
    }
}

#[tokio::test]
async fn a_question_that_it_takes_back_is_no_longer_asked() {
    let script = "read a; echo runs make x; read a; echo withdrew 1; echo done fine; read a";
    let top = attended(Some(ProgramPlace::Folder), script).await;
    let agent = top.model.start_child(spec()).await.unwrap();
    asked(&top, |payload| {
        matches!(payload, EventPayload::PermissionRequested { .. }).then_some(())
    })
    .await;
    agent.send("never mind").await.unwrap();
    let outcome = agent.wait().await.unwrap();
    assert_eq!(outcome.answer.as_deref(), Some("fine"));
    asked(&top, |payload| {
        matches!(payload, EventPayload::PermissionResolved { .. }).then_some(())
    })
    .await;
}

/// Its answer is the last thing that it says, whoever tells it more on the way.
#[tokio::test]
async fn it_is_told_more_stopped_and_goes_on_with_its_own_conversation() {
    let script = "read a; echo session $SESSION-x; echo used; echo began ls; echo ended one; \
                  echo I wait; read b; echo \"done $SESSION: $a / $b\"; read a";
    let top = top(Some(ProgramPlace::Folder), script).await;
    let agent = top.model.start_child(spec()).await.unwrap();
    eventually(|| {
        let agent = &agent;
        let events = futures::FutureExt::now_or_never(agent.events())?.ok()?;
        let shown = format!("{events:?}");
        shown.contains("I wait").then_some(())
    })
    .await;
    // A run without a network gives it no work either.
    let offline = &top.hosting.place().offline;
    offline.store(true, Ordering::SeqCst);
    let refused = agent.send("use npm").await.unwrap_err().to_string();
    assert!(refused.contains("needs the network"), "{refused}");
    offline.store(false, Ordering::SeqCst);
    agent.send("use pnpm").await.unwrap();
    let outcome = agent.wait().await.unwrap();
    let answer = outcome.answer.unwrap();
    assert_eq!(answer, "none: You are an agent.  look / use pnpm");
    let program = agent.info().await.program.unwrap();
    assert_eq!(program.session.as_deref(), Some("none-x"));
    assert_eq!((program.input_tokens, program.output_tokens), (10, 2));
    assert!(agent.history(u64::MAX, 100).await.is_ok());

    agent.send("go on").await.unwrap();
    in_state(&agent, AgentState::Running).await;
    let stopped = agent.stop().await.unwrap();
    assert_eq!(stopped.state, AgentState::Stopped);

    // What it said of itself is in its file, for the next process.
    top.world.crash();
    let again = Top::over(Arc::clone(&top.world)).await;
    let agent = again.model.agent("1").await.unwrap().unwrap();
    let program = agent.info().await.program.unwrap();
    assert!(program.session.is_some());
    assert!(!agent.events().await.unwrap().is_empty());
}

#[tokio::test]
async fn something_at_its_side_is_heard_and_answered() {
    let script = "printf %s \"$SIDE\" > side.new; mv side.new side; read a; read b; \
                  echo \"done $b\"; read a";
    let top = top(Some(ProgramPlace::Folder), script).await;
    let agent = top.model.start_child(spec()).await.unwrap();
    let side = top.world.cwd().join("side");
    let side = eventually(|| std::fs::read_to_string(&side).ok()).await;
    let stream = tokio::net::UnixStream::connect(&side).await.unwrap();
    let (from, mut to) = stream.into_split();
    to.write_all(b"hello\n").await.unwrap();
    let heard = next_line(&mut BufReader::new(from)).await;
    assert_eq!(heard, Ok(Some("heard hello".to_owned())));
    let outcome = agent.wait().await.unwrap();
    asked(&top, |payload| match payload {
        EventPayload::Warning { message, .. } => message.contains("a.local").then_some(()),
        _ => None,
    })
    .await;
    assert_eq!(outcome.answer.as_deref(), Some("hello"));
    eventually(|| (!Path::new(&side).exists()).then_some(())).await;
}

#[tokio::test]
async fn it_is_told_once_what_it_has_not_committed() {
    let script = "read a; echo done early; read b; echo \"done $b\"; read a";
    let top = top(Some(ProgramPlace::Worktree), script).await;
    *top.world.uncommitted.lock().unwrap() = vec!["draft".to_owned()];
    let spec = spec().with_workspace(AgentWorkspace::Own);
    let agent = top.model.start_child(spec).await.unwrap();
    let answer = agent.wait().await.unwrap().answer.unwrap();
    assert!(answer.contains("1 file that is not committed"), "{answer}");
    assert!(answer.contains("draft"), "{answer}");
}

/// What it said before it was asked to commit is still its answer.
#[tokio::test]
async fn failing_after_its_answer_does_not_lose_the_answer() {
    let script = "read a; echo done early; read b; echo failed badly; read c";
    let top = top(Some(ProgramPlace::Worktree), script).await;
    *top.world.uncommitted.lock().unwrap() = vec!["draft".to_owned()];
    let spec = spec().with_workspace(AgentWorkspace::Own);
    let agent = top.model.start_child(spec).await.unwrap();
    let outcome = agent.wait().await.unwrap();
    assert_eq!(outcome.info.state, AgentState::Failed);
    assert_eq!(outcome.answer.as_deref(), Some("early"));
}

#[tokio::test]
async fn one_that_is_killed_or_cannot_run_says_so() {
    for (script, said) in [
        ("read a; kill -9 $$", "was ended by signal 9"),
        ("", "nowhere"),
    ] {
        let top = top(Some(ProgramPlace::Folder), script).await;
        let agent = top.model.start_child(spec()).await.unwrap();
        let outcome = agent.wait().await.unwrap();
        assert_eq!(outcome.info.state, AgentState::Failed);
        let why = outcome.info.reason.unwrap_or_default();
        assert!(why.contains(said), "{why}");
    }
}

/// It is told to stop in its own words first, and has the time to say that it did.
#[tokio::test]
async fn stopping_it_takes_its_question_back() {
    let script = "read a; echo runs make x; read b; echo \"$b\" > told; echo done; read c";
    let top = attended(Some(ProgramPlace::Folder), script).await;
    let agent = top.model.start_child(spec()).await.unwrap();
    asked(&top, |payload| {
        matches!(payload, EventPayload::PermissionRequested { .. }).then_some(())
    })
    .await;
    assert_eq!(agent.stop().await.unwrap().state, AgentState::Stopped);
    asked(&top, |payload| {
        matches!(payload, EventPayload::PermissionResolved { .. }).then_some(())
    })
    .await;
    let told = std::fs::read_to_string(top.world.cwd().join("told"));
    assert_eq!(told.unwrap().trim(), "interrupt");
}
