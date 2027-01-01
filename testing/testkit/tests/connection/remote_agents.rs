//! The agents of a session in another process, held as those of any other session are.

use servo_agent_core::connection::RemoteSession;
use servo_agent_plugin_sdk::{
    AgentInfo, AgentLoad, AgentSent, AgentState, ChildHandle, EventStream, SessionDriver as _,
};

use super::agents::{Tree, replies, start};
use super::remote::{eventually, joined};
use super::scripted::{Scripted, logged, moment, tell};
use super::*;

/// The agent `id` of `session`, which it has.
async fn agent(session: &RemoteSession, id: &str) -> Arc<dyn ChildHandle> {
    soon("the agent is looked up", session.agent(id))
        .await
        .expect("it is answered")
        .expect("it is there")
}

/// Everything `events` gives until it ends, and how many it says were lost.
async fn to_the_end(events: EventStream) -> (Vec<Event>, u64) {
    let items: Vec<StreamItem> = soon("the stream ends", events.collect()).await;
    let mut lost = 0;
    let mut read = Vec::new();
    for item in items {
        match item {
            StreamItem::Event { event, .. } => read.push(*event),
            StreamItem::Lagged { dropped } => lost += dropped,
            other => panic!("nothing else is streamed: {other:?}"),
        }
    }
    (read, lost)
}

#[tokio::test]
async fn a_remote_session_has_the_agents_that_its_host_has() {
    let tree = Tree::new();
    let (session, _left) = joined(&tree.host).await;
    // Asked before the host has listed any, which is waited for.
    let none = soon("they are listed", session.agents()).await.unwrap();
    assert_eq!(none, Vec::<AgentInfo>::new());
    assert_eq!(session.agent_load(), AgentLoad::default());

    let outer = tree.agent("delegate", 0).await;
    start(&outer.ops, "the real work").await;
    outer.model.reply(0).await;
    tree.team.opening(1).await.model.reply(0).await;
    soon("both are listed as they are", async {
        while session.agents().await.unwrap() != tree.host.session.agents().await.unwrap() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let listed = session.agents().await.unwrap();
    let ids: Vec<&str> = listed.iter().map(|agent| agent.id.as_str()).collect();
    assert_eq!(ids, ["1", "1.1"]);
    assert_eq!(session.agent_load(), AgentLoad::new(2, 0));
    assert_eq!(session.agent_load(), tree.host.session.agent_load());
    assert_eq!(agent(&session, "1.1").await.info().await, listed[1]);
    for unknown in ["2", "1.2", "", "01"] {
        let found = session.agent(unknown).await.expect("it is answered");
        assert!(found.is_none(), "{unknown}");
    }
}

/// Opening a session waits for that, so it may not take until the host looks again, which it
/// does every 100 ms.
#[tokio::test]
async fn the_agents_are_listed_as_soon_as_a_client_is_there() {
    let mut quickest = Duration::MAX;
    for _ in 0..5 {
        let tree = Tree::new();
        let (session, _left) = joined(&tree.host).await;
        let asked = std::time::Instant::now();
        soon("they are listed", session.agents()).await.unwrap();
        quickest = quickest.min(asked.elapsed());
    }
    assert!(quickest < Duration::from_millis(50), "{quickest:?}");
}

/// `/diff` asks for the views first, and then once for the agents that have a copy.
#[tokio::test]
async fn an_agent_that_just_started_is_listed_once_the_views_of_the_changes_are_read() {
    let tree = Tree::new();
    let (session, _left) = joined(&tree.host).await;
    for n in 0..3 {
        let before = soon("they are listed", session.agents()).await.unwrap();
        assert_eq!(before.len(), n);
        tree.agent("look", n).await;
        soon("the views are read", session.change_views())
            .await
            .expect("they are answered");
        assert_eq!(session.agents().await.unwrap().len(), n + 1);
    }
}

/// As the terminal opens one: what it did first, and then what follows.
#[tokio::test]
async fn an_agent_is_read_and_then_followed_to_its_end() {
    let tree = Tree::new();
    let theirs = tree.agent("look around", 0).await;
    let reply = theirs.model.reply(0).await;
    let (session, _left) = joined(&tree.host).await;
    let handle = agent(&session, "1").await;
    let before = handle.events().await.expect("what it did");
    let events = handle.subscribe(before.last().and_then(Event::seq));
    let events = events.await.expect("it is at work");
    let piece = ModelDelta::Text(TextDelta::new("all is ".to_owned()));
    reply.unbounded_send(Ok(piece)).unwrap();
    theirs.model.say(0, "well").await;
    let (after, lost) = to_the_end(events).await;
    assert_eq!((pieces(&after).as_str(), lost), ("all is well", 0));
    assert_eq!(replies(&after), ["all is well"]);
    let read = [seqs(&before), seqs(&after)].concat();
    assert_eq!(read, theirs.logged(), "each once, in order");

    // Its session is closed: there is nothing to follow, and all of it to read.
    // The refusal is the agent's own: it did not save anything with its first event.
    invalid(handle.read_output(1, 0, None).await.map(drop), "event 1");
    invalid(handle.subscribe(None).await.map(drop), "agent 1");
    invalid(
        handle.watch(WatchFrom::Newest(1)).await.map(drop),
        "agent 1",
    );
    assert_eq!(seqs(&handle.events().await.unwrap()), theirs.logged());
    let newest = handle.history(u64::MAX, 1).await.unwrap();
    assert_eq!(
        newest,
        tree.host
            .session
            .agent("1")
            .await
            .unwrap()
            .unwrap()
            .history(u64::MAX, 1)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn an_agent_is_watched_from_the_middle_of_its_reply_by_two_at_once() {
    let tree = Tree::new();
    let theirs = tree.agent("look around", 0).await;
    let reply = theirs.model.reply(0).await;
    let (session, _left) = joined(&tree.host).await;
    let handle = agent(&session, "1").await;
    // This one is there from here on, and the next from the middle of the reply.
    let early = handle.subscribe(None).await.expect("it is at work");
    let piece = ModelDelta::Text(TextDelta::new("so far ".to_owned()));
    reply.unbounded_send(Ok(piece)).unwrap();
    let watched = soon("the piece is part of the moment", async {
        loop {
            let watched = handle.watch(WatchFrom::After(2)).await.unwrap();
            if !watched.moment.live.is_empty() {
                return watched;
            }
        }
    })
    .await;
    assert_eq!(pieces(&watched.moment.live), "so far ");
    theirs.model.say(0, "so good").await;
    let (after, _) = to_the_end(watched.events).await;
    assert_eq!(pieces(&after), "so good");
    let read = [seqs(&watched.moment.page.events), seqs(&after)].concat();
    assert_eq!(read, theirs.logged()[2..], "from where it was asked");
    assert_eq!(pieces(&to_the_end(early).await.0), "so far so good");
}

#[tokio::test]
async fn several_agents_are_followed_at_once_each_on_its_own() {
    let tree = Tree::new();
    let first = tree.agent("the first", 0).await;
    let second = tree.agent("the second", 1).await;
    let (session, _left) = joined(&tree.host).await;
    let (one, two) = (agent(&session, "1").await, agent(&session, "2").await);
    let (one, two) = tokio::join!(one.subscribe(Some(0)), two.subscribe(Some(0)));
    let mut own = session.subscribe(Some(0)).await.unwrap();
    session.send("go".into()).await.unwrap();
    tree.host.model.say(0, "of the session").await;
    let mine = super::remote::read(&mut own, 1).await;
    assert_eq!(replies(&mine), ["of the session"]);
    second.model.say(0, "of the second").await;
    let (read, _) = to_the_end(two.unwrap()).await;
    assert_eq!(replies(&read), ["of the second"]);
    assert_eq!(seqs(&read), second.logged());
    // The end of one is not that of the other.
    first.model.say(0, "of the first").await;
    let (read, _) = to_the_end(one.unwrap()).await;
    assert_eq!(replies(&read), ["of the first"]);
    assert_eq!(seqs(&read), first.logged());
}

#[tokio::test]
async fn a_message_reaches_an_agent_and_puts_one_that_ended_back_to_work() {
    let tree = Tree::new();
    let theirs = tree.agent("look", 0).await;
    theirs.model.reply(0).await;
    let (session, _left) = joined(&tree.host).await;
    let handle = agent(&session, "1").await;
    invalid(handle.send("  ").await, "nothing to send");
    let sent = handle.send("on the left").await;
    assert_eq!(sent, Ok(AgentSent::Delivered));
    theirs.model.say(0, "nothing yet").await;
    theirs.model.say(1, "there it is").await;
    let ended = async {
        while handle.info().await.state.is_live() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    soon("it ends", ended).await;
    let last = seqs(&handle.events().await.unwrap()).pop();

    assert_eq!(handle.send("again").await, Ok(AgentSent::Continued));
    assert!(
        session.agents().await.unwrap()[0].state.is_live(),
        "it is told before the send returns"
    );
    let theirs = tree.team.opening(1).await;
    let events = soon("it is open again", async {
        loop {
            // It may still wait for a slot.
            if let Ok(events) = handle.subscribe(last).await {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    theirs.model.say(0, "there too").await;
    let (read, _) = to_the_end(events).await;
    assert_eq!(replies(&read), ["there too"]);
    let logged = theirs.logged();
    let from = logged.iter().position(|seq| Some(*seq) > last).unwrap();
    assert_eq!(seqs(&read), logged[from..]);
}

#[tokio::test]
async fn stopping_an_agent_stops_it_and_one_that_ended_is_left_as_it_is() {
    let tree = Tree::new();
    let theirs = tree.agent("look", 0).await;
    theirs.model.reply(0).await;
    let (session, _left) = joined(&tree.host).await;
    let handle = agent(&session, "1").await;
    let events = handle.subscribe(None).await.unwrap();
    let stopped = soon("it stops", handle.stop()).await.expect("it ends");
    assert_eq!(stopped.state, AgentState::Stopped);
    assert_eq!(session.agents().await.unwrap()[0], stopped);
    to_the_end(events).await;

    let again = soon("it is answered", handle.stop()).await;
    assert_eq!(again.expect("it is no error"), stopped);
    let in_host = tree.host.session.agent("1").await.unwrap().unwrap();
    assert_eq!(again_of(&*in_host).await, stopped);
}

async fn again_of(agent: &dyn ChildHandle) -> AgentInfo {
    agent.stop().await.expect("it is no error")
}

#[tokio::test]
async fn an_agent_can_neither_start_nor_wait_for_anything_from_here() {
    let tree = Tree::new();
    tree.agent("look", 0).await;
    let (session, _left) = joined(&tree.host).await;
    let handle = agent(&session, "1").await;
    invalid(handle.wait().await.map(drop), "cannot wait");
    assert!(handle.start_notes().is_empty());
}

/// Two clients see the same agents, and what one of them does the other is told.
#[tokio::test]
async fn an_agent_that_one_client_stops_ends_for_the_other() {
    let tree = Tree::new();
    tree.agent("look", 0).await.model.reply(0).await;
    let (one, _left) = joined(&tree.host).await;
    let (two, _left) = joined(&tree.host).await;
    let events = agent(&two, "1").await.subscribe(Some(0)).await.unwrap();
    agent(&one, "1").await.stop().await.expect("it ends");
    let (read, _) = to_the_end(events).await;
    assert!(!read.is_empty());
    let theirs = agent(&two, "1").await;
    eventually("it is listed as stopped", || {
        let state = theirs.info().now_or_never().expect("it is known").state;
        state == AgentState::Stopped
    })
    .await;
}

/// The list of agents as a host tells it, with agents `1` and `2` at work.
fn both_running() -> serde_json::Value {
    let agent = |id: &str| AgentInfo::new(id, "look", "look around", AgentState::Running);
    let list = serde_json::to_value([agent("1"), agent("2")]).unwrap();
    let load = serde_json::json!({"running": 2, "queued": 0});
    tell(
        "state",
        serde_json::json!({"agents": {"load": load, "list": list}}),
    )
}

fn agent_event(agent: &str, seq: u64) -> serde_json::Value {
    let event = serde_json::json!({"type": "event", "agent": agent, "event": logged(seq)});
    tell("event", event)
}

fn agent_closed(agent: &str) -> serde_json::Value {
    tell("agent.closed", serde_json::json!({"agent": agent}))
}

/// The events that follow the answer can be here before whoever asked has looked at it.
#[tokio::test]
async fn an_agents_events_are_not_lost_between_its_opening_and_its_first_reader() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[both_running()]).await;
    let handle = agent(&session, "1").await;
    let events = tokio::spawn(async move { handle.subscribe(Some(2)).await });
    let open = host.asked("open").await;
    assert_eq!(open["params"]["after"], 2, "{open}");
    host.say(&[
        // Of an earlier opening, which the answer's page has as well.
        agent_event("1", 3),
        super::scripted::answer(&open, moment(3, &[3])),
        agent_event("1", 4),
        agent_event("2", 9),
        agent_event("1", 5),
        agent_closed("1"),
    ])
    .await;
    let events = soon("it opens", events).await.unwrap().expect("it is open");
    let (read, lost) = to_the_end(events).await;
    assert_eq!((seqs(&read), lost), (vec![3, 4, 5], 0));
}

/// The terminal lets go of an agent that it is still opening when the person moves on.
#[tokio::test]
async fn an_agent_that_was_left_while_it_opened_is_opened_anew() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[both_running()]).await;
    let handle = agent(&session, "1").await;
    let mut left = Box::pin(handle.subscribe(Some(0)));
    assert!(left.as_mut().now_or_never().is_none());
    let first = host.asked("open").await;
    drop(left);
    host.say(&[
        super::scripted::answer(&first, moment(1, &[1])),
        agent_event("1", 2),
    ])
    .await;
    let again = agent(&session, "1").await;
    let events = tokio::spawn(async move { again.subscribe(Some(0)).await });
    let second = host.asked("open").await;
    host.say(&[
        super::scripted::answer(&second, moment(2, &[1, 2])),
        agent_event("1", 3),
        agent_closed("1"),
    ])
    .await;
    let events = soon("it opens", events).await.unwrap().expect("it is open");
    assert_eq!(seqs(&to_the_end(events).await.0), [1, 2, 3]);
}

#[tokio::test]
async fn what_is_lost_of_one_agent_is_not_lost_of_another() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[both_running()]).await;
    let mut streams = Vec::new();
    for id in ["1", "2"] {
        let handle = agent(&session, id).await;
        let events = tokio::spawn(async move { handle.subscribe(Some(0)).await });
        let open = host.asked("open").await;
        host.answer(&open, moment(1, &[1])).await;
        streams.push(events.await.unwrap().expect("it is open"));
    }
    let lagged = serde_json::json!({"type": "lagged", "agent": "1", "dropped": 7});
    host.say(&[
        tell("event", lagged),
        agent_event("1", 2),
        agent_event("2", 2),
        // Nobody asked for this one, and it is not taken for the session's.
        agent_event("3", 2),
        agent_closed("3"),
        agent_closed("2"),
        agent_closed("1"),
    ])
    .await;
    let mut read = Vec::new();
    for events in streams {
        let (events, lost) = to_the_end(events).await;
        read.push((seqs(&events), lost));
    }
    assert_eq!(read, [(vec![1, 2], 7), (vec![1, 2], 0)]);
    assert!(session.snapshot().await.unwrap().warnings.is_empty());
}

#[tokio::test]
async fn an_agent_is_read_back_to_where_a_later_reader_asks() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[both_running()]).await;
    let handle = agent(&session, "1").await;
    let first = Arc::clone(&handle);
    let first = tokio::spawn(async move { first.subscribe(Some(5)).await });
    let open = host.asked("open").await;
    host.answer(&open, moment(5, &[])).await;
    let first = first.await.unwrap().expect("it is open");
    // It is open already, so only what is missing is asked for.
    let second = tokio::spawn(async move { handle.subscribe(Some(2)).await });
    let history = host.asked("history").await;
    let asked = serde_json::json!({"agent": "1", "before": 6, "limit": 4000});
    assert_eq!(history["params"], asked);
    let page: Vec<_> = (1..=5).map(logged).collect();
    let page = serde_json::json!({"events": page, "more": false});
    host.answer(&history, page).await;
    let second = second.await.unwrap().expect("it is open");
    host.say(&[agent_event("1", 6), agent_closed("1")]).await;
    assert_eq!(seqs(&to_the_end(first).await.0), [6]);
    assert_eq!(seqs(&to_the_end(second).await.0), [3, 4, 5, 6]);
}

#[tokio::test]
async fn what_waits_for_an_agent_of_a_host_that_is_lost_ends() {
    let (mut host, session) = Scripted::join().await;
    host.say(&[both_running()]).await;
    let handle = agent(&session, "1").await;
    let events = Arc::clone(&handle);
    let events = tokio::spawn(async move { events.subscribe(None).await });
    let open = host.asked("open").await;
    host.answer(&open, moment(0, &[])).await;
    let events = events.await.unwrap().expect("it is open");
    let (telling, stopping) = (Arc::clone(&handle), Arc::clone(&handle));
    let telling = tokio::spawn(async move { telling.send("hi").await.map(drop) });
    host.asked("send").await;
    let stopping = tokio::spawn(async move { stopping.stop().await.map(drop) });
    host.asked("interrupt").await;
    let other = agent(&session, "2").await;
    let opening = tokio::spawn(async move { other.subscribe(None).await.map(drop) });
    host.asked("open").await;
    drop(host);
    assert!(to_the_end(events).await.0.is_empty());
    for waiting in [telling, stopping, opening] {
        let lost = soon("the wait ends", waiting).await.unwrap().unwrap_err();
        assert!(lost.message().contains("was lost"), "{lost}");
    }
    // What was known of them is still known.
    assert_eq!(session.agents().await.unwrap().len(), 2);
    let lost = handle.events().await.unwrap_err();
    assert!(lost.message().contains("was lost"), "{lost}");
}

#[tokio::test]
async fn a_host_that_is_lost_before_it_listed_its_agents_is_an_error() {
    let (host, session) = Scripted::join().await;
    let listing = tokio::spawn(async move { session.agents().await });
    drop(host);
    let lost = soon("the wait ends", listing).await.unwrap().unwrap_err();
    assert!(lost.message().contains("was lost"), "{lost}");
}

/// A host of another build may tell something this one knows by name and cannot read. That it
/// was told anything has to reach the surface, which it does with the next event.
#[tokio::test]
async fn what_the_host_tells_and_nobody_can_read_counts_as_lost() {
    let (mut host, session) = Scripted::join().await;
    let mut events = session.subscribe(None).await.expect("it is open");
    let unread = serde_json::json!({
        "type": "event",
        "event": {
            "type": "grant.requested", "seq": 1, "ts": "1970-01-01T00:00:00.000Z",
            "id": "g1", "request": {"kind": "from_a_later_build"},
        },
    });
    host.say(&[
        tell("a.later.method", unread.clone()),
        tell("event", unread),
        tell(
            "event",
            serde_json::json!({"type": "event", "event": logged(2)}),
        ),
    ])
    .await;
    let item = soon("something is said", events.next()).await;
    assert!(
        matches!(item, Some(StreamItem::Lagged { dropped: 1 })),
        "{item:?}"
    );
}
