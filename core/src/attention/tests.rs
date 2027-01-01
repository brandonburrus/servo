use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use servo_agent_plugin_sdk::{
    AgentSent, AgentState, ApprovalPolicy, ApprovalReport, AttentionKind, BackgroundProcesses,
    BackgroundWake, ChildSpec, Delivery, EndReason, Event, EventPayload, Input, OwnerNeed, QueueId,
    ReportedAgent, SpendLimits, Standing, StatusContribution, StopKind, StoppedBy,
    TransientPayload, TurnReason, WatchFrom,
};

use super::{Attention, Busy, Ended, Moment, Watch, duration};
use crate::agents::tests::{Top, World, eventually, in_state};
use crate::agents::{AgentTable, Report};
use crate::session::OwnerRequests;
use crate::{Emitter, EventSink};

/// Every line that was said to an owner.
#[derive(Clone, Default)]
pub(crate) struct Heard(Arc<Mutex<Vec<String>>>);

impl Heard {
    /// Hear what `owner` is told.
    pub(crate) fn by(owner: &Arc<OwnerRequests>) -> Self {
        let heard = Self::default();
        let attention = Attention::default();
        attention.speak_through(Emitter::new(Arc::new(heard.clone())), owner);
        owner.tell_through(attention);
        heard
    }

    pub(crate) fn lines(&self) -> Vec<String> {
        self.0.lock().expect("heard").clone()
    }
}

impl EventSink for Heard {
    fn write(&self, event: Event) -> std::io::Result<()> {
        if let EventPayload::Transient(TransientPayload::Attention { line, .. }) = event.payload {
            self.0.lock().expect("heard").push(line);
        }
        Ok(())
    }
}

/// Longer than a session takes to notice that its work is over.
const A_WHILE: Duration = Duration::from_millis(400);

/// A session a person sits at.
async fn attended() -> Top {
    let world = Arc::new(World::default());
    world.attended.store(true, Ordering::SeqCst);
    Top::over(world).await
}

fn finished(line: &str, work_ms: u64, agents: usize) -> TransientPayload {
    TransientPayload::Attention {
        kind: AttentionKind::Finished,
        line: line.to_owned(),
        work_ms: Some(work_ms),
        agents: Some(agents),
    }
}

impl Top {
    async fn send(&self, text: &str) {
        self.session.send(Input::new(text)).await.expect("sent");
    }

    /// Start an agent as a person at the surface does.
    async fn have_an_agent(&self, task: &str) {
        let started = self.session.start_child(ChildSpec::new(task)).await;
        started.expect("started");
    }

    /// Stop an agent as a person at the surface does.
    async fn stop(&self, id: &str) {
        let agent = self.session.agent(id).await.expect("found");
        agent.expect("an agent").stop().await.expect("stopped");
    }

    /// Send a message that a plugin takes until the test opens `late` to refuse.
    async fn be_refused_slowly(&self) {
        // A plugin has a few seconds, which a paused clock runs through at once.
        tokio::time::resume();
        // Answered once the message is refused.
        let session = Arc::clone(&self.session);
        tokio::spawn(async move { session.send(Input::new("refuse:late")).await });
        self.until_it_is_being_refused().await;
    }

    async fn until_it_is_being_refused(&self) {
        let late = || self.world.was_asked().iter().any(|asked| asked == "late");
        eventually(|| late().then_some(())).await;
    }

    async fn steer(&self, text: &str) {
        let delivered = self.session.steer(Input::new(text)).await.expect("sent");
        assert!(matches!(delivered, Delivery::Steered(_)), "{delivered:?}");
    }

    async fn take_back(&self, text: &str) {
        let watched = self.session.watch(WatchFrom::Newest(1)).await;
        let queue = watched.expect("watched").moment.queue;
        let waits = queue.iter().find(|waits| waits.text == text);
        let id = &waits.expect("it waits").id;
        self.session.take_queued(id).await.expect("taken back");
    }

    /// Tell an agent something as a person at the surface does.
    async fn say(&self, id: &str, message: &str) -> servo_agent_plugin_sdk::Result<AgentSent> {
        let agent = self.session.agent(id).await.expect("found");
        agent.expect("an agent").send(message).await
    }

    /// Everything the owner was told, once there has been time for more to follow.
    async fn told_the_owner(&self) -> Vec<TransientPayload> {
        // A session that has never had a turn has no outcome to give.
        let _ = self.session.wait_idle().await;
        tokio::time::sleep(A_WHILE).await;
        let wanted = self.world.wanted.lock().expect("wanted").clone();
        wanted
            .into_iter()
            .map(|(from, payload)| {
                assert_eq!(from, self.id, "only the user's own session says anything");
                payload
            })
            .collect()
    }
}

#[tokio::test(start_paused = true)]
async fn work_that_is_over_is_announced_once_with_how_long_it_took() {
    let top = attended().await;
    top.send("hold:a").await;
    tokio::time::advance(Duration::from_secs(252)).await;
    top.world.open("a");
    let told = top.told_the_owner().await;
    assert_eq!(told, [finished("Finished in 4m 12s", 252_000, 0)]);
}

fn stopped() -> TransientPayload {
    TransientPayload::Attention {
        kind: AttentionKind::Error,
        line: "Stopped: error".to_owned(),
        work_ms: None,
        agents: None,
    }
}

/// The owner learns that it went wrong, and not also that it is finished.
#[tokio::test(start_paused = true)]
async fn a_turn_that_fails_is_an_error_and_not_finished_as_well() {
    let top = attended().await;
    top.send("fail").await;
    assert_eq!(top.told_the_owner().await, [stopped()]);
}

#[tokio::test(start_paused = true)]
async fn a_turn_a_limit_stops_is_an_error() {
    let top = attended().await;
    top.limit(Some(1));
    top.send("one").await;
    top.session.wait_idle().await.expect("idle");
    top.send("two").await;
    let told = top.told_the_owner().await;
    assert_eq!(told, [finished("Finished in 0s", 0, 0), stopped()]);
}

#[test]
fn what_stopped_a_turn_decides_whether_it_is_an_error() {
    let stopped = |kind: Option<&str>| {
        let mut by = StoppedBy::new("plugin".to_owned(), "why".to_owned());
        by.kind = kind.map(StopKind::new);
        Ended::of(TurnReason::Stopped, Some(&by))
    };
    assert_eq!(stopped(Some(StopKind::LIMIT)), Ended::WithError);
    assert_eq!(stopped(Some(StopKind::HOOK_FAULT)), Ended::WithError);
    assert_eq!(stopped(Some("enough")), Ended::Well);
    assert_eq!(stopped(None), Ended::Well);
    assert_eq!(Ended::of(TurnReason::Completed, None), Ended::Well);
    assert_eq!(Ended::of(TurnReason::Error, None), Ended::WithError);
    assert_eq!(Ended::of(TurnReason::Interrupted, None), Ended::ByOwner);
}

/// A plugin that ends a turn on purpose ends it well.
#[tokio::test(start_paused = true)]
async fn a_turn_a_plugin_ends_on_purpose_is_finished() {
    let top = attended().await;
    top.world.shut.store(true, Ordering::SeqCst);
    top.send("anything").await;
    let told = top.told_the_owner().await;
    assert_eq!(told, [finished("Finished in 0s", 0, 0)]);
}

#[tokio::test(start_paused = true)]
async fn work_that_goes_well_after_an_error_is_finished() {
    let top = attended().await;
    top.send("fail").await;
    top.session.wait_idle().await.expect("idle");
    top.send("again").await;
    let told = top.told_the_owner().await;
    assert_eq!(told, [stopped(), finished("Finished in 0s", 0, 0)]);
}

#[tokio::test(start_paused = true)]
async fn a_turn_the_owner_interrupts_is_not_announced() {
    let top = attended().await;
    top.send("hold:a").await;
    eventually(|| (top.world.counts.lock().expect("counts").0 == 1).then_some(())).await;
    top.session.interrupt().await.expect("interrupted");
    assert_eq!(top.told_the_owner().await, []);
}

/// The session ends with a turn that panics, so nothing else would tell the owner.
#[tokio::test(start_paused = true)]
async fn a_turn_that_panics_is_an_error() {
    let top = attended().await;
    top.send("panic").await;
    top.session.wait_idle().await.expect_err("it ended");
    let wanted = top.world.wanted.lock().expect("wanted").clone();
    assert_eq!(wanted, [(top.id.clone(), stopped())]);
}

/// A message sent while a turn runs is part of the same work, which counts from it.
#[tokio::test(start_paused = true)]
async fn the_owners_last_message_starts_the_clock() {
    let top = attended().await;
    top.send("hold:a").await;
    tokio::time::advance(Duration::from_secs(100)).await;
    top.send("hold:b").await;
    top.world.open("a");
    tokio::time::advance(Duration::from_secs(65)).await;
    top.world.open("b");
    let told = top.told_the_owner().await;
    assert_eq!(told, [finished("Finished in 1m 05s", 65_000, 0)]);
}

#[test]
fn a_length_of_time_reads_in_its_largest_units() {
    for (ms, said) in [
        (999, "0s"),
        (59_999, "59s"),
        (60_000, "1m 00s"),
        (252_000, "4m 12s"),
        (3_599_999, "59m 59s"),
        (3_840_000, "1h 04m"),
        (90_000_000, "25h 00m"),
    ] {
        assert_eq!(duration(ms), said);
    }
}

/// Nobody hears a run without an owner, so its events stay what they were.
#[tokio::test(start_paused = true)]
async fn a_session_with_nobody_at_it_says_nothing() {
    let top = Top::over(Arc::new(World::default())).await;
    top.send("one").await;
    top.session.wait_idle().await.expect("idle");
    top.send("fail").await;
    assert_eq!(top.told_the_owner().await, []);
}

/// Neither the turn that started the agents nor the end of one is the end of the work.
#[tokio::test(start_paused = true)]
async fn work_with_agents_is_over_once_the_last_result_has_been_read() {
    let top = attended().await;
    top.send("start 1: hold:a").await;
    top.start("hold:b").await;
    assert_eq!(top.told_the_owner().await, [], "both still work");
    assert!(!top.session.standing().finished);
    top.world.open("a");
    top.told(1).await;
    assert_eq!(top.told_the_owner().await, [], "one still works");
    top.world.open("b");
    top.told(2).await;
    let told = top.told_the_owner().await;
    assert!(
        matches!(
            &told[..],
            [TransientPayload::Attention {
                kind: AttentionKind::Finished,
                agents: Some(2),
                ..
            }]
        ),
        "{told:?}"
    );
    assert!(top.session.standing().finished);
}

/// An agent that fails is told to the session that started it, which goes on from there.
#[tokio::test(start_paused = true)]
async fn an_agent_that_fails_is_no_error_of_the_session() {
    let top = attended().await;
    top.send("start 1: fail").await;
    top.told(1).await;
    let told = top.told_the_owner().await;
    assert!(
        matches!(
            &told[..],
            [TransientPayload::Attention {
                kind: AttentionKind::Finished,
                ..
            }]
        ),
        "{told:?}"
    );
}

/// Agents that ended before the owner's last message were part of what came before.
#[tokio::test]
async fn only_agents_of_this_work_are_counted() {
    let top = attended().await;
    top.send("start 1: one").await;
    top.told(1).await;
    top.told_the_owner().await;
    top.send("more").await;
    let agents: Vec<Option<usize>> = top
        .told_the_owner()
        .await
        .into_iter()
        .map(|payload| match payload {
            TransientPayload::Attention { agents, .. } => agents,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(agents, [Some(1), Some(0)]);
}

/// Nothing says when an agent ended that the last process took with it, but it did.
#[tokio::test]
async fn an_agent_a_crash_ended_is_not_part_of_later_work() {
    let before = attended().await;
    before.start("hold:never").await;
    eventually(|| (before.world.was_asked().len() == 1).then_some(())).await;
    before.world.crash();
    let after = Top::over(Arc::clone(&before.world)).await;
    assert_eq!(after.session.agents().await.expect("listed").len(), 1);
    after.send("more").await;
    let told = after.told_the_owner().await;
    assert!(
        matches!(
            &told[..],
            [TransientPayload::Attention {
                agents: Some(0),
                ..
            }]
        ),
        "{told:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn work_the_owner_ends_by_stopping_its_last_agent_is_not_announced() {
    let top = attended().await;
    top.send("start 1: hold:a").await;
    top.session.wait_idle().await.expect("idle");
    top.stop("1").await;
    assert_eq!(top.told_the_owner().await, []);
    assert!(top.session.standing().finished);
}

#[tokio::test(start_paused = true)]
async fn work_that_goes_on_after_the_owner_stopped_an_agent_is_announced() {
    let top = attended().await;
    top.send("start 2: hold:a").await;
    top.session.wait_idle().await.expect("idle");
    top.stop("1").await;
    // On the wall clock, which stamps the two endings.
    std::thread::sleep(Duration::from_millis(5));
    top.world.open("a");
    top.told(2).await;
    assert_eq!(top.told_the_owner().await.len(), 1);
}

/// The answers of agents that finish later start a turn, which goes well.
#[tokio::test(start_paused = true)]
async fn work_that_goes_on_after_an_interrupt_is_announced() {
    let top = attended().await;
    top.start("hold:b").await;
    top.send("hold:a").await;
    eventually(|| (top.world.counts.lock().expect("counts").0 == 2).then_some(())).await;
    top.session.interrupt().await.expect("interrupted");
    assert_eq!(top.told_the_owner().await, []);
    top.world.open("b");
    top.told(1).await;
    assert_eq!(top.told_the_owner().await.len(), 1);
}

/// What each line said, with how many agents it counted.
fn lines(told: Vec<TransientPayload>) -> Vec<(String, usize)> {
    told.into_iter()
        .map(|payload| match payload {
            TransientPayload::Attention { line, agents, .. } => (line, agents.unwrap_or_default()),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// How long the work took that the owner was told of once, and how many agents ended.
fn took(told: &[TransientPayload]) -> (Duration, usize) {
    match told {
        [
            TransientPayload::Attention {
                kind: AttentionKind::Finished,
                work_ms: Some(ms),
                agents: Some(agents),
                ..
            },
        ] => (Duration::from_millis(*ms), *agents),
        other => panic!("{other:?}"),
    }
}

async fn pass(seconds: u64) {
    // What was just asked for gets under way first.
    tokio::time::sleep(Duration::from_millis(1)).await;
    // Agents are stamped by the clock on the wall, which no test can pause or advance.
    std::thread::sleep(Duration::from_millis(2));
    tokio::time::advance(Duration::from_secs(seconds)).await;
}

/// The owner need not go through the session to have an agent work for them.
#[tokio::test(start_paused = true)]
async fn an_agent_the_owner_starts_starts_the_clock() {
    let top = attended().await;
    top.session
        .start_child(ChildSpec::new("hold:a"))
        .await
        .expect("started");
    pass(65).await;
    top.world.open("a");
    top.told(1).await;
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 1m 05s".to_owned(), 1)]);
}

#[tokio::test(start_paused = true)]
async fn an_agent_the_owner_continues_starts_the_clock() {
    let top = attended().await;
    top.send("start 1: one").await;
    top.told(1).await;
    assert_eq!(top.told_the_owner().await.len(), 1);
    pass(100).await;
    top.say("1", "hold:a").await.expect("sent");
    pass(65).await;
    top.world.open("a");
    top.told(2).await;
    let told = lines(top.told_the_owner().await);
    assert_eq!(told[1..], [("Finished in 1m 05s".to_owned(), 1)]);
}

/// Whether the agent reads it in the turn it is in or has yet to start.
#[tokio::test(start_paused = true)]
async fn a_message_the_owner_sends_a_live_agent_starts_the_clock() {
    for waiting in [false, true] {
        let top = attended().await;
        if waiting {
            top.tree().set_slots(1);
            top.start("hold:first").await;
        }
        top.send("start 1: hold:a").await;
        pass(100).await;
        let id = if waiting { "2" } else { "1" };
        top.say(id, "hold:b").await.expect("sent");
        pass(65).await;
        for gate in ["first", "a", "b"] {
            top.world.open(gate);
        }
        let agents = if waiting { 2 } else { 1 };
        top.told(agents).await;
        let told = lines(top.told_the_owner().await);
        assert_eq!(told, [("Finished in 1m 05s".to_owned(), agents)]);
    }
}

/// What the model does with its agents is part of the work it was given.
#[tokio::test(start_paused = true)]
async fn what_the_model_tells_an_agent_leaves_the_clock_alone() {
    let top = attended().await;
    top.send("start 1: hold:a").await;
    pass(100).await;
    top.start("hold:c").await;
    let agent = top.model.agent("1").await.expect("found");
    agent.expect("one").send("hold:b").await.expect("sent");
    pass(65).await;
    for gate in ["a", "b", "c"] {
        top.world.open(gate);
    }
    top.told(2).await;
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 2m 45s".to_owned(), 2)]);
}

/// So is a session that a command starts for its own use and asks something.
#[tokio::test(start_paused = true)]
async fn what_a_command_asks_a_session_below_leaves_the_clock_alone() {
    let top = attended().await;
    top.send("hold:a").await;
    pass(100).await;
    let below = top.model.spawn(ChildSpec::new("one")).await;
    below.expect("answered");
    pass(65).await;
    top.world.open("a");
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 2m 45s".to_owned(), 0)]);
}

/// An agent that was not started, and one that was not told, got no work.
#[tokio::test(start_paused = true)]
async fn work_an_agent_did_not_get_leaves_the_clock_alone() {
    let top = attended().await;
    let spec = ChildSpec::new("one").with_limits(SpendLimits::default().with_requests(Some(1)));
    top.model.start_child(spec).await.expect("started");
    top.told(1).await;
    top.told_the_owner().await;
    pass(1).await;
    top.send("hold:a").await;
    pass(100).await;
    top.say("1", "two").await.expect_err("its limit holds");
    let nothing = top.session.start_child(ChildSpec::new(" ")).await;
    nothing.err().expect("no task");
    pass(65).await;
    top.world.open("a");
    let told = lines(top.told_the_owner().await);
    assert_eq!(told[1..], [("Finished in 2m 45s".to_owned(), 0)]);
}

/// A message that was never read asked for nothing, wherever it waited.
#[tokio::test(start_paused = true)]
async fn a_message_the_owner_takes_back_leaves_the_clock_alone() {
    for steered in [false, true] {
        let top = attended().await;
        top.send("hold:a").await;
        pass(290).await;
        if steered {
            top.steer("two").await;
        } else {
            top.send("two").await;
        }
        top.take_back("two").await;
        pass(10).await;
        top.world.open("a");
        let told = lines(top.told_the_owner().await);
        assert_eq!(told, [("Finished in 5m 00s".to_owned(), 0)]);
    }
}

#[tokio::test(start_paused = true)]
async fn the_clock_starts_at_the_last_message_that_was_not_taken_back() {
    let top = attended().await;
    top.send("hold:a").await;
    pass(100).await;
    top.send("two").await;
    pass(30).await;
    top.send("three").await;
    top.take_back("three").await;
    pass(35).await;
    top.world.open("a");
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 1m 05s".to_owned(), 0)]);
}

/// What they asked for last is the agent, although the message is read after it started.
#[tokio::test(start_paused = true)]
async fn a_message_sent_before_the_owner_started_an_agent_leaves_the_clock_there() {
    let top = attended().await;
    top.send("hold:a").await;
    pass(100).await;
    top.send("two").await;
    pass(30).await;
    top.have_an_agent("hold:b").await;
    top.world.open("a");
    pass(35).await;
    top.world.open("b");
    top.told(1).await;
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 35s".to_owned(), 1)]);
}

/// The model reads it a while after the owner has gone back to waiting.
#[tokio::test(start_paused = true)]
async fn a_steered_message_counts_from_when_it_was_sent() {
    let top = attended().await;
    top.send("hold:a").await;
    pass(100).await;
    top.steer("hold:b").await;
    pass(30).await;
    top.world.open("a");
    pass(35).await;
    top.world.open("b");
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 1m 05s".to_owned(), 0)]);
}

/// The owner started that agent and ended it, and a message that a plugin refuses is not
/// more of the same.
#[tokio::test(start_paused = true)]
async fn a_refused_message_leaves_behind_what_the_owner_stopped() {
    let top = attended().await;
    top.have_an_agent("hold:a").await;
    pass(5).await;
    top.stop("1").await;
    pass(3_600).await;
    top.send("refuse").await;
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 0s".to_owned(), 0)]);
}

/// The session has not noticed yet that nothing is left to wait for.
#[tokio::test(start_paused = true)]
async fn a_message_refused_just_after_the_owner_stopped_the_work_does_not_finish_it() {
    let top = attended().await;
    top.send("start 1: hold:a").await;
    pass(3_600).await;
    top.stop("1").await;
    // On the wall clock, which stamps the two endings.
    std::thread::sleep(Duration::from_millis(5));
    top.send("refuse").await;
    assert_eq!(top.told_the_owner().await, []);
}

#[tokio::test(start_paused = true)]
async fn a_message_refused_after_an_interrupt_does_not_finish_the_work() {
    let top = attended().await;
    top.send("hold:a").await;
    pass(3_600).await;
    top.send("refuse").await;
    top.session.interrupt().await.expect("interrupted");
    assert_eq!(top.told_the_owner().await, []);
}

#[tokio::test(start_paused = true)]
async fn a_message_being_refused_as_the_owner_stops_the_work_does_not_finish_it() {
    let top = attended().await;
    top.have_an_agent("hold:a").await;
    pass(3_600).await;
    top.be_refused_slowly().await;
    top.stop("1").await;
    std::thread::sleep(Duration::from_millis(5));
    top.world.open("late");
    assert_eq!(top.told_the_owner().await, []);
}

/// The turn before it went well, but the owner is there and has ended this one.
#[tokio::test]
async fn an_interrupt_while_a_message_is_being_refused_is_not_announced() {
    let top = attended().await;
    top.send("hold:a").await;
    top.send("refuse:late").await;
    top.world.open("a");
    top.until_it_is_being_refused().await;
    top.session.interrupt().await.expect("interrupted");
    assert_eq!(top.told_the_owner().await, []);
}

/// It asked for nothing, so the work goes on as if it had not been sent.
#[tokio::test(start_paused = true)]
async fn a_message_refused_while_work_goes_on_leaves_the_clock_alone() {
    let top = attended().await;
    top.send("hold:a").await;
    pass(100).await;
    top.send("refuse").await;
    pass(65).await;
    top.world.open("a");
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 2m 45s".to_owned(), 0)], "a turn");

    let top = attended().await;
    top.have_an_agent("hold:a").await;
    pass(100).await;
    top.send("refuse").await;
    pass(65).await;
    top.world.open("a");
    top.told(1).await;
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 2m 45s".to_owned(), 1)], "an agent");

    let top = attended().await;
    top.have_an_agent("hold:a").await;
    pass(165).await;
    top.be_refused_slowly().await;
    top.send("refuse").await;
    top.world.open("a");
    let agent = top.session.agent("1").await.expect("found");
    in_state(&agent.expect("an agent"), AgentState::Finished).await;
    top.world.open("late");
    top.told(1).await;
    let (time, agents) = took(&top.told_the_owner().await);
    assert!(time >= Duration::from_secs(165), "a result: {time:?}");
    assert_eq!(agents, 1);
}

/// The work an attention has in hand, as when it counts from and whether it is over.
fn in_hand(attention: &Attention) -> (Moment, bool) {
    let work = attention.work().expect("work");
    (work.since, work.over.is_some())
}

/// It can have waited behind a command, with no work in hand.
#[tokio::test(start_paused = true)]
async fn a_message_that_waited_for_its_turn_counts_from_when_it_was_sent() {
    let attention = Attention::default();
    let sent = Moment::now();
    pass(60).await;
    attention.turn_starts(Some(sent), &AgentTable::default());
    attention.owner_spoke(sent);
    attention.turn_over(Ended::Well, None);
    assert_eq!(in_hand(&attention), (sent, true));
}

/// An agent can answer, and the session read it, before the owner's words to the agent
/// are taken in.
#[tokio::test(start_paused = true)]
async fn words_taken_in_late_leave_how_the_work_ended() {
    let attention = Attention::default();
    attention.turn_starts(None, &AgentTable::default());
    pass(10).await;
    let said = Moment::now();
    pass(10).await;
    attention.turn_over(Ended::Well, None);
    attention.owner_spoke(said);
    assert_eq!(in_hand(&attention), (said, true));
    pass(10).await;
    let more = Moment::now();
    attention.owner_spoke(more);
    assert_eq!(in_hand(&attention), (more, false), "that is not done yet");
}

/// The owner can start an agent while the session finds that the work before is over.
#[tokio::test(start_paused = true)]
async fn work_the_owner_gives_meanwhile_is_not_taken_for_over() {
    let attention = Attention::default();
    attention.turn_starts(None, &AgentTable::default());
    let judged = attention.work().expect("work");
    pass(10).await;
    let more = Moment::now();
    attention.owner_spoke(more);
    assert!(!attention.take(judged));
    let left = attention.work().expect("the new work");
    assert_eq!(left.since, more);
    assert!(attention.take(left));
    assert!(attention.work().is_none());
}

/// Runs until the test makes the file `go` in the session's directory, and at most a few
/// seconds, so a test that fails leaves nothing behind.
fn until_told(top: &Top) -> String {
    let go = top.world.cwd().join("go");
    format!(
        "i=0; while [ ! -e '{}' ] && [ $i -lt 500 ]; do sleep 0.01; i=$((i+1)); done",
        go.display()
    )
}

fn tell(top: &Top) {
    std::fs::write(top.world.cwd().join("go"), "").expect("written");
}

/// A session a person sits at, with jobs, and one that runs until it is told to end.
async fn with_a_job() -> (Top, Arc<dyn BackgroundProcesses>) {
    let world = Arc::new(World::default());
    world.attended.store(true, Ordering::SeqCst);
    world.jobs.store(true, Ordering::SeqCst);
    let top = Top::over(world).await;
    let background = top.session.background().expect("jobs");
    let argv = ["/bin/sh".to_owned(), "-c".to_owned(), until_told(&top)];
    let started = background.start("1", &argv, &top.world.cwd()).await;
    started.expect("a job");
    (top, background)
}

fn standing(finished: bool, empty: bool, used: bool) -> Standing {
    Standing::default()
        .with_finished(finished)
        .with_empty(empty)
        .with_used(used)
}

#[tokio::test]
async fn a_message_that_waits_behind_a_command_counts_from_when_it_was_sent() {
    let top = attended().await;
    let command = until_told(&top);
    top.session.run_shell(&command).await.expect("started");
    top.send("one").await;
    tokio::time::pause();
    pass(65).await;
    tell_and_wait(&top, 1).await;
    let (time, _) = took(&top.told_the_owner().await);
    assert!(time >= Duration::from_secs(65), "{time:?}");
}

/// Nothing read it, so the owner waited for the command alone, and that is not announced.
#[tokio::test]
async fn a_refused_message_that_waited_behind_a_command_does_not_count_the_wait() {
    let top = attended().await;
    let command = until_told(&top);
    top.session.run_shell(&command).await.expect("started");
    top.send("refuse").await;
    tokio::time::pause();
    pass(3_600).await;
    tokio::time::resume();
    tell(&top);
    let (time, agents) = took(&top.told_the_owner().await);
    assert!(time < Duration::from_secs(60), "{time:?}");
    assert_eq!(agents, 0);
}

#[tokio::test]
async fn a_refused_message_that_waited_does_not_count_an_agent_the_owner_stopped_meanwhile() {
    let top = attended().await;
    let command = until_told(&top);
    top.session.run_shell(&command).await.expect("started");
    top.have_an_agent("hold:a").await;
    top.send("refuse").await;
    top.stop("1").await;
    tokio::time::pause();
    pass(3_600).await;
    tokio::time::resume();
    tell(&top);
    let (time, agents) = took(&top.told_the_owner().await);
    assert!(time < Duration::from_secs(60), "{time:?}");
    assert_eq!(agents, 0);
}

/// Have what runs [`until_told`] end, and wait until the model is asked for the `nth` time.
async fn tell_and_wait(top: &Top, nth: usize) {
    // It runs on the clock on the wall.
    tokio::time::resume();
    tell(top);
    eventually(|| (top.world.was_asked().len() == nth).then_some(())).await;
}

/// The wake was armed before, and an agent the owner starts cannot arm one here.
#[tokio::test]
async fn a_wake_after_the_owner_stopped_their_agent_is_work_of_its_own() {
    let (top, background) = with_a_job().await;
    let wake = BackgroundWake::Job("1".to_owned());
    background.wake(wake).await.expect("armed");
    tokio::time::pause();
    top.have_an_agent("hold:a").await;
    pass(5).await;
    // The job is `1`.
    top.stop("2").await;
    pass(3_600).await;
    tell_and_wait(&top, 2).await;
    let (time, agents) = took(&top.told_the_owner().await);
    assert!(time < Duration::from_secs(60), "{time:?}");
    assert_eq!(agents, 0);
}

/// The message is what that wake is for, and the agent that was stopped is no part of it.
#[tokio::test]
async fn a_wake_after_the_owner_stopped_their_agent_counts_from_the_message_before() {
    let (top, background) = with_a_job().await;
    let wake = BackgroundWake::Job("1".to_owned());
    background.wake(wake).await.expect("armed");
    top.send("one").await;
    top.session.wait_idle().await.expect("idle");
    tokio::time::pause();
    pass(100).await;
    top.have_an_agent("hold:a").await;
    pass(5).await;
    top.stop("2").await;
    pass(60).await;
    tell_and_wait(&top, 3).await;
    let (time, _) = took(&top.told_the_owner().await);
    assert!(time >= Duration::from_secs(165), "{time:?}");
}

/// That agent was not stopped, and a turn has read what it found.
#[tokio::test]
async fn a_wake_after_the_answer_of_the_owners_agent_counts_from_its_start() {
    let (top, background) = with_a_job().await;
    let wake = BackgroundWake::Job("1".to_owned());
    background.wake(wake).await.expect("armed");
    top.send("one").await;
    top.session.wait_idle().await.expect("idle");
    tokio::time::pause();
    pass(3_600).await;
    top.have_an_agent("hold:a").await;
    pass(100).await;
    top.world.open("a");
    top.told(1).await;
    pass(65).await;
    // The message, the agent, its answer, and the wake.
    tell_and_wait(&top, 4).await;
    let (time, agents) = took(&top.told_the_owner().await);
    let since_the_agent = Duration::from_secs(165)..Duration::from_secs(600);
    assert!(since_the_agent.contains(&time), "{time:?}");
    assert_eq!(agents, 1);
}

/// Neither can a turn that a plugin did not let begin.
#[tokio::test]
async fn a_wake_after_a_refused_message_is_work_of_its_own() {
    let (top, background) = with_a_job().await;
    let wake = BackgroundWake::Job("1".to_owned());
    background.wake(wake).await.expect("armed");
    tokio::time::pause();
    top.send("refuse").await;
    pass(3_600).await;
    tell_and_wait(&top, 1).await;
    let (time, _) = took(&top.told_the_owner().await);
    assert!(time < Duration::from_secs(60), "{time:?}");
}

#[tokio::test]
async fn a_message_refused_while_a_wake_is_armed_leaves_the_clock_alone() {
    let (top, background) = with_a_job().await;
    top.send("hold:a").await;
    let wake = BackgroundWake::Job("1".to_owned());
    background.wake(wake).await.expect("armed");
    // For the turn that armed it, and for its own.
    top.world.open("a");
    top.world.open("a");
    top.session.wait_idle().await.expect("idle");
    tokio::time::pause();
    pass(100).await;
    top.send("refuse").await;
    pass(65).await;
    tell_and_wait(&top, 2).await;
    let (time, _) = took(&top.told_the_owner().await);
    assert!(time >= Duration::from_secs(165), "{time:?}");
}

#[tokio::test]
async fn an_armed_wake_keeps_the_work_going_until_its_turn_is_over() {
    let (top, background) = with_a_job().await;
    let wake = BackgroundWake::Job("1".to_owned());
    background.wake(wake).await.expect("armed");
    top.send("one").await;
    assert_eq!(top.told_the_owner().await, []);
    assert_eq!(top.session.standing(), standing(false, false, true));
    tell(&top);
    eventually(|| (top.world.was_asked().len() == 2).then_some(())).await;
    assert_eq!(top.told_the_owner().await.len(), 1);
    assert_eq!(top.session.standing(), standing(true, true, true));
}

/// A server that runs as a job never ends, and must not keep the work from being over.
#[tokio::test]
async fn a_job_alone_leaves_work_finished_and_the_session_not_empty() {
    let (top, background) = with_a_job().await;
    top.send("one").await;
    assert_eq!(top.told_the_owner().await.len(), 1);
    assert_eq!(top.session.standing(), standing(true, false, true));
    tell(&top);
    background
        .wait("1", Some(Duration::from_secs(10)))
        .await
        .expect("ended");
    assert_eq!(top.session.standing(), standing(true, true, true));
}

#[tokio::test]
async fn a_command_the_owner_runs_is_not_announced() {
    let top = attended().await;
    assert_eq!(top.session.standing(), standing(true, true, false));
    top.session
        .run_shell(&until_told(&top))
        .await
        .expect("started");
    assert_eq!(top.session.standing(), standing(true, false, true));
    tell(&top);
    eventually(|| top.session.standing().empty.then_some(())).await;
    assert_eq!(top.told_the_owner().await, []);
}

/// It waited behind the command, so it is not over when the command is.
#[tokio::test]
async fn a_message_sent_while_a_command_runs_is_work() {
    let top = attended().await;
    top.session
        .run_shell(&until_told(&top))
        .await
        .expect("started");
    top.send("one").await;
    assert_eq!(top.session.standing(), standing(false, false, true));
    tell(&top);
    eventually(|| (top.world.was_asked().len() == 1).then_some(())).await;
    assert_eq!(top.told_the_owner().await.len(), 1);
}

/// It can be all the owner does in a session, and the next process has only the log to
/// tell.
#[tokio::test]
async fn a_session_whose_owner_started_an_agent_is_used() {
    let before = attended().await;
    assert_eq!(before.session.standing(), standing(true, true, false));
    let spec = ChildSpec::new("one");
    before.session.start_child(spec).await.expect("started");
    assert_eq!(before.session.standing(), standing(false, false, true));
    before.told(1).await;
    before.told_the_owner().await;
    before.world.crash();
    let after = Top::over(Arc::clone(&before.world)).await;
    assert_eq!(after.session.standing(), standing(true, true, true));
}

/// A session that a crash ended while a message `text` waited, opened again.
async fn with_an_unsent(text: &str) -> (Top, QueueId) {
    let before = attended().await;
    before.send("hold:never").await;
    before.send(text).await;
    before.world.crash();
    let after = Top::over(Arc::clone(&before.world)).await;
    let watched = after.session.watch(WatchFrom::Newest(1)).await;
    let unsent = watched.expect("watched").moment.unsent;
    (after, unsent[0].id.clone())
}

/// It is all that is left to do, and nobody has asked for it again.
#[tokio::test(start_paused = true)]
async fn an_unsent_message_is_work_only_from_when_it_is_sent() {
    let (top, unsent) = with_an_unsent("two").await;
    assert_eq!(top.session.standing(), standing(true, true, true));
    pass(3_600).await;
    assert_eq!(top.told_the_owner().await, []);
    top.session.send_unsent(&unsent).await.expect("sent");
    let told = lines(top.told_the_owner().await);
    assert_eq!(told, [("Finished in 0s".to_owned(), 0)]);
}

#[tokio::test]
async fn an_unsent_message_sent_behind_a_command_counts_from_when_it_is_sent() {
    let (top, unsent) = with_an_unsent("two").await;
    let asked = top.world.was_asked().len();
    let command = until_told(&top);
    top.session.run_shell(&command).await.expect("started");
    top.session.send_unsent(&unsent).await.expect("sent");
    tokio::time::pause();
    pass(65).await;
    tell_and_wait(&top, asked + 1).await;
    let (time, _) = took(&top.told_the_owner().await);
    assert!(time >= Duration::from_secs(65), "{time:?}");
}

/// An answer that ends no turn yet is one the session still has to read.
#[test]
fn an_answer_nobody_has_read_keeps_a_session_from_being_finished() {
    let watch = Watch::default();
    let report = |wakes| Report {
        is_look: false,
        agent: ReportedAgent::new("1".to_owned(), None, None),
        facts: Vec::new(),
        words: String::new(),
        wakes,
    };
    // What the owner stopped is read with the next message and waits for nothing.
    drop(watch.agents.mail().post(report(false)));
    assert!(watch.standing(Busy::default).finished);
    drop(watch.agents.mail().post(report(true)));
    assert!(!watch.standing(Busy::default).finished);
    watch.agents.mail().take().expect("read");
    assert!(watch.standing(Busy::default).finished);
}

fn needs(line: &str) -> TransientPayload {
    TransientPayload::Attention {
        kind: AttentionKind::NeedsYou,
        line: line.to_owned(),
        work_ms: None,
        agents: None,
    }
}

fn asking(asks: bool) -> Arc<OwnerRequests> {
    let report = ApprovalReport::new(ApprovalPolicy::Never).with_asks(asks);
    Arc::new(OwnerRequests::new(report))
}

#[test]
fn a_question_is_announced_once_by_its_id() {
    let owner = asking(true);
    let heard = Heard::by(&owner);
    owner.waits(&"q_1", OwnerNeed::Question);
    owner.waits(&"q_1", OwnerNeed::Question);
    owner.waits(&"perm_1", OwnerNeed::Permission);
    assert_eq!(
        heard.lines(),
        ["Needs you: question", "Needs you: permission"]
    );
}

#[test]
fn a_question_nobody_can_be_asked_is_not_announced() {
    let owner = asking(false);
    let heard = Heard::by(&owner);
    owner.waits(&"q_1", OwnerNeed::Question);
    assert_eq!(heard.lines(), [""; 0]);
}

/// The owner looks at the session they opened, whichever of them asks.
#[tokio::test(start_paused = true)]
async fn a_question_from_an_agent_is_announced_on_the_owners_session() {
    let top = attended().await;
    top.start("hold:a").await;
    let owners = eventually(|| {
        let owners = top.world.owners.lock().expect("owners").clone();
        (owners.len() == 2).then_some(owners)
    })
    .await;
    // Each session numbers its own questions.
    owners[0].waits(&"q_1", OwnerNeed::Question);
    owners[1].waits(&"q_1", OwnerNeed::Permission);
    assert_eq!(
        top.told_the_owner().await,
        [needs("Needs you: question"), needs("Needs you: permission")]
    );
}

/// Waits for the owner for as long as the test says.
#[derive(Default)]
struct Locked(AtomicBool);

impl StatusContribution for Locked {
    fn id(&self) -> &str {
        "locked"
    }

    fn status(&self) -> Option<String> {
        None
    }

    fn needs_owner(&self) -> Option<OwnerNeed> {
        self.0.load(Ordering::SeqCst).then_some(OwnerNeed::Keychain)
    }
}

/// Longer than it takes to ask every status again.
const A_LOOK: Duration = Duration::from_secs(3);

#[tokio::test(start_paused = true)]
async fn each_wait_of_a_plugin_is_announced_once() {
    let top = attended().await;
    let locked = Arc::new(Locked::default());
    let statuses = || vec![Arc::clone(&locked) as Arc<dyn StatusContribution>];
    top.tree().watch_statuses(statuses());
    tokio::time::sleep(A_LOOK).await;
    assert_eq!(top.told_the_owner().await, [], "it waits for nobody");

    locked.0.store(true, Ordering::SeqCst);
    tokio::time::sleep(A_LOOK).await;
    // As a reload does, which starts no other wait.
    top.tree().watch_statuses(statuses());
    tokio::time::sleep(A_LOOK).await;
    let keychain = || needs("Needs you: keychain");
    assert_eq!(top.told_the_owner().await, [keychain()]);

    locked.0.store(false, Ordering::SeqCst);
    tokio::time::sleep(A_LOOK).await;
    locked.0.store(true, Ordering::SeqCst);
    tokio::time::sleep(A_LOOK).await;
    assert_eq!(top.told_the_owner().await, [keychain(), keychain()]);
}

/// Counts how often it is asked, and panics each time.
#[derive(Default)]
struct Broken(AtomicUsize);

impl StatusContribution for Broken {
    fn id(&self) -> &str {
        "broken"
    }

    fn status(&self) -> Option<String> {
        None
    }

    fn needs_owner(&self) -> Option<OwnerNeed> {
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("a bug in a plugin");
    }
}

#[tokio::test(start_paused = true)]
async fn a_plugin_that_panics_keeps_no_other_from_the_owner() {
    let top = attended().await;
    let (broken, locked) = (Arc::new(Broken::default()), Arc::new(Locked::default()));
    top.tree()
        .watch_statuses(vec![Arc::clone(&broken) as _, Arc::clone(&locked) as _]);
    tokio::time::sleep(A_LOOK).await;
    locked.0.store(true, Ordering::SeqCst);
    tokio::time::sleep(A_LOOK).await;
    assert_eq!(top.told_the_owner().await, [needs("Needs you: keychain")]);
    assert_eq!(broken.0.load(Ordering::SeqCst), 1, "it is let go of");
}

#[tokio::test(start_paused = true)]
async fn a_wait_of_a_plugin_is_not_announced_once_the_session_has_ended() {
    let top = attended().await;
    let locked = Arc::new(Locked(AtomicBool::new(true)));
    top.closer
        .close(EndReason::Completed)
        .await
        .expect("closed");
    top.tree().watch_statuses(vec![locked]);
    tokio::time::sleep(A_LOOK).await;
    assert_eq!(top.world.wanted.lock().expect("wanted").len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_wait_of_a_plugin_is_not_announced_where_nobody_is() {
    let top = Top::over(Arc::new(World::default())).await;
    top.tree()
        .watch_statuses(vec![Arc::new(Locked(AtomicBool::new(true)))]);
    tokio::time::sleep(A_LOOK).await;
    assert_eq!(top.told_the_owner().await, []);
}
