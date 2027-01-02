use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt, StreamExt};
use servo_agent_plugin_sdk::{
    AgentState, CallId, CommittedPayload, Error, Escalation, Event, Moment, ReqId, SessionDriver,
    StreamItem, TransientPayload, TurnReason, Warning,
};

use super::*;
use crate::agents::fake::{FakeTree, agent};
use crate::app::log::{Dice, EVERY, Log, everything};
use crate::app::{Block, Status, Tool, ToolState};

/// A session with `log` behind it.
fn stored(log: &Log) -> Arc<FakeTree> {
    let session = FakeTree::of([]);
    session.has_logged(log.events.clone());
    *session.model.lock().expect("not poisoned") = "a/model".to_owned();
    *session.cwd.lock().expect("not poisoned") = Some(PathBuf::from("/work/project"));
    session
}

/// The same while a turn runs, of which a surface that joins is told `moment`.
fn at_work(log: &Log, moment: Moment) -> Arc<FakeTree> {
    let session = stored(log);
    session.turn.send_replace(true);
    *session.moment.lock().expect("not poisoned") = moment;
    session
}

async fn joined(session: &Arc<FakeTree>) -> App {
    join(&**session, None, &[], None)
        .await
        .expect("it is joined")
        .0
}

/// Load every older page of `session` into `app`.
async fn loaded(app: &mut App, session: &Arc<FakeTree>) {
    while let Some(before) = app.older {
        let page = session.history(before, 1_000).await.expect("a page");
        app.older_asked(before);
        app.older_came(before, Some(page));
    }
}

/// `turns` turns of six events each.
fn long(turns: usize) -> Log {
    let mut log = Log::default();
    for turn in 0..turns {
        plain(&mut log, turn);
    }
    log
}

fn plain(log: &mut Log, turn: usize) {
    let words = format!("question {turn}");
    let call = format!("call {turn}");
    log.turn(&words)
        .reply(None, "", &[&call])
        .call(&call, 0)
        .reply(None, &format!("Answer {turn}."), &[])
        .turn_ends(&words, TurnReason::Completed);
}

fn delta(reasoning: Option<&str>, text: Option<&str>) -> Event {
    Event::transient(TransientPayload::ModelDelta {
        req_id: ReqId::from("r"),
        block: None,
        reasoning: reasoning.map(str::to_owned),
        text: text.map(str::to_owned),
        tool_call_delta: None,
        opaque: None,
    })
}

fn tool<'a>(app: &'a App, id: &str) -> &'a Tool {
    let id = CallId::new(id);
    let mut tools = app.blocks.iter().filter_map(|block| match block {
        Block::Tool(tool) if tool.call_id == id => Some(tool),
        _ => None,
    });
    tools.next_back().expect("the command has a row")
}

/// Whether `clock` reads `ms`, give or take what this machine is held up for.
#[track_caller]
fn reads(clock: Option<Duration>, ms: u64) {
    let clock = clock.expect("there is a clock");
    let from = Duration::from_millis(ms);
    assert!(
        clock >= from && clock < from + Duration::from_secs(20),
        "it reads {clock:?} and not {from:?}"
    );
}

#[tokio::test]
async fn a_long_session_opens_with_its_newest_events() {
    let log = long(1_000);
    let session = stored(&log);
    let mut app = joined(&session).await;
    let first = app.older.expect("the rest is not loaded");
    assert!(first > 5_000, "it loaded from {first} on");
    let rows = everything(&mut app).join("\n");
    assert!(rows.contains("Answer 999."), "{rows}");
    assert!(!rows.contains("Answer 0."), "{rows}");
    assert!(app.committed());
    assert_eq!(app.status, Status::Idle);
    assert_eq!(app.turn_ms, None);

    loaded(&mut app, &session).await;
    let whole = joined(&stored(&long(1_000))).await.blocks.len();
    assert!(app.blocks.len() > whole, "the first ones are there now");
}

#[tokio::test]
async fn a_short_session_opens_whole() {
    let mut app = joined(&stored(&long(3))).await;
    assert_eq!(app.older, None);
    let rows = everything(&mut app).join("\n");
    assert!(rows.contains("question 0"), "{rows}");
}

#[tokio::test]
async fn a_session_with_no_log_opens_empty() {
    let session = stored(&Log::default());
    let app = joined(&session).await;
    assert_eq!(app.older, None);
    assert!(app.blocks.is_empty());
    assert!(!app.committed());
    assert_eq!(app.status, Status::Idle);
}

/// What is said from the moment on comes over the stream, once.
#[tokio::test]
async fn what_a_session_says_after_it_was_joined_comes_over_the_stream() {
    let session = stored(&long(200));
    let (_, mut events) = join(&*session, None, &[], None)
        .await
        .expect("it is joined");
    assert!(events.next().now_or_never().is_none(), "nothing yet");
    session.commit(CommittedPayload::SteerRefused {
        turn_id: "turn".to_owned().into(),
    });
    let Some(StreamItem::Event { event, .. }) = events.next().await else {
        panic!("it says something");
    };
    assert_eq!(event.payload.event_type(), "steer.refused");
}

#[tokio::test]
async fn what_the_session_opened_with_stands_below_its_log() {
    let warnings = [Warning::new("The config has a typo", "Fix it")];
    let session = stored(&long(200));
    let (app, _) = join(&*session, None, &warnings, None)
        .await
        .expect("it joins");
    assert!(matches!(app.blocks.last(), Some(Block::Warning { .. })));
}

#[tokio::test]
async fn a_session_that_cannot_be_joined_says_why() {
    let session = stored(&long(3));
    session.sits_on("watch");
    session.answers("watch", Err(Error::Other("the log is damaged".to_owned())));
    let refused = join(&*session, None, &[], None).await;
    let refused = refused.map(drop).expect_err("it is not joined");
    assert!(refused.to_string().contains("the log is damaged"));
}

/// The newest events can hold less than a screen of rows, as commands folded into one do.
#[tokio::test]
async fn a_session_opens_with_a_few_screens_of_rows() {
    let mut log = long(1_000);
    log.turn("a lot of work").reply(None, "Looking.", &[]);
    for call in 0..300 {
        log.call(&format!("quiet {call}"), 0);
    }
    log.turn_ends("a lot of work", TurnReason::Completed);
    let mut app = joined(&stored(&log)).await;
    assert!(app.older.is_some(), "not all of it is loaded");
    let rows = everything(&mut app).len();
    assert!(rows > 150, "there are {rows} rows");
}

#[tokio::test]
async fn a_turn_that_runs_is_shown_from_its_start() {
    let mut log = long(300);
    log.turn("a lot of work");
    for call in 0..1_000 {
        log.reply(None, &format!("Step {call}."), &[&format!("step {call}")])
            .call(&format!("step {call}"), 0);
    }
    let log = log.written(0);
    let mut app = joined(&at_work(&log, Moment::default())).await;
    let asked =
        |block: &Block| matches!(block, Block::User { text, .. } if text == "a lot of work");
    let first = |block: &Block| matches!(block, Block::Reply { text, .. } if text == "Step 0.");
    assert!(app.blocks.iter().any(asked));
    assert!(app.blocks.iter().any(first));
    assert!(
        app.older.is_some(),
        "what was before the turn is not loaded"
    );
    assert_eq!(app.status, Status::Working);
    app.spin();
    reads(app.turn_ms.map(Duration::from_millis), 3_000 * EVERY);
}

/// The clock of the thought runs from when the model was asked: the log does not say when
/// it began to think.
#[tokio::test]
async fn a_reply_that_is_being_written_is_there_as_far_as_it_is() {
    let mut log = long(100);
    log.turn("why").asks();
    let session = at_work(
        &log.written(9_000),
        Moment::default().with_live(vec![delta(Some("Because "), None)]),
    );
    let mut app = joined(&session).await;
    app.spin();
    assert_eq!(app.status, Status::Thinking);
    let Some(Block::Reply {
        reasoning, thought, ..
    }) = app.blocks.last()
    else {
        panic!("there is no reply");
    };
    assert_eq!(reasoning, "Because ");
    reads(*thought, 9_000);
    reads(app.turn_ms.map(Duration::from_millis), 9_000 + EVERY);

    // The next piece goes on where the first left off.
    app.apply(StreamItem::Event {
        event: Box::new(delta(None, Some("It rains."))),
        queued_at_unix_us: None,
    });
    let Some(Block::Reply {
        reasoning, text, ..
    }) = app.blocks.last()
    else {
        panic!("there is no reply");
    };
    assert_eq!((&**reasoning, &**text), ("Because ", "It rains."));
}

/// How long the model thought is not known until the reply is over, so nothing is said.
#[tokio::test]
async fn a_thought_that_was_over_already_says_no_time() {
    let mut log = long(100);
    log.turn("why").asks();
    let live = vec![
        delta(Some("Because "), None),
        delta(None, Some("It rains.")),
    ];
    let session = at_work(&log.written(9_000), Moment::default().with_live(live));
    let mut app = joined(&session).await;
    app.spin();
    assert_eq!(app.status, Status::Writing);
    let rows = everything(&mut app).join("\n");
    assert!(rows.contains("It rains."), "{rows}");
    assert!(!rows.contains("Thought for"), "{rows}");
}

#[tokio::test]
async fn a_command_that_runs_has_its_output_so_far_and_its_clock() {
    let mut log = long(100);
    log.turn("test it")
        .reply(None, "", &["tests"])
        .call_starts("tests");
    let printed = TransientPayload::ToolOutput {
        call_id: CallId::new("tests"),
        data: "one passed\ntwo passed\n".to_owned(),
    };
    let session = at_work(
        &log.written(7_000),
        Moment::default().with_live(vec![Event::transient(printed)]),
    );
    let mut app = joined(&session).await;
    app.spin();
    assert_eq!(app.status, Status::Executing);
    let running = tool(&app, "tests");
    assert!(running.state == ToolState::Running);
    assert_eq!(running.output, "one passed\ntwo passed\n");
    reads(running.duration_ms.map(Duration::from_millis), 7_000);
}

#[tokio::test]
async fn a_command_of_the_persons_that_runs_is_there_too() {
    let mut log = long(100);
    log.shell_starts("make");
    let printed = TransientPayload::ShellOutput {
        shell_id: CallId::new("make"),
        data: "building\n".to_owned(),
    };
    let session = at_work(
        &log.written(5_000),
        Moment::default().with_live(vec![Event::transient(printed)]),
    );
    let mut app = joined(&session).await;
    app.spin();
    assert!(app.person_running());
    let running = tool(&app, "make");
    assert_eq!(running.output, "building\n");
    reads(running.duration_ms.map(Duration::from_millis), 5_000);
}

/// The wait before a request is made again goes on from where it was.
#[tokio::test]
async fn a_request_that_waits_to_be_made_again_counts_down_from_when_it_failed() {
    let mut log = long(100);
    log.turn("why").asks().add(CommittedPayload::ModelRetry {
        req_id: ReqId::from("r"),
        attempt: 1,
        max_attempts: Some(5),
        retry_in_ms: 60_000,
        error_kind: servo_agent_plugin_sdk::ErrorKind::new("overloaded"),
        status: Some(529),
        message: None,
    });
    let app = joined(&at_work(&log.written(20_000), Moment::default())).await;
    let Status::Retrying(retry) = &app.status else {
        panic!("it says {:?}", app.status);
    };
    let left = retry.at.expect("it counts down") - std::time::Instant::now();
    assert!(
        left <= Duration::from_secs(40) && left > Duration::from_secs(20),
        "{left:?} are left"
    );
}

/// A log that a process left behind says that a turn began, and nothing runs.
#[tokio::test]
async fn a_turn_that_was_cut_off_is_not_shown_as_running() {
    let mut log = long(100);
    log.turn("why").reply(None, "", &["a"]).call("a", 0);
    let mut app = joined(&stored(&log)).await;
    app.spin();
    assert_eq!(app.status, Status::Idle);
    assert_eq!(app.turn_ms, None);
}

/// What waits for an answer is asked once, whether the newest events hold it or not.
#[tokio::test]
async fn what_waits_for_an_answer_is_asked() {
    let mut log = Log::default();
    log.agent("1", "reviewer")
        .add(CommittedPayload::PermissionRequested {
            permission_id: "perm_1".into(),
            call_id: None,
            line: "git push".to_owned(),
            items: Vec::new(),
            unreadable: None,
            rerun: false,
            agent: Some(servo_agent_plugin_sdk::AskingAgent::new("1", "reviewer")),
            shell: None,
            view: None,
        });
    let asked_long_ago = log.events.last().expect("it was asked").clone();
    for turn in 0..300 {
        plain(&mut log, turn);
    }
    log.turn("which one")
        .reply(None, "", &["ask"])
        .call_starts("ask")
        .add(CommittedPayload::QuestionRequested {
            question_id: "q_1".to_owned().into(),
            call_id: "ask".into(),
            question: "Which port?".to_owned(),
            title: None,
            choices: Vec::new(),
            multiple: false,
            allow_blank: false,
            own_words: false,
            look: servo_agent_plugin_sdk::QuestionLook::default(),
            page: None,
            agent: None,
            steps: Vec::new(),
            later: false,
        });
    let question = log.events.last().expect("it was asked").clone();
    let waiting = vec![asked_long_ago, question];
    let mut app = joined(&at_work(&log, Moment::default().with_waiting(waiting))).await;
    assert_eq!(app.agent_asks.len(), 1);
    assert!(app.question.is_some());
    assert!(app.questions.is_empty(), "it is asked once");
    assert_eq!(tool(&app, "ask").questions, 1, "and counted once");
    everything(&mut app);

    let mut log = long(100);
    log.turn("run it")
        .reply(None, "", &["a"])
        .call_starts("a")
        .add(CommittedPayload::ApprovalRequested {
            approval_id: "apr_1".into(),
            call_id: "a".into(),
            detail: Escalation::new(Some(1), Vec::new(), None),
        });
    let waiting = vec![log.events.last().expect("it was asked").clone()];
    let app = joined(&at_work(&log, Moment::default().with_waiting(waiting))).await;
    assert!(app.approval.is_some());
}

/// The part that was to come before what is shown cannot be had. What is there is shown.
#[tokio::test]
async fn a_session_whose_older_events_cannot_be_read_opens_all_the_same() {
    let mut log = long(300);
    log.turn("a lot of work");
    for call in 0..1_000 {
        log.call(&format!("step {call}"), 0);
    }
    let session = at_work(&log, Moment::default());
    session.sits_on("history");
    session.answers("history", Err(Error::Other("the host is gone".to_owned())));
    let mut app = joined(&session).await;
    assert!(app.older.is_some());
    let rows = everything(&mut app).join("\n");
    assert!(
        rows.contains("Older messages could not be loaded"),
        "{rows}"
    );
}

/// A session in which only the person ran commands lately.
#[tokio::test]
async fn the_tokens_of_the_last_reply_are_known_however_long_ago_it_was() {
    let mut log = long(3);
    let usage = joined(&stored(&log)).await.usage;
    assert!(usage.is_some());
    for shell in 0..1_000 {
        log.shell(&format!("shell {shell}"));
    }
    let app = joined(&stored(&log)).await;
    assert_eq!(app.usage, usage);
    assert_eq!(app.last, Some(TurnReason::Completed));
}

/// An agent that was started long ago answers. Its name is not in what is loaded.
#[tokio::test]
async fn an_agent_from_before_answers_by_its_name() {
    let mut log = Log::default();
    log.agent("1", "reviewer");
    for turn in 0..300 {
        plain(&mut log, turn);
    }
    let session = stored(&log);
    session.add(agent("1", "reviewer", AgentState::Running));
    let mut app = joined(&session).await;
    assert!(app.older.is_some());
    let before = log.events.len();
    log.agent_ends("1", AgentState::Finished)
        .agent_answers("1", "It is fine.");
    for event in &log.events[before..] {
        app.apply(StreamItem::Event {
            event: Box::new(event.clone()),
            queued_at_unix_us: None,
        });
    }
    let Some(Block::Report { title, .. }) = app.blocks.last() else {
        panic!("there is no answer");
    };
    assert_eq!(title, "reviewer agent completed");
}

/// Everything a surface counts over the log is what it would be with all of it loaded, for
/// any log, both at once and after the rest has come.
#[tokio::test]
async fn what_is_counted_over_the_log_does_not_depend_on_how_much_is_loaded() {
    for seed in 0..12 {
        let mut dice = Dice::new(seed);
        let turns = 40 + dice.roll(80);
        let log = Log::random_alone(&mut dice, turns);
        let session = stored(&log);
        let mut whole = crate::app::log::opened(log.from(1), Default::default());
        let mut app = joined(&session).await;
        if app.older.is_none() {
            assert!(log.events.len() < 1_500, "seed {seed} was read whole");
        }
        for all in [false, true] {
            let what = format!("seed {seed}, all of it: {all}");
            assert_eq!(app.usage, whole.usage, "{what}");
            assert_eq!(app.last, whole.last, "{what}");
            assert_eq!(app.status, whole.status, "{what}");
            assert_eq!(app.model, whole.model, "{what}");
            assert_eq!(app.cwd, whole.cwd, "{what}");
            assert_eq!(app.turn, whole.turn, "{what}");
            assert_eq!(app.logged_end(), whole.logged_end(), "{what}");
            assert!(app.committed(), "{what}");
            loaded(&mut app, &session).await;
        }
        assert_eq!(everything(&mut app), everything(&mut whole), "seed {seed}");
    }
}

/// The agents at work are known by what they were started from, as the session says and not
/// as its log does: that of a fork starts with the agents of another session.
#[tokio::test]
async fn the_agents_at_work_are_those_the_session_has() {
    let of = |id, state| agent(id, "a label", state).with_definition(Some("reviewer".to_owned()));
    let session = FakeTree::of([
        of("2", servo_agent_plugin_sdk::AgentState::Running),
        of("2.1", servo_agent_plugin_sdk::AgentState::Running),
        of("3", servo_agent_plugin_sdk::AgentState::Finished),
        agent(
            "4",
            "no definition",
            servo_agent_plugin_sdk::AgentState::Running,
        ),
    ]);
    let (app, _) = join(&*session, None, &[], None).await.expect("joined");
    let working = app.working.iter();
    let working: Vec<_> = working
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    assert_eq!(working, [("2", "reviewer")]);
}

/// A path of another machine says nothing about the folder of that name here.
#[tokio::test]
async fn a_session_of_another_machine_reads_nothing_of_its_folder_here() {
    let here = tempfile::tempdir().expect("a folder");
    let project = here.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("a folder");
    std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/not-its\n").expect("a branch");
    let session = stored(&long(3));
    *session.cwd.lock().expect("not poisoned") = Some(project.clone());
    assert_eq!(joined(&session).await.branch.as_deref(), Some("not-its"));

    let mini = Machine::new("mini").with_home(Some(here.path().to_path_buf()));
    let (app, _) = join(&*session, None, &[], Some(Arc::new(mini)))
        .await
        .expect("it is joined");
    assert_eq!(app.cwd, "~/project");
    assert_eq!(app.workspace, project);
    assert_eq!((&app.branch, &app.folder), (&None, &None));
}
