//! A session in another process, held as any other session is.
//!
//! What a remote session answers is compared with what the session behind the host says,
//! since a surface is not to notice which of the two it has.

use futures::FutureExt as _;

use super::scripted::Scripted;
use super::*;
use servo_agent_core::connection::{RemoteSession, Waited};
use servo_agent_core::{ModelChoice, Providers, ReasoningProfile};
use servo_agent_plugin_sdk::{
    Attachment, BackgroundWakeEvent, CommittedPayload, Delivery, EventStream, HistoryPage, Input,
    ModelInfo, PermissionAnswer, PermissionMode, SessionDriver as _, mention_block,
};

/// A remote session on `host`, and the host's end of its connection.
pub(super) async fn joined(host: &Host) -> (Arc<RemoteSession>, JoinHandle<Left>) {
    let (stream, left) = host.accept();
    let hello = Hello::new(ClientKind::Surface, "1.2.3");
    let connected = Client::over(stream, hello).await.expect("it is greeted");
    let session = RemoteSession::join(connected).await.expect("it is joined");
    (session, left)
}

/// Wait until `wanted` holds, looking again whenever anything may have happened.
pub(super) async fn eventually(what: &str, wanted: impl Fn() -> bool) {
    soon(what, async {
        while !wanted() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_remote_session_says_of_itself_what_the_host_says() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    // Only a surface needs to know how many there are.
    let shown = || host.session.activity().with_surfaces(Some(1));
    assert_eq!(session.id(), host.session.id());
    assert_eq!(session.depth(), 0);
    assert_eq!(session.model(), host.session.model());
    assert_eq!(session.cwd(), host.session.cwd());
    assert!(session.cwd().is_some(), "there is a folder to compare");
    assert_eq!(session.reasoning(), host.session.reasoning());
    assert_eq!(session.sandbox(), host.session.sandbox());
    assert_eq!(session.approval_report(), host.session.approval_report());
    assert_eq!(session.activity(), shown());
    assert_eq!(session.title(), None);

    session.send("hello".into()).await.expect("it is taken");
    assert!(
        session.activity().busy,
        "it is told before the send returns"
    );
    assert_eq!(session.title().as_deref(), Some("hello"));
    host.model.say(0, "hello yourself").await;
    let last = soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(last, host.session.wait_idle().await.unwrap());
    assert_eq!(last.text, "hello yourself");
    assert_eq!(session.activity(), shown());
}

/// The events of a turn that somebody else started arrive before the `state` that says so.
/// A surface that asks in between would take the turn for one that nobody can report on.
#[tokio::test]
async fn a_turn_of_another_client_runs_as_soon_as_its_events_say_so() {
    let host = Host::start();
    let (one, _left) = joined(&host).await;
    let (other, _left) = joined(&host).await;
    for (at, text) in ["first", "second"].into_iter().enumerate() {
        let mut events = other.subscribe(None).await.unwrap();
        one.send(text.into()).await.expect("it is taken");
        let started = async {
            while let Some(item) = events.next().await {
                if let StreamItem::Event { event, .. } = item
                    && let EventPayload::TurnStarted { turn_id, .. } = event.payload
                {
                    return turn_id;
                }
            }
            panic!("the stream ended");
        };
        let turn = soon("the turn starts", started).await;
        assert!(other.activity().busy);
        assert!(other.wait_idle().now_or_never().is_none());
        host.model.say(at, text).await;
        let last = soon("the turn ends", other.wait_idle()).await.unwrap();
        assert_eq!((last.turn_id, last.text.as_str()), (turn, text));
        assert!(!other.activity().busy);
    }
}

/// A turn can have begun before the first event that a surface is told.
#[tokio::test]
async fn a_surface_that_joins_in_the_middle_of_a_turn_knows_how_long_it_runs() {
    let host = Host::start();
    let (first, _left) = joined(&host).await;
    assert_eq!(first.activity().turn_ms, None);
    first.send("go".into()).await.expect("it is taken");
    host.model.reply(0).await;
    tokio::time::sleep(Duration::from_millis(20)).await;

    let (late, _left) = joined(&host).await;
    let (here, there) = (late.activity(), host.session.activity());
    assert_eq!(here.turn_started_at_ms, there.turn_started_at_ms);
    let ran = here.turn_ms.expect("a turn runs");
    assert!((20..=there.turn_ms.unwrap() + 5).contains(&ran), "{ran}");

    host.model.say(0, "done").await;
    soon("the turn ends", late.wait_idle()).await.unwrap();
    let over = late.activity();
    assert_eq!((over.turn_ms, over.turn_started_at_ms), (None, None));
}

/// The host can wait minutes for the provider's key, so a message goes to it while the one
/// before it still waits. One that was kept here would be sent after the interrupt.
#[tokio::test]
async fn an_interrupt_gives_back_every_message_that_waits_for_the_key() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let locked = host.model.key.lock().await;
    let sent: Vec<_> = ["first", "second", "third"]
        .into_iter()
        .map(|text| {
            let session = Arc::clone(&session);
            tokio::spawn(async move { session.send(text.into()).await })
        })
        .collect();
    let started = || host.session.activity().busy;
    eventually("the host has the first", started).await;
    // The others follow it at once, and nothing says when they have arrived.
    tokio::time::sleep(Duration::from_millis(100)).await;
    session.interrupt().await.expect("it stops");
    for sent in sent {
        let given_back = soon("the message is given back", sent).await.unwrap();
        let why = given_back.expect_err("it is not sent").to_string();
        assert!(why.contains("not sent"), "{why}");
    }
    drop(locked);
    assert!(host.logged().is_empty());

    session.send("again".into()).await.expect("it is taken");
    host.model.say(0, "done").await;
    soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(host.model.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_host_of_another_protocol_is_not_joined() {
    let (near, far) = tokio::io::duplex(1024);
    let host = tokio::spawn(async move {
        let mut far = BufReader::new(far);
        let mut line = String::new();
        far.read_line(&mut line).await.unwrap();
        let hello: serde_json::Value = serde_json::from_str(&line).unwrap();
        let welcome = serde_json::json!({
            "jsonrpc": "2.0", "id": hello["id"],
            "result": {
                "protocol": servo_agent_plugin_sdk::protocol::connection::PROTOCOL + 1, "version": "9.9.9", "session_id": "old",
                "running": {"turn": false, "queued": 0, "jobs": 0},
            },
        });
        far.write_all(format!("{welcome}\n").as_bytes())
            .await
            .unwrap();
        far
    });
    let connected = Client::over(near, Hello::new(ClientKind::Surface, "1.2.3"))
        .await
        .expect("it is greeted");
    let _far = host.await.expect("it answers");
    let refused = RemoteSession::join(connected)
        .await
        .expect_err("it cannot be used");
    assert!(refused.message().contains("9.9.9"), "{refused}");
}

#[tokio::test]
async fn a_host_that_is_lost_while_it_is_joined_is_an_error() {
    let host = Host::start();
    let (stream, left) = host.accept();
    let connected = Client::over(stream, Hello::new(ClientKind::Surface, "1.2.3"))
        .await
        .expect("it is greeted");
    left.abort();
    let lost = soon("it is given up", RemoteSession::join(connected)).await;
    let lost = lost.expect_err("there is no host");
    assert!(lost.message().contains("was lost"), "{lost}");
}

/// Everything a stream gives up to the end of its `turns`th turn.
pub(super) async fn read(events: &mut EventStream, turns: usize) -> Vec<Event> {
    let mut seen = Vec::new();
    let mut over = 0;
    while over < turns {
        match soon("an event", events.next()).await {
            Some(StreamItem::Event { event, .. }) => {
                over += usize::from(matches!(event.payload, EventPayload::TurnFinished { .. }));
                seen.push(*event);
            }
            other => panic!("not an event: {other:?}"),
        }
    }
    seen
}

#[tokio::test]
async fn a_turn_runs_over_a_remote_session() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let mut events = session.subscribe(Some(0)).await.expect("its events");
    let turn = session.send("hello".into()).await.expect("it is taken");
    host.model.say(0, "hello yourself").await;
    let seen = read(&mut events, 1).await;
    assert_eq!(seqs(&seen), host.logged(), "every committed event, once");
    assert_eq!(pieces(&seen), "hello yourself");
    let last = soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!((last.turn_id, last.reason), (turn, TurnReason::Completed));
    assert_eq!(
        session.snapshot().await.unwrap(),
        host.session.snapshot().await.unwrap()
    );
}

/// The events of a long session come a page at a time, and only when they are asked for.
#[tokio::test]
async fn a_long_session_is_read_back_whole() {
    let host = Host::start();
    let turns = 90;
    for turn in 0..turns {
        host.session.send("again".into()).await.unwrap();
        host.model.say(turn, "yes").await;
        soon("the turn ends", host.session.wait_idle())
            .await
            .unwrap();
    }
    let logged = host.logged();
    assert!(
        logged.len() > 400,
        "more than the first page: {}",
        logged.len()
    );

    let (session, _left) = joined(&host).await;
    let late = u64::try_from(logged.len()).unwrap() - 10;
    let mut tail = session.subscribe(Some(late)).await.expect("the newest");
    assert_eq!(seqs(&read(&mut tail, 1).await)[0], late + 1);
    let mut events = session.subscribe(Some(0)).await.expect("its events");
    assert_eq!(seqs(&read(&mut events, turns).await), logged);

    let (session, _left) = joined(&host).await;
    assert_eq!(
        session.snapshot().await.unwrap(),
        host.session.snapshot().await.unwrap()
    );
    let (session, _left) = joined(&host).await;
    let from = session
        .watch(WatchFrom::After(3))
        .await
        .expect("it goes back");
    let theirs = host.session.watch(WatchFrom::After(3)).await.unwrap();
    assert_eq!(from.moment, theirs.moment);
}

/// A surface of a long session holds only the newest events, and asks for the others again
/// when somebody wants them.
#[tokio::test]
async fn what_a_surface_let_go_of_is_read_back() {
    let host = Host::start();
    host.session.send("hello".into()).await.unwrap();
    host.model.say(0, "yes").await;
    soon("the turn ends", host.session.wait_idle())
        .await
        .unwrap();
    let (session, _left) = joined(&host).await;
    for turn in 1..=900 {
        host.session.send("again".into()).await.unwrap();
        host.model.say(turn, "yes").await;
        soon("the turn ends", host.session.wait_idle())
            .await
            .unwrap();
    }
    let logged = host.logged();
    assert!(
        logged.len() > 4_096,
        "enough to let go of: {}",
        logged.len()
    );

    let mut events = session.subscribe(Some(0)).await.expect("its events");
    assert_eq!(seqs(&read(&mut events, 901).await), logged);
    assert_eq!(
        session.snapshot().await.unwrap(),
        host.session.snapshot().await.unwrap()
    );
}

#[tokio::test]
async fn a_remote_session_is_watched_and_paged_like_any_other() {
    let host = Host::start();
    host.session.send("one".into()).await.unwrap();
    host.model.say(0, "yes").await;
    soon("the turn ends", host.session.wait_idle())
        .await
        .unwrap();
    host.session.send("two".into()).await.unwrap();
    host.model
        .reply(1)
        .await
        .unbounded_send(Ok(ModelDelta::Text(TextDelta::new("half"))))
        .unwrap();
    let (session, _left) = joined(&host).await;
    eventually("the piece is there", || {
        session
            .watch(WatchFrom::Newest(1))
            .now_or_never()
            .is_some_and(|watched| !watched.unwrap().moment.live.is_empty())
    })
    .await;
    let theirs = host.session.watch(WatchFrom::Newest(2)).await.unwrap();
    let mut ours = session.watch(WatchFrom::Newest(2)).await.unwrap();
    assert_eq!(ours.moment, theirs.moment);
    assert_eq!(pieces(&ours.moment.live), "half");
    host.model.say(1, " and half").await;
    let rest = read(&mut ours.events, 1).await;
    assert_eq!(
        pieces(&rest),
        " and half",
        "nothing is missed or given twice"
    );

    let before = ours.moment.page.events[0].seq().unwrap();
    assert_eq!(
        session.history(before, 3).await.unwrap(),
        host.session.history(before, 3).await.unwrap()
    );
    let refused = session.watch(WatchFrom::After(999)).await;
    assert!(
        matches!(refused, Err(Error::Invalid(_))),
        "there is no such event"
    );
}

#[tokio::test]
async fn waiting_for_idle_is_waiting_for_the_message_just_sent() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let nothing = soon("it answers", session.wait_idle()).await;
    invalid(nothing, "finished no turn");

    // One is polled while the send is still on its way, and one right after it.
    let sending = session.send("go".into());
    futures::pin_mut!(sending);
    assert!(sending.as_mut().now_or_never().is_none());
    assert!(session.activity().busy);
    assert!(session.wait_idle().now_or_never().is_none());
    sending.await.expect("it is taken");
    assert!(session.wait_idle().now_or_never().is_none());

    // A send that nobody waits for any more keeps nothing busy.
    host.model.say(0, "gone").await;
    soon("the turn ends", session.wait_idle()).await.unwrap();
    {
        let dropped = session.send(Input::new("again"));
        futures::pin_mut!(dropped);
        assert!(dropped.as_mut().now_or_never().is_none());
    }
    host.model.say(1, "done").await;
    let last = soon("both turns end", async {
        loop {
            let last = session.wait_idle().await.unwrap();
            if last.text == "done" {
                return last;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(last.reason, TurnReason::Completed);
}

/// What the loop of a terminal does: it looks once at what it asked for, and then asks
/// whether the session is at rest. The turn before is no answer to that.
#[tokio::test]
async fn whatever_was_just_asked_for_is_not_answered_with_the_turn_before() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.send("first".into()).await.expect("it is taken");
    host.model.say(0, "first").await;
    let first = soon("the turn ends", session.wait_idle()).await.unwrap();

    let at_rest = || session.wait_idle().now_or_never().is_some();
    {
        let sending = session.send("second".into());
        futures::pin_mut!(sending);
        assert!(sending.as_mut().now_or_never().is_none());
        assert!(!at_rest(), "a message is on its way");
        let second = sending.await.expect("it is taken");
        assert!(!at_rest(), "its turn runs");
        host.model.say(1, "second").await;
        let last = soon("the turn ends", session.wait_idle()).await.unwrap();
        assert_eq!(last.turn_id, second);
        assert_ne!(last.turn_id, first.turn_id);
    }
    {
        let steering = session.steer("third".into());
        futures::pin_mut!(steering);
        assert!(steering.as_mut().now_or_never().is_none());
        assert!(!at_rest(), "a message is on its way");
        steering.await.expect("it is taken");
        assert!(!at_rest(), "its turn runs");
        host.model.say(2, "third").await;
        soon("the turn ends", session.wait_idle()).await.unwrap();
    }
}

/// However fast a turn is over, whoever sent it is told of that one or a later one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_that_was_taken_is_never_followed_by_the_turn_before() {
    let host = Arc::new(Host::start());
    let (session, _left) = joined(&host).await;
    let answers = tokio::spawn({
        let host = Arc::clone(&host);
        async move {
            for turn in 0..20 {
                host.model.say(turn, &format!("answer {turn}")).await;
            }
        }
    });
    let mut before = None;
    for turn in 0..20 {
        let sent = session.send("go".into()).await.expect("it is taken");
        if let Some(Ok(last)) = session.wait_idle().now_or_never() {
            assert_eq!(last.turn_id, sent, "after turn {turn}");
        }
        let last = soon("the turn ends", session.wait_idle()).await.unwrap();
        assert_eq!(last.turn_id, sent, "after turn {turn}");
        assert_ne!(before.replace(last.turn_id), Some(sent));
    }
    answers.await.expect("they are read");
}

#[tokio::test]
async fn asking_gives_the_answer_to_the_question_asked() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.send("first".into()).await.unwrap();
    let asking = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.ask("and this").await }
    });
    host.model.say(0, "not it").await;
    host.model.say(1, "it").await;
    let answer = soon("it is answered", asking).await.unwrap();
    assert_eq!(answer.expect("an answer"), "it");

    let asking = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.ask("something else").await }
    });
    host.model.reply(2).await;
    session.interrupt().await.expect("it stops");
    let unanswered = soon("it is answered", asking).await.unwrap();
    let unanswered = unanswered.expect_err("there was no reply");
    assert!(
        unanswered.message().contains("without a reply"),
        "{unanswered}"
    );
}

#[tokio::test]
async fn a_question_that_is_taken_back_has_no_answer() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.send("first".into()).await.unwrap();
    host.model.reply(0).await;
    let asking = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.ask("and this").await }
    });
    let queued = soon("it is queued", async {
        loop {
            let watched = session.watch(WatchFrom::Newest(1)).await.unwrap();
            if let Some(queued) = watched.moment.queue.first() {
                return queued.clone();
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    let taken = session
        .take_queued(&queued.id)
        .await
        .expect("nobody read it");
    assert_eq!(taken, Input::new("and this"));
    host.model.say(0, "done").await;
    let unanswered = soon("it is answered", asking).await.unwrap();
    assert!(unanswered.is_err(), "{unanswered:?}");
    invalid(session.take_queued(&queued.id).await, "no longer waiting");
}

#[tokio::test]
async fn an_interrupt_reaches_the_turn_and_an_idle_session_is_unchanged() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.interrupt().await.expect("idle is no error");
    session.send("go".into()).await.unwrap();
    host.model.reply(0).await;
    session.interrupt().await.expect("it stops");
    let last = soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(last.reason, TurnReason::Interrupted);
}

#[tokio::test]
async fn a_message_is_steered_into_the_running_turn_or_queued() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let opened = session
        .steer("first".into())
        .await
        .expect("it opens a turn");
    assert!(matches!(opened, Delivery::Queued(_)), "{opened:?}");
    host.model.reply(0).await;
    let steered = session.steer("and this".into()).await.expect("it joins it");
    let (Delivery::Queued(opened), Delivery::Steered(joined)) = (opened, steered) else {
        panic!("the second message joins the turn of the first");
    };
    assert_eq!(opened, joined);
}

/// Whether it opens a turn, is steered into it, or waits behind it, and however it is
/// decided about afterwards.
#[tokio::test]
async fn text_from_elsewhere_is_sent_as_that() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let from = |name: &str, text: &str| Input::new(text).with_from(Some(name.to_owned()));
    session.send(from("mail", "one")).await.expect("it starts");
    host.model.reply(0).await;
    session.steer(from("chat", "two")).await.expect("it joins");
    session
        .send(from("issue/7", "three"))
        .await
        .expect("queued");
    let watched = session.watch(WatchFrom::Newest(1)).await.unwrap();
    let waits = watched.moment.queue.last().expect("it waits");
    assert_eq!(waits.text, "from issue/7: three");
    invalid(session.take_queued(&waits.id).await, "issue/7");
    let refused = session.send(from("two words", "four")).await;
    invalid(refused, "40 letters, digits, and -_./#:");

    for n in 0..3 {
        host.model.say(n, "done").await;
    }
    soon("the turns end", session.wait_idle()).await.unwrap();
    let log = session.history(u64::MAX, 100).await.unwrap().events;
    let came: Vec<_> = log
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::OutsideMessage { from, steered, .. } => Some((from.as_str(), *steered)),
            EventPayload::UserMessage { .. } => panic!("the owner wrote nothing: {event:?}"),
            _ => None,
        })
        .collect();
    assert_eq!(came, [("mail", false), ("chat", true), ("issue/7", false)]);
}

#[tokio::test]
async fn files_go_with_a_message_and_come_back_to_the_surface_that_sent_them() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let picture = || Attachment::new("a.png", PNG.to_vec());
    let look = |text: &str| Input::new(text).with_attachments(vec![picture()]);
    session.send(look("look")).await.expect("it is taken");
    host.model.reply(0).await;
    let content = host.model.seen.lock().unwrap()[0].messages[0].clone();
    assert!(format!("{content:?}").contains("a.png"), "{content:?}");

    session.send(look("later")).await.expect("it is queued");
    // The same bytes by another name.
    let renamed = vec![Attachment::new("b.png", PNG.to_vec())];
    let other = Input::new("last").with_attachments(renamed);
    session.send(other.clone()).await.expect("it is queued");
    let watched = session.watch(WatchFrom::Newest(1)).await.unwrap();
    let queued = watched.moment.queue;
    let [file] = &queued[0].files[..] else {
        panic!("it has one file: {queued:?}");
    };
    assert_eq!((&*file.name, &*file.kind), ("a.png", "image/png"));
    assert_eq!(file.bytes, PNG.len() as u64);

    // Another surface was never given the bytes.
    let (elsewhere, _left) = joined(&host).await;
    invalid(elsewhere.take_queued(&queued[0].id).await, "a.png");
    let watched = session.watch(WatchFrom::Newest(1)).await.unwrap();
    assert_eq!(watched.moment.queue.len(), 2, "it still waits");

    let taken = session.take_queued(&queued[0].id).await;
    assert_eq!(taken.expect("nobody read it"), look("later"));
    let taken = session.take_queued(&queued[1].id).await;
    assert_eq!(taken.expect("nobody read it"), other);
    session.send(look("later")).await.expect("it is queued");
}

/// The surface reads what a person attaches, and only the host knows what it may not.
#[tokio::test]
async fn a_surface_knows_which_paths_no_file_is_attached_from() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let denied = session.read_denied().expect("the host says");
    assert_eq!(denied, [host.cwd.join("secrets")]);
}

/// The host holds a file until a message names it, so one whose message never goes is let
/// go of: when the host refuses the next file, and when the send is given up halfway.
#[tokio::test]
async fn the_files_of_a_message_that_never_goes_are_let_go_of() {
    for refused in [true, false] {
        let (mut host, session) = Scripted::join().await;
        let picture = |name: &str| Attachment::new(name, PNG.to_vec());
        let look = Input::new("look").with_attachments(vec![picture("a.png"), picture("b.png")]);
        let sending = {
            let session = Arc::clone(&session);
            tokio::spawn(async move { session.send(look).await.map(drop) })
        };
        let first = host.asked("attachment").await;
        let staged = serde_json::json!({"attachment_id": "file_1", "name": "a.png"});
        host.answer(&first, staged).await;
        let second = host.asked("attachment").await;
        if refused {
            let error = serde_json::json!({"code": -32602, "message": "b.png is no picture"});
            let refusal = serde_json::json!({"jsonrpc": "2.0", "id": second["id"], "error": error});
            host.say(&[refusal]).await;
            let sent = soon("it is refused", sending).await.unwrap();
            sent.expect_err("the host took neither");
        } else {
            sending.abort();
        }
        let released = host.asked("attachment.release").await;
        assert_eq!(released["params"]["attachment_id"], "file_1", "{refused}");
    }
}

/// The host would keep the files before the one that it refuses, and nothing says that they
/// are still attached.
#[tokio::test]
async fn no_file_of_a_message_is_uploaded_when_one_cannot_be() {
    let (mut host, session) = Scripted::join().await;
    let look = |files| Input::new("look").with_attachments(files);
    let picture = |bytes| {
        let mut file = PNG.to_vec();
        file.resize(bytes, 0);
        Attachment::new("a.png", file)
    };
    let words = Attachment::new("a.txt", b"words".to_vec());
    let refused = session.send(look(vec![picture(16), words]));
    invalid(soon("it is refused", refused).await, "a.txt is not");
    // Four of these are as much as a host keeps for one client.
    let five = (0..5).map(|_| picture(32 * 1024 * 1024)).collect();
    let refused = session.steer(look(five));
    invalid(soon("it is refused", refused).await, "128 MiB");

    let sending = tokio::spawn(async move { session.send(look(vec![picture(16)])).await });
    let file = host.asked("attachment").await;
    assert_eq!(file["params"]["name"], "a.png");
    sending.abort();
}

/// The texts that wait to be read by a turn of their own, the next one first.
async fn in_order(session: &RemoteSession) -> Vec<String> {
    let moment = session.watch(WatchFrom::Newest(1)).await.unwrap().moment;
    moment.queue.into_iter().map(|queued| queued.text).collect()
}

/// A person who edits the message that is next gets it back where it was.
#[tokio::test]
async fn a_message_can_be_sent_to_the_front_of_the_queue() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let front = |text: &str| Input::new(text).with_front(true);
    // There is nothing to be in front of: it runs at once, like any other.
    session.send(front("go")).await.expect("it starts");
    host.model.reply(0).await;
    session.send("one".into()).await.expect("it is queued");
    session.send("two".into()).await.expect("it is queued");
    let next = session.watch(WatchFrom::Newest(1)).await.unwrap();
    let taken = session.take_queued(&next.moment.queue[0].id).await;
    assert_eq!(taken.expect("nobody read it").text, "one");
    session.send(front("one, please")).await.expect("queued");
    assert_eq!(in_order(&session).await, ["one, please", "two"]);

    // What is refused takes no place.
    let outside = 4..99;
    let refused = front("see @a.txt").with_expand(vec![outside]);
    session
        .send(refused)
        .await
        .expect_err("there is no such name");
    assert_eq!(in_order(&session).await, ["one, please", "two"]);

    for n in 0..3 {
        host.model.say(n, "done").await;
    }
    soon("the turns end", session.wait_idle()).await.unwrap();
    let log = session.history(u64::MAX, 100).await.unwrap();
    assert_eq!(names::said(&log.events), ["go", "one, please", "two"]);
}

/// Two people press the key for the same message. One of them has it, and what the other is
/// told is true: it is not in the list any more.
#[tokio::test]
async fn a_message_that_two_clients_take_goes_to_one_of_them() {
    let host = Host::start();
    let (one, _left) = joined(&host).await;
    let (other, _left) = joined(&host).await;
    one.send("go".into()).await.expect("it starts");
    host.model.reply(0).await;
    one.send("one".into()).await.expect("it is queued");
    other.send("two".into()).await.expect("it is queued");
    assert_eq!(in_order(&one).await, ["one", "two"]);
    assert_eq!(in_order(&other).await, ["one", "two"]);

    let queue = one.watch(WatchFrom::Newest(1)).await.unwrap().moment.queue;
    let (first, second) = (&queue[0].id, &queue[1].id);
    let taken = tokio::join!(one.take_queued(first), other.take_queued(first));
    let had: Vec<_> = [taken.0, taken.1].into_iter().flatten().collect();
    assert_eq!(had.len(), 1, "{had:?}");
    assert_eq!(had[0].text, "one");
    // One that takes it back up, and one that wants it gone.
    let (taken, dropped) = tokio::join!(one.take_queued(second), other.drop_queued(second));
    assert_ne!(taken.is_ok(), dropped.is_ok());
    for client in [&one, &other] {
        assert_eq!(in_order(client).await, [""; 0]);
    }

    host.model.say(0, "done").await;
    soon("the turn ends", one.wait_idle()).await.unwrap();
    let log = one.history(u64::MAX, 100).await.unwrap();
    assert_eq!(names::said(&log.events), ["go"]);
}

/// Once a write fails the session records nothing more, and so tells no event of the turns
/// that follow. They end all the same.
#[tokio::test]
async fn a_session_whose_log_failed_is_idle_when_its_turns_are_over() {
    for in_a_turn in [false, true] {
        let host = Host::start();
        let (session, _left) = joined(&host).await;
        session.send("go".into()).await.expect("it is taken");
        host.model.reply(0).await;
        if !in_a_turn {
            host.model.say(0, "yes").await;
            soon("the turn ends", session.wait_idle()).await.unwrap();
        }
        host.disk_full.store(true, Ordering::SeqCst);
        if in_a_turn {
            host.model.say(0, "yes").await;
            soon("the turn ends", session.wait_idle()).await.unwrap();
        }
        let first = host
            .session
            .activity()
            .last
            .expect("it ended")
            .turn_id
            .clone();
        host.owner
            .closer
            .wake(&BackgroundWakeEvent::new(Vec::new()));
        let theirs = || {
            host.session
                .activity()
                .last
                .map(|last| last.turn_id.clone())
        };
        eventually("another turn is over", || theirs() != Some(first.clone())).await;
        let ours = || session.activity().last.map(|last| last.turn_id.clone());
        eventually("that is told", || ours() == theirs()).await;
        let last = soon("it is idle", session.wait_idle()).await.unwrap();
        assert_eq!(Some(last.turn_id), theirs());
        assert!(!session.activity().busy);
    }
}

/// Only the surface knows which names the person typed, and only the host has the files.
#[tokio::test]
async fn the_names_in_a_message_go_with_it_and_come_back_with_it() {
    let host = Host::start();
    std::fs::write(host.cwd.join("a.txt"), "alpha").expect("a file");
    let (session, _left) = joined(&host).await;
    let named = |text: &str| Input::new(text).with_expand(names::one(4..10));
    session.send(named("see @a.txt")).await.expect("it starts");
    host.model.reply(0).await;
    let steered = session.steer(named("and @a.txt")).await;
    assert!(matches!(steered, Ok(Delivery::Steered(_))), "{steered:?}");
    session.send(named("now @a.txt")).await.expect("it waits");
    let watched = session.watch(WatchFrom::Newest(1)).await.unwrap();
    let queue = watched.moment.queue;
    let later = queue.iter().find(|queued| queued.text == "now @a.txt");
    let taken = session.take_queued(&later.expect("it is listed").id).await;
    assert_eq!(taken.expect("nobody read it"), named("now @a.txt"));

    host.model.say(0, "one").await;
    host.model.say(1, "two").await;
    soon("the turn ends", session.wait_idle()).await.unwrap();
    let block = mention_block("a.txt", "alpha");
    let log = session.history(u64::MAX, 100).await.unwrap();
    assert_eq!(
        names::said(&log.events),
        [format!("see @a.txt{block}"), format!("and @a.txt{block}")]
    );
}

#[tokio::test]
async fn a_message_comes_back_with_the_line_that_was_typed_for_it() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.send(Input::new("one")).await.expect("it starts");
    host.model.reply(0).await;
    let mut input = Input::new("Review the change.\n\n/review").with_keyed(names::one(0..7));
    input.typed = Some("/review".to_owned());
    session.send(input.clone()).await.expect("it waits");
    let watched = session.watch(WatchFrom::Newest(1)).await.unwrap();
    let waits = watched.moment.queue.last().expect("it is listed");

    let taken = session.take_queued(&waits.id).await;
    assert_eq!(taken.expect("nobody read it"), input);
}

#[tokio::test]
async fn file_names_are_completed_by_the_host() {
    let host = Host::start();
    std::fs::write(host.cwd.join("a.txt"), "alpha").expect("a file");
    let (session, left) = joined(&host).await;
    let found = soon("the workspace is read", async {
        loop {
            let found = session.complete("a.t").await.expect("the host answers");
            if !found.reading {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found, host.session.complete("a.t").await.unwrap());

    left.abort();
    let lost = soon("the host is gone", session.complete("a.t")).await;
    assert!(lost.is_err(), "{lost:?}");
}

/// What `session` was left with, and what waits for the model.
async fn waiting(session: &RemoteSession) -> (Vec<String>, Vec<String>) {
    let moment = session.watch(WatchFrom::Newest(1)).await.unwrap().moment;
    let unsent = moment.unsent.into_iter().map(|left| left.id.to_string());
    let queued = moment.queue.into_iter().map(|queued| queued.id.to_string());
    (unsent.collect(), queued.collect())
}

#[tokio::test]
async fn what_was_not_sent_is_sent_or_dropped_by_its_owner() {
    let host = left_with_messages().await;
    let (session, _left) = joined(&host).await;
    let (second, third) = (QueueId::new("queue_2"), QueueId::new("queue_3"));
    assert_eq!(waiting(&session).await.0, ["queue_2", "queue_3"]);

    let turn = {
        let sending = session.send_unsent(&third);
        futures::pin_mut!(sending);
        assert!(sending.as_mut().now_or_never().is_none());
        assert!(
            session.activity().busy,
            "whoever waits for idle waits for it"
        );
        sending.await.expect("it is sent")
    };
    // Its owner was told that it is safe, so the log has it by now.
    let logged = host.sink.payloads().into_iter().any(|payload| {
        matches!(payload, EventPayload::MessageQueued { queue_id, .. } if queue_id == third)
    });
    assert!(logged, "{:?}", host.sink.payloads());
    assert_eq!(
        waiting(&session).await,
        (vec!["queue_2".to_owned()], vec![])
    );
    host.model.say(0, "done").await;
    let ended = soon("its turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(ended.turn_id, turn);
    let asked = format!("{:?}", host.model.seen.lock().unwrap()[0].messages);
    assert!(
        asked.contains("third") && !asked.contains("second"),
        "{asked}"
    );

    session.drop_queued(&second).await.expect("it is dropped");
    assert_eq!(waiting(&session).await, (vec![], vec![]));
    for decided in [second, third] {
        invalid(session.drop_queued(&decided).await, "no longer waiting");
        invalid(session.send_unsent(&decided).await, "no longer waiting");
    }
}

/// Behind a turn it waits like any message, with its picture, and can be dropped again.
#[tokio::test]
async fn what_was_not_sent_waits_behind_the_turn_that_runs() {
    let host = left_with_messages().await;
    let (session, _left) = joined(&host).await;
    session.send("first".into()).await.unwrap();
    host.model.reply(0).await;
    let second = QueueId::new("queue_2");
    invalid(session.take_queued(&second).await, "a.png");
    let picture = vec![Attachment::new("b.png", PNG.to_vec())];
    let sent = session.send(Input::new("fourth").with_attachments(picture));
    let (sent, unsent) = tokio::join!(sent, session.send_unsent(&second));
    sent.expect("it is queued");
    unsent.expect("it is queued");
    let (unsent, queued) = waiting(&session).await;
    assert_eq!(unsent, ["queue_3"]);
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[1], "queue_2", "the one sent first keeps its place");
    for id in queued.into_iter().map(QueueId::new) {
        session.drop_queued(&id).await.expect("nobody read it");
    }
    assert_eq!(waiting(&session).await.1, Vec::<String>::new());
    host.model.say(0, "done").await;
    soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(host.model.seen.lock().unwrap().len(), 1, "it was not sent");
}

/// Where a model comes from that the session was not started with.
#[derive(Debug)]
struct Switching;

impl Providers for Switching {
    fn resolve(&self, spec: &str) -> Result<(Arc<dyn Provider>, ModelChoice, ReasoningProfile)> {
        let Some((provider, model)) = spec.split_once('/') else {
            return Err(Error::Invalid(format!("there is no model {spec}")));
        };
        let choice = ModelChoice {
            provider: provider.to_owned(),
            model: model.to_owned(),
            api: "messages".to_owned(),
        };
        Ok((Arc::new(Model::default()), choice, thinking()))
    }
}

/// A model that takes an effort.
fn thinking() -> ReasoningProfile {
    ReasoningProfile {
        supported: ["low", "high"].map(|level| level.parse().unwrap()).to_vec(),
        ..ReasoningProfile::default()
    }
}

#[tokio::test]
async fn the_model_and_its_effort_are_the_new_ones_once_the_call_returns() {
    let host = Host::with(Contributed {
        reasoning: thinking(),
        providers: Some(Arc::new(Switching)),
        ..Contributed::default()
    });
    let (session, _left) = joined(&host).await;
    session.send("hello".into()).await.unwrap();
    host.model.say(0, "yes").await;
    soon("the turn ends", session.wait_idle()).await.unwrap();
    let effort = session
        .set_reasoning(Some("high"))
        .await
        .expect("it is one");
    assert_eq!(effort.effort.as_deref(), Some("high"));
    assert_eq!(effort, host.session.reasoning());
    assert_eq!(effort, session.reasoning());
    let theirs = host.session.set_reasoning(Some("vast")).await.unwrap_err();
    let ours = session.set_reasoning(Some("vast")).await.unwrap_err();
    assert_eq!(ours.message(), theirs.message());
    assert_eq!(session.reasoning(), effort, "a refusal changes nothing");

    let now = session
        .set_model("other/big/one")
        .await
        .expect("it is there");
    assert_eq!(now, ModelInfo::new("other", "big/one", "messages"));
    assert_eq!(session.model(), "other/big/one");
    invalid(session.set_model("nowhere").await, "no model nowhere");
    assert_eq!(session.model(), "other/big/one");
}

#[tokio::test]
async fn a_command_of_the_person_runs_in_the_host() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let mut events = session.subscribe(None).await.expect("its events");
    let id = session.run_shell("printf mine").await.expect("it is idle");
    let finished = soon("it ends", async {
        loop {
            if let Some(StreamItem::Event { event, .. }) = events.next().await
                && let EventPayload::ShellFinished { shell_id, .. } = event.payload
            {
                return shell_id;
            }
        }
    })
    .await;
    assert_eq!(finished, id);
    invalid(session.run_shell("  ").await, "no command");
}

#[tokio::test]
async fn background_jobs_are_named_and_stopped_together() {
    let host = Host::start();
    host.jobs.run("4");
    let (session, _left) = joined(&host).await;
    let jobs = session.background().expect("the host has them");
    assert_eq!(jobs.active_ids(), ["4"]);
    host.jobs.run("5");
    eventually("the new one is told", || jobs.active_ids() == ["4", "5"]).await;
    jobs.stop_all().await.expect("they stop");
    assert!(host.jobs.active_ids().is_empty());
    eventually("that is told", || jobs.active_ids().is_empty()).await;

    // Whatever else is done to one is done by a command of the session.
    let folder = Path::new("/");
    assert!(jobs.start("6", &[], folder).await.is_err());
    assert!(jobs.wait("4", None).await.is_err());
    assert!(jobs.wake(BackgroundWake::All).await.is_err());
    assert!(jobs.kill("4").await.is_err());
    assert!(jobs.retry_reap("4").await.is_err());
    assert!(jobs.status("4").await.is_none());
    assert!(jobs.unverified().is_empty());
    jobs.set_wake_listener(None);
    jobs.set_log_cap(1);
}

/// What the session behind the host answers is what a remote one does, refusals too.
#[tokio::test]
async fn the_rest_is_answered_by_the_session_itself() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let theirs = &host.session;
    assert_eq!(
        session.system_prompt().await.unwrap(),
        theirs.system_prompt().await.unwrap()
    );
    let context = session.context_use().await.expect("it is asked for");
    assert_eq!(context, theirs.context_use().await.unwrap());
    assert_eq!((context.used, context.window), (Some(1234), Some(200_000)));
    // The parts add up to what the provider counted, with what commands printed on its own.
    let sum: u64 = context.parts.iter().map(|part| part.tokens).sum();
    assert_eq!(sum, 1234, "{:?}", context.parts);
    let [.., mcp, said, output] = context.parts.as_slice() else {
        panic!("{:?}", context.parts);
    };
    assert_eq!((mcp.name.as_str(), mcp.tokens), ("MCP servers", 5));
    assert_eq!(said.name, "Conversation");
    assert_eq!(
        (output.name.as_str(), output.tokens),
        ("Command output", 10)
    );
    session
        .rename("Another name")
        .await
        .expect("it is passed on");
    assert_eq!(*host.names.lock().unwrap(), ["Another name"]);

    let approval = ApprovalId::new("apr_9");
    let decision = ApprovalDecision::AllowOnce;
    assert_eq!(
        session
            .resolve_approval(&approval, decision)
            .await
            .unwrap_err()
            .message(),
        theirs
            .resolve_approval(&approval, decision)
            .await
            .unwrap_err()
            .message(),
    );
    let question = QuestionId::new("q_9");
    let reply = QuestionReply::Declined;
    assert_eq!(
        session
            .resolve_question(&question, reply.clone())
            .await
            .unwrap_err()
            .message(),
        theirs
            .resolve_question(&question, reply)
            .await
            .unwrap_err()
            .message(),
    );
    assert_eq!(
        session.reload().await.unwrap_err().message(),
        theirs.reload().await.unwrap_err().message(),
    );
    invalid(
        session.spawn(ChildSpec::new("work")).await.map(drop),
        "cannot start",
    );
}

#[tokio::test]
async fn stopping_ends_the_session_and_gives_its_last_events() {
    let host = Host::start();
    let (session, left) = joined(&host).await;
    session.send("go".into()).await.unwrap();
    host.model.reply(0).await;
    let events = session.subscribe(Some(0)).await.unwrap();
    soon("it stops", session.stop()).await.expect("it ends");
    assert_eq!(soon("it is let go", left).await.unwrap(), Left::Ended);
    let rest: Vec<StreamItem> = soon("the stream ends", events.collect()).await;
    let told: Vec<u64> = rest
        .iter()
        .filter_map(|item| match item {
            StreamItem::Event { event, .. } => event.seq(),
            _ => None,
        })
        .collect();
    assert_eq!(told, host.logged());
    assert!(session.activity().ended);
    assert!(!session.activity().busy);
    let over = soon("it answers", session.wait_idle()).await.unwrap_err();
    assert!(over.message().contains("no longer running"), "{over}");
    soon("it answers", session.stop())
        .await
        .expect("it is over already");
    soon("it answers", session.leave())
        .await
        .expect("there is nothing to leave");
}

#[tokio::test]
async fn a_session_is_waited_for_until_it_is_finished() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let nothing = soon("it is known", session.until_finished()).await;
    assert_eq!(nothing, Waited::Finished(None), "nothing has run");

    let first = session.send("go".into()).await.unwrap();
    let second = session.send("and again".into()).await.unwrap();
    assert!(session.until_finished().now_or_never().is_none());
    host.model.say(0, "one").await;
    // The message behind it is still to be answered.
    let finished = {
        let waited = session.until_finished();
        futures::pin_mut!(waited);
        host.model.reply(1).await;
        assert!(waited.as_mut().now_or_never().is_none());
        host.model.say(1, "two").await;
        soon("it is finished", waited).await
    };
    assert_eq!(finished, Waited::Finished(Some(second)));
    assert_ne!(finished, Waited::Finished(Some(first)));
}

/// Whoever waits is told the end of a session apart from the end of its host.
#[tokio::test]
async fn a_wait_ends_with_the_session_and_with_its_host() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.send("go".into()).await.unwrap();
    let (other, _left) = joined(&host).await;
    let (waited, stopped) = tokio::join!(
        soon("the wait ends", session.until_finished()),
        soon("it ends", other.stop()),
    );
    stopped.expect("it ends");
    assert_ne!(waited, Waited::Lost, "it was ended");
    let again = soon("it is known", session.until_finished()).await;
    assert_eq!(again, Waited::Ended);

    let lost = Mute::lose(None, |session| async move {
        match session.until_finished().await {
            Waited::Lost => Err::<(), _>(Error::Other("it was lost".to_owned())),
            _ => Ok(()),
        }
    });
    assert_eq!(lost.await.message(), "it was lost");
}

#[tokio::test]
async fn a_session_that_another_client_ends_is_over_for_all() {
    let host = Host::start();
    let (one, _left) = joined(&host).await;
    let (two, _left) = joined(&host).await;
    let events = two.subscribe(None).await.unwrap();
    one.stop().await.expect("it ends");
    let _rest: Vec<StreamItem> = soon("the stream ends", events.collect()).await;
    eventually("it is told", || two.activity().ended).await;
}

#[tokio::test]
async fn a_client_that_leaves_ends_nothing() {
    let host = Host::start();
    let (session, left) = joined(&host).await;
    session.send("go".into()).await.unwrap();
    let events = session.subscribe(None).await.unwrap();
    soon("it leaves", session.leave())
        .await
        .expect("it is let go");
    assert_eq!(soon("it is gone", left).await.unwrap(), Left::Deliberately);
    let _rest: Vec<StreamItem> = soon("the stream ends", events.collect()).await;
    assert!(host.session.activity().busy, "the turn goes on");
}

/// A command in the host can end the session that a surface is about to leave.
#[tokio::test]
async fn leaving_a_session_that_ends_meanwhile_is_no_error() {
    let (mut host, session) = Scripted::join().await;
    let leaving = Arc::clone(&session);
    let leaving = tokio::spawn(async move { leaving.leave().await });
    host.asked("leave").await;
    drop(host);
    let left = soon("it answers", leaving).await.unwrap();
    left.expect("there is nothing left to leave");
    assert!(!session.was_let_go(), "nobody said that it goes on");
}

/// Whatever ends the surface closes the connection, and what still reads its events is
/// told that there are no more.
#[tokio::test]
async fn a_session_nobody_holds_any_more_closes_its_connection() {
    let host = Host::start();
    let (session, left) = joined(&host).await;
    let events = session.subscribe(None).await.unwrap();
    drop(session);
    assert_eq!(soon("it is gone", left).await.unwrap(), Left::Lost);
    let _rest: Vec<StreamItem> = soon("the stream ends", events.collect()).await;
    assert!(!host.session.activity().ended);
}

/// A host that greets a client, gives it a page of a longer session, and answers nothing
/// after that.
struct Mute {
    read: tokio::task::JoinHandle<()>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Mute {
    async fn join() -> (Self, Arc<RemoteSession>) {
        let (near, far) = tokio::io::duplex(64 * 1024);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&calls);
        // The log starts before the page that is given of it.
        let warning = CommittedPayload::Warning {
            code: "test".to_owned(),
            message: "something".to_owned(),
            hint: None,
        };
        let newest = Event::committed(5, "1970-01-01T00:00:00.000Z", warning);
        let moment = Moment::new(HistoryPage::new(vec![newest], true), 5);
        let read = tokio::spawn(async move {
            let mut far = BufReader::new(far);
            loop {
                let mut line = String::new();
                if far.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let call: serde_json::Value = serde_json::from_str(&line).unwrap();
                let method = call["method"].as_str().unwrap().to_owned();
                let answer = match method.as_str() {
                    "hello" => serde_json::json!({
                        "protocol": 10, "version": "1.2.3", "session_id": "sess_mute",
                        "running": {"turn": false, "queued": 0, "jobs": 0},
                    }),
                    "open" => serde_json::to_value(&moment).unwrap(),
                    _ => {
                        heard.lock().unwrap().push(method);
                        continue;
                    }
                };
                let state = serde_json::json!({
                    "jsonrpc": "2.0", "method": "state",
                    "params": {"activity": {"phase": "working"}},
                });
                let answer = serde_json::json!({
                    "jsonrpc": "2.0", "id": call["id"], "result": answer,
                });
                far.write_all(format!("{state}\n{answer}\n").as_bytes())
                    .await
                    .unwrap();
            }
        });
        let connected = Client::over(near, Hello::new(ClientKind::Surface, "1.2.3"))
            .await
            .expect("it is greeted");
        let session = RemoteSession::join(connected).await.expect("it is joined");
        (Self { read, calls }, session)
    }

    /// Start `work`, take the host away once it has been asked for `method`, and say what
    /// came of `work`. A wait that asks the host for nothing has no method.
    async fn lose<T, F>(method: Option<&str>, work: impl FnOnce(Arc<RemoteSession>) -> F) -> Error
    where
        F: Future<Output = Result<T>>,
    {
        let (host, session) = Self::join().await;
        let work = work(session);
        futures::pin_mut!(work);
        let asked = async {
            while !host
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|call| Some(call.as_str()) == method)
            {
                if method.is_none() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::select! {
            biased;
            _ = &mut work => panic!("{method:?} was not waited for"),
            () = asked => {}
        }
        host.read.abort();
        match soon("the wait ends", work).await {
            Err(error) => error,
            Ok(_) => panic!("{method:?} came to something without a host"),
        }
    }
}

#[tokio::test]
async fn whatever_waits_for_a_host_that_is_lost_ends_with_an_error() {
    macro_rules! lost {
        ($($method:expr, $session:ident => $call:expr;)+) => {
            $({
                let lost = Mute::lose($method, |$session| async move { $call.await }).await;
                assert!(lost.message().contains("was lost"), "{}: {lost}", stringify!($call));
            })+
        };
    }
    lost! {
        None, s => s.wait_idle();
        Some("send"), s => s.send("go".into());
        Some("send"), s => s.ask("go");
        Some("attachment"), s => s.send(Input::new("look").with_attachments(vec![
            Attachment::new("a.png", PNG.to_vec()),
        ]));
        Some("steer"), s => s.steer("go".into());
        Some("queue.drop"), s => s.drop_queued(&QueueId::new("queue_1"));
        Some("queue.send"), s => s.send_unsent(&QueueId::new("queue_1"));
        Some("queue.take"), s => s.take_queued(&QueueId::new("queue_1"));
        Some("interrupt"), s => s.interrupt();
        Some("interrupt"), s => s.background().unwrap().stop_all();
        Some("shell"), s => s.run_shell("true");
        Some("set"), s => s.set_model("a/b");
        Some("set"), s => s.set_reasoning(None);
        Some("set"), s => s.rename("x");
        Some("reload"), s => s.reload();
        Some("answer"), s => s.resolve_approval(&ApprovalId::new("a"), ApprovalDecision::Deny);
        Some("answer"), s => s.resolve_question(&QuestionId::new("q"), QuestionReply::Declined);
        Some("answer"), s => s.resolve_permission(&"p".into(), PermissionAnswer::Once);
        Some("answer"), s => s.resolve_permission_always(
            &"p".into(),
            Vec::new(),
            std::future::ready(Ok(())).boxed(),
        );
        Some("set"), s => s.set_permission_mode(PermissionMode::All);
        Some("data"), s => s.system_prompt();
        Some("context.use"), s => s.context_use();
        Some("history"), s => s.history(9, 1);
        Some("history"), s => s.snapshot();
        Some("history"), s => s.subscribe(Some(0));
        Some("history"), s => s.watch(WatchFrom::After(1));
        Some("stop"), s => s.stop();
    }
}

#[tokio::test]
async fn a_surface_knows_how_many_show_the_session() {
    let host = Host::start();
    assert_eq!(host.session.activity().surfaces, None, "it needs this one");
    let (first, _) = joined(&host).await;
    assert_eq!(first.activity().surfaces, Some(1));
    let (second, serving) = joined(&host).await;
    eventually("it is told", || first.activity().surfaces == Some(2)).await;
    assert_eq!(second.activity().surfaces, Some(2));
    second.leave().await.expect("it leaves");
    assert_eq!(serving.await.unwrap(), Left::Deliberately);
    eventually("it is told", || first.activity().surfaces == Some(1)).await;
}

/// How the connection ends says nothing of a session that was let go of.
#[tokio::test]
async fn a_session_that_was_let_go_has_ended_only_if_it_does_not_go_on() {
    let host = Host::start();
    let (left, serving) = joined(&host).await;
    left.leave().await.expect("it leaves");
    assert_eq!(
        soon("the host sees it go", serving).await.unwrap(),
        Left::Deliberately
    );
    soon("its connection is over", async {
        while left.interrupt().await.is_ok() {}
    })
    .await;
    assert!(!left.activity().ended);

    for goes_on in [true, false] {
        let (lost, serving) = joined(&host).await;
        lost.hang_up(goes_on);
        assert_eq!(lost.activity().ended, !goes_on);
        let how = soon("the host sees it go", serving).await.unwrap();
        assert_eq!(how, Left::Lost);
        assert_eq!(lost.activity().ended, !goes_on);
    }
    assert!(!host.session.activity().ended);

    // One that is lost, and that nobody let go of, is over for its surface.
    let (surface, _) = joined(&host).await;
    host.closer()
        .close(EndReason::Completed)
        .await
        .expect("it ends");
    eventually("it is told", || surface.activity().ended).await;
    surface.leave().await.expect("there is nothing to leave");
    assert!(surface.activity().ended);
}

/// Its process was killed, so nothing goes on, whatever a surface that is lost would leave
/// it to.
#[tokio::test]
async fn a_session_whose_host_is_lost_does_not_go_on_when_it_is_let_go() {
    let host = Host::start();
    let (surface, serving) = joined(&host).await;
    serving.abort();
    soon("the connection is lost", async {
        while surface.interrupt().await.is_ok() {}
    })
    .await;
    surface.hang_up(true);
    assert!(surface.activity().ended);
}
