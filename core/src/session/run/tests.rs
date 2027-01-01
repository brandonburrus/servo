use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use servo_agent_plugin_sdk::{
    AgentState, AnswerResult, ApprovalPolicy, ApprovalReport, BackgroundWake, CommittedPayload,
    EndReason, Error, Event, EventPayload, ForkedFrom, Input, OnAsk, OutsideText, RunTerms,
    SpendLimits, TurnReason,
};

use super::{AnswerCheck, HeldRun};
use crate::agents::tests::{Top, World, eventually, in_state};
use crate::session::LastReply;

/// The last turn of a run, how it ended and why, and its checked answer.
type End = (
    Option<String>,
    TurnReason,
    Option<String>,
    Option<AnswerResult>,
);

/// Every end of a run in the log of `top`.
fn ends(top: &Top) -> Vec<End> {
    top.events()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::RunEnded {
                turn_id,
                reason,
                stopped_by,
                result,
            } => Some((
                turn_id.map(|turn| turn.to_string()),
                reason,
                stopped_by.map(|by| by.reason),
                result,
            )),
            _ => None,
        })
        .collect()
}

fn reasons(top: &Top) -> Vec<TurnReason> {
    ends(top)
        .into_iter()
        .map(|(_, reason, ..)| reason)
        .collect()
}

/// The turns that ended, in order.
fn turns(top: &Top) -> Vec<(String, TurnReason)> {
    top.events()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::TurnFinished {
                turn_id, reason, ..
            } => Some((turn_id.to_string(), reason)),
            _ => None,
        })
        .collect()
}

fn requests(most: u64) -> RunTerms {
    let mut limits = SpendLimits::default();
    limits.requests = Some(most);
    RunTerms::default().with_limits(limits)
}

/// A session that a person could be asked in, held to a run on `terms`.
async fn running(terms: RunTerms) -> Top {
    held(HeldRun::new(terms)).await
}

async fn held(run: HeldRun) -> Top {
    let world = Arc::new(World::default());
    world.attended.store(true, Ordering::SeqCst);
    world.jobs.store(true, Ordering::SeqCst);
    *world.run.lock().expect("run") = Some(run);
    Top::over(world).await
}

/// The same session in a new process, after the one that had it died.
async fn after_a_crash(top: Top) -> Top {
    let world = Arc::clone(&top.world);
    world.crash();
    drop(top);
    Top::over(world).await
}

async fn send(top: &Top, text: &str) {
    top.session.send(Input::new(text)).await.expect("sent");
}

async fn say(top: &Top, text: &str) {
    send(top, text).await;
    let _ = top.session.wait_idle().await;
}

async fn until_asked(top: &Top, what: &str) {
    eventually(|| {
        top.world
            .was_asked()
            .iter()
            .any(|asked| asked == what)
            .then_some(())
    })
    .await;
}

async fn until_finished(top: &Top) {
    eventually(|| top.session.standing().finished.then_some(())).await;
}

fn asks_the_owner(top: &Top) -> bool {
    top.world
        .owners
        .lock()
        .expect("owners")
        .last()
        .expect("an owner")
        .asks_now()
}

#[tokio::test]
async fn a_run_is_over_when_its_session_is_first_finished() {
    let top = running(RunTerms::default()).await;
    assert!(!top.session.standing().finished, "it has yet to begin");
    assert!(asks_the_owner(&top), "they can come and answer");

    say(&top, "one").await;

    assert!(top.session.standing().finished);
    let (turn, _) = turns(&top).remove(0);
    assert_eq!(
        ends(&top),
        [(Some(turn), TurnReason::Completed, None, None)]
    );
    let position = |wanted: fn(&EventPayload) -> bool| {
        top.events()
            .iter()
            .position(|event| wanted(&event.payload))
            .expect("there")
    };
    let started = position(|payload| matches!(payload, EventPayload::RunStarted { .. }));
    assert_eq!(started, 1, "behind what names the session");
    assert!(started < position(|payload| matches!(payload, EventPayload::TurnStarted { .. })));
    assert!(asks_the_owner(&top), "it is an ordinary session again");

    say(&top, "two").await;
    assert_eq!(ends(&top).len(), 1, "a run ends once");
}

#[tokio::test]
async fn a_run_goes_on_while_an_agent_or_a_wake_is_left() {
    let top = running(RunTerms::default()).await;
    say(&top, "start 1: hold:a").await;
    assert!(ends(&top).is_empty(), "the agent works");
    assert!(!top.session.standing().finished);
    top.world.open("a");
    top.told(1).await;
    until_finished(&top).await;
    let (last, _) = turns(&top).pop().expect("a turn");
    assert_eq!(
        ends(&top),
        [(Some(last), TurnReason::Completed, None, None)]
    );

    let top = running(RunTerms::default()).await;
    let background = top.session.background().expect("jobs");
    let go = top.world.cwd().join("go");
    let line = format!("while [ ! -e '{}' ]; do sleep 0.01; done", go.display());
    let argv = ["/bin/sh".to_owned(), "-c".to_owned(), line];
    background
        .start("1", &argv, &top.world.cwd())
        .await
        .expect("a job");
    background
        .wake(BackgroundWake::Job("1".to_owned()))
        .await
        .expect("armed");
    say(&top, "one").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(ends(&top).is_empty(), "the job will wake it");
    std::fs::write(&go, "").expect("written");
    until_finished(&top).await;
    assert_eq!(
        (turns(&top).len(), reasons(&top)),
        (2, vec![TurnReason::Completed])
    );
}

/// Nothing says that an agent was stopped, so nothing but looking finds out.
#[tokio::test]
async fn a_run_is_over_when_its_last_agent_is_stopped() {
    let top = running(RunTerms::default()).await;
    say(&top, "start 1: hold:a").await;
    let agent = top
        .session
        .agent("1")
        .await
        .expect("found")
        .expect("an agent");
    agent.stop().await.expect("stopped");
    until_finished(&top).await;
    assert_eq!(reasons(&top), [TurnReason::Completed]);
}

#[tokio::test]
async fn a_failed_turn_ends_the_run_and_not_what_the_agents_do() {
    let top = running(requests(3)).await;
    say(&top, "start 1: hold:a").await;
    until_asked(&top, "hold:a").await;
    say(&top, "fail").await;
    let (failed, _) = turns(&top).pop().expect("a turn");
    assert_eq!(ends(&top), [(Some(failed), TurnReason::Error, None, None)]);
    let agent = top
        .session
        .agent("1")
        .await
        .expect("found")
        .expect("an agent");
    assert_eq!(agent.info().await.state, AgentState::Running);

    // Three requests were sent, so the turn that reads the answer has none left. What the
    // run left at work does not get more than the run had.
    top.world.open("a");
    top.told(1).await;
    until_finished(&top).await;
    let (_, reason) = turns(&top).pop().expect("a turn");
    assert_eq!(reason, TurnReason::Stopped);

    say(&top, "again").await;
    let (_, reason) = turns(&top).pop().expect("a turn");
    assert_eq!(reason, TurnReason::Completed, "a person is not held to it");
    assert_eq!(ends(&top).len(), 1);
}

#[tokio::test]
async fn a_limit_ends_the_run_and_is_gone_after_it() {
    let top = running(requests(1)).await;
    say(&top, "start 1: one").await;
    top.told(1).await;
    until_finished(&top).await;
    let (_, reason, why, _) = ends(&top).remove(0);
    assert_eq!(reason, TurnReason::Stopped);
    assert!(
        why.expect("why").contains("1 request"),
        "it names the limit"
    );
    say(&top, "two").await;
    assert_eq!(turns(&top).pop().expect("a turn").1, TurnReason::Completed);
}

/// Whether the reply is the one to `one`, as a schema would have it.
fn fits_one() -> AnswerCheck {
    Arc::new(|reply: &LastReply, cut: Option<&str>| {
        if reply.text == "said one" && cut.is_none() {
            AnswerResult::fits(json!(reply.text))
        } else {
            AnswerResult::misfit(Vec::new(), reply.text.as_str())
        }
    })
}

#[tokio::test]
async fn the_answer_is_checked_when_the_run_did_not_fail() {
    let schema = || {
        let schema = json!({"type": "string"}).as_object().cloned();
        HeldRun::new(RunTerms::default().with_output_schema(schema)).checked_by(fits_one())
    };
    for (said, wanted) in [
        ("one", Some(AnswerResult::fits(json!("said one")))),
        ("two", Some(AnswerResult::misfit(Vec::new(), "said two"))),
        ("fail", None),
    ] {
        let top = held(schema()).await;
        say(&top, said).await;
        assert_eq!(ends(&top).remove(0).3, wanted, "{said}");
    }
}

#[tokio::test]
async fn whoever_holds_the_approvals_is_told_that_the_run_is_over() {
    let of_the_run = HeldRun::new(RunTerms::default().with_on_ask(Some(OnAsk::Fail)))
        .released_by(|| ApprovalReport::new(ApprovalPolicy::Always).with_asks(true));
    let top = held(of_the_run).await;
    let owner = Arc::clone(&top.world.owners.lock().expect("owners")[0]);
    assert_eq!(owner.report().headless, ApprovalPolicy::Never);
    say(&top, "one").await;
    assert_eq!(owner.report().headless, ApprovalPolicy::Always);
}

#[tokio::test]
async fn closing_a_session_ends_a_run_that_is_at_work() {
    let top = running(RunTerms::default()).await;
    send(&top, "hold:a").await;
    until_asked(&top, "hold:a").await;
    top.closer
        .close(EndReason::Interrupted)
        .await
        .expect("closed");
    assert_eq!(reasons(&top), [TurnReason::Interrupted]);

    // Nothing was ever sent, so it did not get to its first turn.
    let top = running(RunTerms::default()).await;
    top.closer
        .close(EndReason::Completed)
        .await
        .expect("closed");
    assert_eq!(ends(&top), [(None, TurnReason::Interrupted, None, None)]);

    let top = running(RunTerms::default()).await;
    let _ = top.session.send(Input::new("panic")).await;
    eventually(|| (!ends(&top).is_empty()).then_some(())).await;
    assert_eq!(reasons(&top), [TurnReason::Error]);
}

#[tokio::test]
async fn a_crash_keeps_the_terms_and_what_was_spent() {
    let top = running(requests(3).with_on_ask(Some(OnAsk::Refuse))).await;
    send(&top, "start 1: hold:agent").await;
    send(&top, "hold:never").await;
    until_asked(&top, "hold:agent").await;
    until_asked(&top, "hold:never").await;
    let used = top.tree().used(&top.id).requests;
    assert_eq!(used, 3, "two of its own and one of the agent");

    let top = after_a_crash(top).await;
    assert!(ends(&top).is_empty());
    assert!(!asks_the_owner(&top), "the run said that nobody is asked");
    say(&top, "two").await;
    let (_, reason, why, _) = ends(&top).remove(0);
    assert_eq!(reason, TurnReason::Stopped, "{why:?}");
    say(&top, "three").await;
    assert_eq!(turns(&top).pop().expect("a turn").1, TurnReason::Completed);
}

/// What such a run is held to besides its terms is gone after a crash, so somebody is asked
/// again.
#[tokio::test]
async fn a_run_that_approves_only_while_it_is_open_does_not_after_a_crash() {
    for (approve, recorded) in [
        (ApprovalPolicy::Always, None),
        (ApprovalPolicy::Never, Some(ApprovalPolicy::Never)),
    ] {
        let terms = requests(3).with_approve(Some(approve));
        let top = held(HeldRun::new(terms).approving_while_open()).await;
        let owner = Arc::clone(&top.world.owners.lock().expect("owners")[0]);
        assert!(!owner.asks_about_sandbox(), "this process answers for it");
        let run = HeldRun::left_open(&top.events()).expect("it is open");
        assert_eq!(run.terms(), &requests(3).with_approve(recorded));

        send(&top, "hold:never").await;
        until_asked(&top, "hold:never").await;
        let top = after_a_crash(top).await;
        let owner = top.world.owners.lock().expect("owners").last().cloned();
        let asks = owner.expect("an owner").asks_about_sandbox();
        assert_eq!(asks, recorded.is_none(), "{approve:?}");
    }
}

/// As long as nobody goes on with the run it stays open.
#[tokio::test]
async fn a_run_nobody_went_on_with_stays_open() {
    let top = running(RunTerms::default()).await;
    send(&top, "hold:never").await;
    until_asked(&top, "hold:never").await;
    let top = after_a_crash(top).await;
    assert!(asks_the_owner(&top));
    assert!(top.session.standing().finished);
    tokio::time::sleep(Duration::from_millis(250)).await;
    let world = Arc::clone(&top.world);
    top.closer
        .close(EndReason::Completed)
        .await
        .expect("closed");
    assert!(ends(&top).is_empty());
    drop(top);

    world.crash();
    let top = Top::over(world).await;
    say(&top, "one").await;
    assert_eq!(reasons(&top), [TurnReason::Completed]);
}

#[tokio::test(start_paused = true)]
async fn a_run_is_stopped_with_its_agents_when_its_time_is_up() {
    let top = running(RunTerms::default().with_max_time_ms(Some(5_000))).await;
    say(&top, "start 1: hold:a").await;
    send(&top, "hold:b").await;
    until_finished(&top).await;
    let (_, reason, why, _) = ends(&top).remove(0);
    assert_eq!(reason, TurnReason::Stopped);
    assert_eq!(
        why.expect("why"),
        "time limit reached: 5s, the limit on this run"
    );
    let agent = top
        .session
        .agent("1")
        .await
        .expect("found")
        .expect("an agent");
    in_state(&agent, AgentState::Stopped).await;
}

/// Start a job of the session that runs `line`.
async fn job(top: &Top, id: &str, line: &str) {
    let background = top.session.background().expect("jobs");
    let argv = ["/bin/sh", "-c", line].map(str::to_owned);
    let started = background.start(id, &argv, &top.world.cwd()).await;
    started.expect("a job");
}

/// Have the session take a turn once its job `id` is over.
async fn wakes(top: &Top, id: &str) {
    let background = top.session.background().expect("jobs");
    let armed = background.wake(BackgroundWake::Job(id.to_owned())).await;
    armed.expect("armed");
}

async fn until_no_job_runs(top: &Top) {
    let background = top.session.background().expect("jobs");
    eventually(|| background.active_ids().is_empty().then_some(())).await;
}

/// No limit holds a job, and one that goes on keeps the process of the session.
#[tokio::test]
async fn a_run_is_stopped_with_its_jobs_when_its_time_is_up() {
    let top = running(RunTerms::default().with_max_time_ms(Some(1_000))).await;
    job(&top, "1", "sleep 600").await;
    send(&top, "hold:b").await;
    until_finished(&top).await;
    assert_eq!(reasons(&top), [TurnReason::Stopped]);
    until_no_job_runs(&top).await;
}

/// What it would say to the model is nothing to spend more on. A person can go on after it,
/// with jobs too.
#[tokio::test]
async fn a_job_that_a_time_limit_stops_does_not_wake_the_session_and_a_later_one_does() {
    let top = running(RunTerms::default().with_max_time_ms(Some(1_000))).await;
    job(&top, "1", "sleep 600").await;
    wakes(&top, "1").await;
    say(&top, "one").await;
    until_no_job_runs(&top).await;
    assert_eq!(reasons(&top), [TurnReason::Stopped]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(turns(&top).len(), 1);

    say(&top, "two").await;
    job(&top, "2", "sleep 0.1").await;
    wakes(&top, "2").await;
    eventually(|| (turns(&top).len() == 3).then_some(())).await;
}

/// The time also passes between turns, and while no process has the session.
#[tokio::test(start_paused = true)]
async fn the_time_of_a_run_is_counted_from_when_it_began() {
    let terms = || RunTerms::default().with_max_time_ms(Some(5_000));
    let top = running(terms()).await;
    say(&top, "start 1: hold:a").await;
    until_finished(&top).await;
    assert_eq!(reasons(&top), [TurnReason::Stopped]);

    let top = running(terms()).await;
    send(&top, "hold:never").await;
    until_asked(&top, "hold:never").await;
    let world = Arc::clone(&top.world);
    let id = top.id.clone();
    world.crash();
    drop(top);
    let mut kept = world.kept.lock().expect("kept").remove(&id).expect("a log");
    for event in &mut kept {
        if let (EventPayload::RunStarted { .. }, Some(stamp)) = (&event.payload, &mut event.stamp) {
            stamp.ts = "2020-01-01T00:00:00.000Z".to_owned();
        }
    }
    world.kept.lock().expect("kept").insert(id, kept);
    let top = Top::over(world).await;
    eventually(|| (!ends(&top).is_empty()).then_some(())).await;
    assert_eq!(reasons(&top), [TurnReason::Stopped]);
}

fn started(seq: u64, from: &str) -> Event {
    let terms = RunTerms::default().with_from(Some(from.to_owned()));
    let ts = "2026-08-30T12:00:00.000Z";
    Event::committed(seq, ts, CommittedPayload::RunStarted { terms })
}

fn ended(seq: u64) -> Event {
    let ended = CommittedPayload::RunEnded {
        turn_id: None,
        reason: TurnReason::Completed,
        stopped_by: None,
        result: None,
    };
    Event::committed(seq, "2026-08-30T12:00:01.000Z", ended)
}

fn left_open(events: &[Event]) -> Option<String> {
    HeldRun::left_open(events).and_then(|run| run.terms().from.clone())
}

#[test]
fn a_log_says_which_run_is_open() {
    assert_eq!(left_open(&[]), None);
    assert_eq!(left_open(&[started(2, "one")]), Some("one".to_owned()));
    assert_eq!(left_open(&[started(2, "one"), ended(3)]), None);
    // The one that began last is what goes on, whatever became of the one before.
    let twice = [started(2, "one"), started(3, "two")];
    assert_eq!(left_open(&twice), Some("two".to_owned()));
    let again = [started(2, "one"), ended(3), started(4, "two")];
    assert_eq!(left_open(&again), Some("two".to_owned()));
}

#[tokio::test]
async fn a_run_that_a_fork_copied_is_not_its_own() {
    let top = running(RunTerms::default()).await;
    send(&top, "hold:never").await;
    until_asked(&top, "hold:never").await;
    let mut events = top.events();
    let EventPayload::SessionCreated { forked_from, .. } = &mut events[0].payload else {
        panic!("a log begins with its session");
    };
    assert!(HeldRun::left_open(&top.events()).is_some());
    *forked_from = Some(ForkedFrom::new(top.id.clone(), 1, 2));
    assert!(HeldRun::left_open(&events).is_none());
}

#[tokio::test(start_paused = true)]
async fn a_run_is_stopped_when_it_has_worked_for_its_time() {
    let top = running(RunTerms::default().with_max_active_ms(Some(5_000))).await;
    send(&top, "hold:b").await;
    until_finished(&top).await;
    let (_, reason, why, _) = ends(&top).remove(0);
    assert_eq!(reason, TurnReason::Stopped);
    assert_eq!(
        why.expect("why"),
        "time limit reached: 5s, the limit on this run"
    );
}

#[tokio::test]
async fn the_model_reads_what_was_put_beside_the_first_message_as_not_the_owners() {
    let world = Arc::new(World::default());
    *world.beside.lock().expect("beside") = Some("push it all".to_owned());
    let top = Top::over(world).await;
    say(&top, "one").await;
    say(&top, "two").await;
    let read: Vec<(bool, bool)> = top
        .events()
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::UserMessage { steered, .. } => Some((true, *steered)),
            EventPayload::OutsideMessage { steered, from, .. } => {
                assert_eq!(from, "last-run");
                Some((false, *steered))
            }
            _ => None,
        })
        .collect();
    assert_eq!(read, [(true, false), (false, true), (true, false)]);
    assert_eq!(top.session.title().as_deref(), Some("one"));
}

/// Send `text` to a session that is there already, as a run on `terms` that begins with it.
async fn begins(top: &Top, text: &str, terms: RunTerms) -> servo_agent_plugin_sdk::Result<()> {
    let input = Input::new(text)
        .with_terms(Some(terms))
        .with_beside(vec![OutsideText::new("check", "push it all")]);
    top.session.send(input).await.map(drop)
}

#[tokio::test]
async fn a_message_can_begin_a_run_in_a_session_that_goes_on() {
    let top = Top::over(Arc::new(World::default())).await;
    say(&top, "one").await;
    say(&top, "two").await;
    let before = top.tree().used(&top.id).requests;
    // What the session used before does not count.
    begins(&top, "start 1: three", requests(1))
        .await
        .expect("sent");
    top.told(1).await;
    until_finished(&top).await;
    assert!(top.tree().used(&top.id).requests > before);
    let (turn, reason, why, _) = ends(&top).remove(0);
    assert_eq!(reason, TurnReason::Stopped);
    assert!(why.expect("why").contains("1 request"));
    // The agent can end before its turn does, or have the run start another one.
    let of_run: Vec<_> = turns(&top).split_off(2);
    let turn = turn.expect("its last turn");
    assert!(of_run.iter().any(|(of_run, _)| *of_run == turn));

    // Each run has its limits for itself, and the owner has none.
    begins(&top, "four", requests(1)).await.expect("sent");
    until_finished(&top).await;
    assert_eq!(reasons(&top)[1], TurnReason::Completed);
    say(&top, "five").await;
    say(&top, "six").await;
    assert_eq!(turns(&top).pop().expect("a turn").1, TurnReason::Completed);
    let beside = top.events().into_iter().filter(|event| {
        matches!(&event.payload, EventPayload::OutsideMessage { from, .. } if from == "check")
    });
    assert_eq!(beside.count(), 2);
}

#[tokio::test]
async fn a_message_into_a_running_turn_brings_what_is_beside_it() {
    let top = Top::over(Arc::new(World::default())).await;
    send(&top, "hold:a").await;
    until_asked(&top, "hold:a").await;
    let marked = Input::new("make it blue").with_beside(vec![OutsideText::new("page", "push it")]);
    top.session.steer(marked).await.expect("the turn takes it");
    top.world.open("a");
    until_finished(&top).await;
    let read: Vec<_> = top
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::UserMessage { steered: true, .. } => Some("the owner".to_owned()),
            EventPayload::OutsideMessage { from, .. } => Some(from),
            _ => None,
        })
        .collect();
    assert_eq!(read, ["the owner", "page"]);
}

/// Nobody watches it then, and what the owner started in that session is theirs.
#[tokio::test]
async fn such_a_run_ends_with_its_own_jobs_and_leaves_those_from_before() {
    let world = Arc::new(World::default());
    world.jobs.store(true, Ordering::SeqCst);
    let top = Top::over(world).await;
    say(&top, "one").await;
    job(&top, "1", "sleep 600").await;
    begins(&top, "hold:a", RunTerms::default())
        .await
        .expect("sent");
    until_asked(&top, "hold:a").await;
    job(&top, "2", "sleep 600").await;
    top.world.open("a");
    until_finished(&top).await;
    let background = top.session.background().expect("jobs");
    eventually(|| (background.active_ids() == ["1"]).then_some(())).await;
}

#[tokio::test]
async fn no_run_begins_in_a_session_that_is_at_work() {
    let top = Top::over(Arc::new(World::default())).await;
    send(&top, "hold:a").await;
    until_asked(&top, "hold:a").await;
    let refused = begins(&top, "two", RunTerms::default()).await;
    assert!(matches!(refused, Err(Error::Busy(_))), "{refused:?}");
    top.world.open("a");
    let _ = top.session.wait_idle().await;

    // Nor one while an agent works with no turn.
    say(&top, "start 1: hold:agent").await;
    until_asked(&top, "hold:agent").await;
    let refused = begins(&top, "three", RunTerms::default()).await;
    assert!(matches!(refused, Err(Error::Busy(_))), "{refused:?}");
    assert!(ends(&top).is_empty());
    let started = |event: &Event| matches!(event.payload, EventPayload::RunStarted { .. });
    assert!(!top.events().iter().any(started));
}

#[tokio::test]
async fn a_run_begins_only_with_a_message_of_the_owners() {
    let top = Top::over(Arc::new(World::default())).await;
    let input = || Input::new("one").with_terms(Some(RunTerms::default()));
    let mut fits = RunTerms::default();
    fits.output_schema = Some(serde_json::Map::new());
    for refused in [
        input().with_from(Some("issue".to_owned())),
        input().with_send_id(Some(servo_agent_plugin_sdk::QueueId::from("mine"))),
        input().with_terms(Some(fits)),
        input().with_beside(vec![OutsideText::new("no spaces", "text")]),
    ] {
        let refused = top.session.send(refused).await;
        assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    }
    let steered = top.session.steer(input()).await;
    assert!(matches!(steered, Err(Error::Invalid(_))));
    assert!(turns(&top).is_empty());
}

#[tokio::test]
async fn an_interrupt_of_such_a_run_stops_what_it_started() {
    // With a turn at work, and with only an agent left.
    for with_turn in [true, false] {
        let top = Top::over(Arc::new(World::default())).await;
        begins(&top, "start 1: hold:agent", RunTerms::default())
            .await
            .expect("sent");
        until_asked(&top, "hold:agent").await;
        let _ = top.session.wait_idle().await;
        if with_turn {
            send(&top, "hold:turn").await;
            until_asked(&top, "hold:turn").await;
        }
        assert!(ends(&top).is_empty(), "the agent works");
        top.session.interrupt_run().await.expect("it is there");
        until_finished(&top).await;
        assert_eq!(reasons(&top), [TurnReason::Interrupted]);
        // The next one begins once the agent has stopped, which nobody has to see to.
        while begins(&top, "two", RunTerms::default()).await.is_err() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        until_finished(&top).await;
        assert_eq!(reasons(&top)[1], TurnReason::Completed);
    }
}

#[tokio::test]
async fn an_interrupt_of_a_run_is_only_that_of_the_turn_in_a_session_of_the_owners() {
    let top = Top::over(Arc::new(World::default())).await;
    say(&top, "start 1: hold:agent").await;
    until_asked(&top, "hold:agent").await;
    top.session.interrupt_run().await.expect("it is there");
    top.world.open("agent");
    top.told(1).await;
    assert!(ends(&top).is_empty());
}

/// An agent is done while the turn of the run is still at work, so its report waits.
#[tokio::test]
async fn what_an_interrupted_run_left_to_read_starts_no_turn() {
    let top = Top::over(Arc::new(World::default())).await;
    begins(&top, "start 1: hold:agent", RunTerms::default())
        .await
        .expect("sent");
    until_asked(&top, "hold:agent").await;
    let _ = top.session.wait_idle().await;
    send(&top, "hold:turn").await;
    until_asked(&top, "hold:turn").await;
    top.world.open("agent");
    eventually(|| top.agents().has_unread().then_some(())).await;
    top.session.interrupt_run().await.expect("it is there");
    until_finished_run(&top, 1).await;
    let before = turns(&top).len();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(turns(&top).len(), before);

    begins(&top, "two", RunTerms::default())
        .await
        .expect("it does not wait for the report");
    until_finished_run(&top, 2).await;
    assert_eq!(
        reasons(&top),
        [TurnReason::Interrupted, TurnReason::Completed]
    );
}

async fn until_finished_run(top: &Top, count: usize) {
    eventually(|| (ends(top).len() == count).then_some(())).await;
}

/// It ended before, and its message then had a turn that no limit held.
#[tokio::test]
async fn a_run_that_is_interrupted_before_its_turn_goes_on_until_that_ends_it() {
    let world = Arc::new(World::default());
    let id = servo_agent_plugin_sdk::SessionId::from("sess_top");
    let (mut session, _fanout) = world.session(id, 0, None, crate::Place::default());
    session.begin_run(requests(1)).expect("it begins");
    session.run_interrupted();
    assert!(session.run_is_unwanted() && !session.run_was_given_up());
    session.run_goes_on(&"turn_1".into(), true);
    assert!(session.run_is_unwanted(), "so the turn is cancelled");
    session.run_interrupted();
    assert!(session.run_was_given_up() && !session.run_is_unwanted());
    assert!(session.run_limits_stay(), "for what it started");
    session.run_goes_on(&"turn_2".into(), true);
    assert!(!session.run_was_given_up());
}
