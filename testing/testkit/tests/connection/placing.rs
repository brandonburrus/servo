//! Where a hosted session goes on: a client asks before its first message, and whatever
//! anybody sends meanwhile is done by the session that is left, once.

use std::sync::atomic::AtomicUsize;

use servo_agent_core::connection::{Asker, Goes, Placing};
use servo_agent_core::{BlobStore as _, FirstNames};
use servo_agent_plugin_sdk::protocol::connection::{Place, SendUnsent, Settled};
use servo_agent_plugin_sdk::{EmptyResult, StoredSession, mention_block};
use tokio::sync::{Notify, Semaphore};

#[path = "placing/following.rs"]
mod following;
#[path = "placing/racing.rs"]
mod racing;

use super::names::{one, said};
use super::remote::eventually;
use super::*;

const NEW: &str = "sess_worktree";

/// Settles a session as the test says, once it is let go on.
struct Mover {
    goes: Mutex<Vec<Result<Goes>>>,
    /// How often it was asked.
    asked: AtomicUsize,
    go: Semaphore,
}

impl Mover {
    fn asked(&self) -> usize {
        self.asked.load(Ordering::Relaxed)
    }

    fn go(&self) {
        self.go.add_permits(1);
    }
}

#[async_trait]
impl Placing for Mover {
    async fn place(&self, _: &Arc<dyn SessionHandle>, asker: &Asker) -> Result<Goes> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.go.acquire().await.expect("it is open").forget();
        if asker.is_gone() {
            return Err(Error::Other("nobody waits for it".to_owned()));
        }
        self.goes.lock().unwrap().remove(0)
    }
}

/// A session, the one that is to take its place, and what moves it.
struct Two {
    old: Host,
    new: Host,
    mover: Arc<Mover>,
}

impl Two {
    fn new() -> Self {
        Self::with(Contributed::default(), Contributed::default())
    }

    /// `goes` are the answers before the one that moves it.
    fn after(goes: Vec<Result<Goes>>) -> Self {
        let two = Self::new();
        two.mover.goes.lock().unwrap().splice(0..0, goes);
        two
    }

    fn with(old: Contributed, new: Contributed) -> Self {
        let mut old = Host::with(old);
        let first = FirstNames {
            session: old.session.id(),
            folder: old.cwd.to_path_buf(),
            protected: Vec::new(),
            commands: Vec::new(),
        };
        let new = Host::with(Contributed {
            id: Some(NEW),
            first: Some(first),
            ..new
        });
        let goes = Goes::To {
            server: new.server.clone(),
            note: "in a worktree".to_owned(),
            warnings: vec![Warning::new("it is not trusted", "trust it")],
        };
        let mover = Arc::new(Mover {
            goes: Mutex::new(vec![Ok(goes)]),
            asked: AtomicUsize::new(0),
            go: Semaphore::new(0),
        });
        old.server = old.server.placed_by(Arc::clone(&mover) as Arc<dyn Placing>);
        Self { old, new, mover }
    }

    /// Whether the first session was sent anything.
    fn old_is_untouched(&self) -> bool {
        self.old.sink.committed().is_empty() && !self.old.session.activity().busy
    }

    /// Have `asks` settle where the session goes on, up to where that is under way.
    async fn placing(&self, asks: &Surface) -> JoinHandle<Result<Settled>> {
        let before = self.mover.asked();
        let settled = calling(asks, Place::default());
        eventually("it is being settled", || self.mover.asked() > before).await;
        settled
    }
}

/// Call the host from a task of its own, and let the call arrive.
fn calling<C: servo_agent_plugin_sdk::protocol::connection::Call>(
    surface: &Surface,
    call: C,
) -> JoinHandle<Result<C::Reply>> {
    let client = surface.client.clone();
    tokio::spawn(async move { client.call(call).await })
}

/// Long enough for whatever could be done to have been done.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

async fn answered<T>(call: JoinHandle<Result<T>>) -> Result<T> {
    soon("it is answered", call).await.expect("it ran")
}

fn moved() -> Settled {
    use servo_agent_plugin_sdk::protocol::connection::Moved;
    let moved =
        Moved::new(NEW.into()).with_warnings(vec![Warning::new("it is not trusted", "trust it")]);
    Settled::default()
        .with_note(Some("in a worktree".to_owned()))
        .with_moved(Some(moved))
}

/// `settled` without the folder, which is another in each test.
fn without_folder(settled: Settled, new: &Host) -> Settled {
    let moved = settled.moved.clone().map(|moved| {
        assert_eq!(moved.cwd.as_deref(), Some(&*new.cwd));
        moved.with_cwd(None)
    });
    settled.with_moved(moved)
}

/// The messages that were read, in order.
fn read(host: &Host) -> Vec<String> {
    said(&host.sink.committed())
}

#[tokio::test]
async fn what_others_send_while_a_session_moves_is_done_by_the_one_that_takes_its_place() {
    let two = Two::new();
    let (asks, other) = (two.old.join().await, two.old.join().await);
    let settled = two.placing(&asks).await;
    let named = calling(&other, Set::Name("tidy the shed".to_owned()));
    let first = calling(&other, SendInput::new("one"));
    let second = calling(&other, SteerInput::new("two"));
    settle().await;
    assert!(two.old_is_untouched());
    assert!(!(named.is_finished() || first.is_finished() || second.is_finished()));

    two.mover.go();
    let settled = answered(settled).await.expect("it is settled");
    assert_eq!(without_folder(settled, &two.new), moved());
    answered(named).await.expect("it is named");
    answered(first).await.expect("it is sent");
    answered(second).await.expect("it is sent");
    two.new.model.say(0, "done").await;
    two.new.model.say(1, "done").await;
    soon("both are read", async {
        while read(&two.new).len() < 2 {
            settle().await;
        }
    })
    .await;
    assert_eq!(read(&two.new), ["one", "two"]);
    assert_eq!(*two.new.names.lock().unwrap(), ["tidy the shed"]);
    assert!(two.old.names.lock().unwrap().is_empty());
    assert!(two.old_is_untouched());

    // Asked again, by whomever, it says the same.
    let again = other.client.call(Place::default()).await;
    assert_eq!(
        without_folder(again.expect("it is settled"), &two.new),
        moved()
    );
    assert_eq!(two.mover.asked(), 1);
}

#[tokio::test]
async fn a_command_that_is_run_while_a_session_moves_runs_in_the_one_that_takes_its_place() {
    let doing = |said: &'static str| {
        let command = Doing::new(move |services, session| {
            async move {
                services.print(&format!("{said} {}", session.id()));
                Ok(())
            }
            .boxed()
        });
        let commands = vec![Arc::new(SlashCommandEntry::ordinary(Arc::new(command)))];
        Contributed {
            commands,
            ..Contributed::default()
        }
    };
    let two = Two::with(doing("old"), doing("new"));
    let (asks, mut other) = (two.old.join().await, two.old.join().await);
    let settled = two.placing(&asks).await;
    let ran = other.run();
    let shell = calling(&other, RunShell::new("true"));
    settle().await;
    assert!(!ran.is_finished() && !shell.is_finished());
    two.mover.go();
    answered(settled).await.expect("it is settled");
    assert_eq!(answered(ran).await.unwrap(), SlashOutcome::Done);
    answered(shell).await.expect("it runs");
    let printed = match other.next().await {
        Some(HostSaid::Print(printed)) => printed.text,
        other => panic!("not what it printed: {other:?}"),
    };
    assert_eq!(printed, format!("new {NEW}"));
    assert!(two.old_is_untouched());
    let ran_in = |event: &Event| matches!(event.payload, EventPayload::ShellStarted { .. });
    assert!(two.new.sink.committed().iter().any(ran_in));
}

/// Every client is told, also one that comes when the session has moved already.
#[tokio::test]
async fn every_client_is_sent_to_the_session_that_is_left() {
    let two = Two::new();
    let (asks, mut watches) = (two.old.join().await, two.old.join().await);
    let settled = two.placing(&asks).await;
    let mut arrives = two.old.join().await;
    two.mover.go();
    answered(settled).await.expect("it is settled");
    let mut late = two.old.join().await;
    for surface in [&mut watches, &mut arrives, &mut late] {
        let Some(HostSaid::Moved(to, answering)) = surface.next().await else {
            panic!("it is not told");
        };
        assert_eq!(to, SwitchTo::Stored(StoredSession::new(NEW)));
        answering.answer(&Switched::new(NEW.into()));
        // What it still says here goes on there.
        surface.send("late").await;
    }
    assert!(two.old_is_untouched());
    let stopped = late.client.call(Stop::default()).await;
    stopped.expect("it ends");
    assert!(two.new.session.activity().ended);
    assert!(!two.old.session.activity().ended);
}

#[tokio::test]
async fn a_session_that_stays_says_why_once_and_goes_on() {
    let two = Two::after(vec![Ok(Goes::Nowhere(Some("no commit yet".to_owned())))]);
    let (asks, other) = (two.old.join().await, two.old.join().await);
    let settled = two.placing(&asks).await;
    let sent = calling(&other, SendInput::new("one"));
    let also = calling(&other, Place::default());
    settle().await;
    assert!(two.old_is_untouched());
    two.mover.go();
    let note = Settled::default().with_note(Some("no commit yet".to_owned()));
    assert_eq!(answered(settled).await.unwrap(), note);
    assert_eq!(answered(also).await.unwrap(), Settled::default());
    answered(sent).await.expect("it is sent");
    two.old.model.say(0, "done").await;
    assert_eq!(two.mover.asked(), 1);
    assert_eq!(read(&two.old), ["one"]);
}

/// Without anything that moves it, a session stays.
#[tokio::test]
async fn a_session_that_nothing_moves_stays() {
    let host = Host::start();
    let surface = host.join().await;
    let settled = surface.client.call(Place::default()).await;
    assert_eq!(settled.unwrap(), Settled::default());
}

#[tokio::test]
async fn a_session_that_is_at_work_is_not_asked_about() {
    let two = Two::new();
    let (first, second) = (two.old.join().await, two.old.join().await);
    first.send("one").await;
    let settled = second.client.call(Place::default()).await;
    assert_eq!(settled.unwrap(), Settled::default());
    assert_eq!(two.mover.asked(), 0);
}

#[tokio::test]
async fn a_move_that_fails_is_told_and_tried_again() {
    let two = Two::after(vec![Err(Error::Other("git failed".to_owned()))]);
    let asks = two.old.join().await;
    let settled = two.placing(&asks).await;
    let named = calling(&asks, Set::Name("tidy the shed".to_owned()));
    two.mover.go();
    let failed = answered(settled).await.expect_err("it did not move");
    assert!(failed.to_string().contains("git failed"), "{failed}");
    answered(named).await.expect("it goes on where it is");
    assert_eq!(*two.old.names.lock().unwrap(), ["tidy the shed"]);

    two.mover.go();
    let settled = asks.client.call(Place::default()).await.expect("it moves");
    assert_eq!(without_folder(settled, &two.new), moved());
}

/// What was made for it is taken away, and the next one that asks is asked for again.
#[tokio::test]
async fn a_client_that_leaves_while_a_session_moves_leaves_it_where_it_is() {
    let two = Two::new();
    let (asks, other) = (two.old.join().await, two.old.join().await);
    let settled = two.placing(&asks).await;
    let next = calling(&other, Place::default());
    settled.abort();
    drop(asks);
    settle().await;
    assert_eq!(two.mover.asked(), 1, "one at a time");
    two.mover.go();
    eventually("the other one is asked for", || two.mover.asked() == 2).await;
    two.mover.go();
    let settled = answered(next).await.expect("it moves");
    assert_eq!(without_folder(settled, &two.new), moved());
}

#[tokio::test]
async fn a_session_that_is_stopped_while_it_moves_ends() {
    let two = Two::new();
    let (asks, other) = (two.old.join().await, two.old.join().await);
    let settled = two.placing(&asks).await;
    let stopped = calling(&other, Stop::default());
    settle().await;
    two.mover.go();
    answered(settled).await.expect_err("it is not moved");
    let _: EmptyResult = answered(stopped).await.expect("it ends");
    assert!(two.old.session.activity().ended);
    assert!(!two.new.session.activity().ended);
    assert!(two.new.sink.committed().is_empty());
}

/// A command that does something could change what goes along, so it is waited for. One
/// that waits for its person could take for ever, and is over as if they had backed out.
#[tokio::test]
async fn a_command_at_work_is_waited_for_and_one_that_asks_is_let_go() {
    let go = Arc::new(Notify::new());
    let work = Arc::clone(&go);
    let picks = Doing::new(move |services, session| {
        let work = Arc::clone(&work);
        async move {
            let picked = services.pick("which?", vec![PickItem::new("a")]).await?;
            services.print(&format!("{picked:?}"));
            work.notified().await;
            session.rename("by the command").await
        }
        .boxed()
    });
    let commands = vec![Arc::new(SlashCommandEntry::ordinary(Arc::new(picks)))];
    let old = Contributed {
        commands,
        ..Contributed::default()
    };
    let two = Two::with(old, Contributed::default());
    let (asks, mut runs) = (two.old.join().await, two.old.join().await);
    let mut ran = runs.run();
    let Some(HostSaid::Pick(_, answering)) = runs.next().await else {
        panic!("nothing is asked");
    };
    // It is asked for while the command waits for the person, who then answers.
    let settled = two.placing(&asks).await;
    answering.answer(&PickResult::new(Some(0)));
    settle().await;
    assert!(!ran.is_finished());
    two.mover.go();
    answered(settled).await.expect("it moved");
    let Some(HostSaid::Print(printed)) = runs.next().await else {
        panic!("the command does not go on");
    };
    assert_eq!(
        printed.text, "None",
        "nothing is done to the one it is over with"
    );
    go.notify_one();
    assert_eq!(answered(ran).await.unwrap(), SlashOutcome::Done);

    // The same command at work keeps the session where it is until it is done.
    let two = {
        let work = Arc::clone(&go);
        let works = Doing::new(move |services, session| {
            let work = Arc::clone(&work);
            async move {
                services.print("at work");
                work.notified().await;
                session.rename("by the command").await
            }
            .boxed()
        });
        let commands = vec![Arc::new(SlashCommandEntry::ordinary(Arc::new(works)))];
        let old = Contributed {
            commands,
            ..Contributed::default()
        };
        Two::with(old, Contributed::default())
    };
    let (asks, mut runs) = (two.old.join().await, two.old.join().await);
    ran = runs.run();
    assert!(matches!(runs.next().await, Some(HostSaid::Print(_))));
    let settled = calling(&asks, Place::default());
    settle().await;
    assert_eq!(two.mover.asked(), 0);
    go.notify_one();
    answered(ran).await.expect("it ran");
    two.mover.go();
    answered(settled).await.expect("it moved");
    assert_eq!(*two.old.names.lock().unwrap(), ["by the command"]);
}

/// As the task of a detached run is, and what a plugin or a job starts.
async fn at_work_by_itself(host: &Host) {
    let sent = host.session.send("go".into()).await;
    sent.expect("it is taken");
    host.model.reply(0).await;
}

/// The setting is made once the turn is over, and until then it holds the session where it is.
#[tokio::test]
async fn nobody_waits_behind_a_setting_that_waits_for_a_turn() {
    let two = Two::new();
    let (asks, other) = (two.old.join().await, two.old.join().await);
    at_work_by_itself(&two.old).await;
    let set = calling(&other, Set::Model("test/other".to_owned()));
    settle().await;
    let settled = calling(&asks, Place::default());
    settle().await;
    let steered = calling(&asks, SteerInput::new("and this"));
    let steered = answered(steered).await.expect("the turn reads it");
    assert_eq!(steered.delivery, DeliveryKind::Steered);
    assert_eq!(answered(settled).await.unwrap(), Settled::default());
    assert!(!set.is_finished(), "the turn runs");
    let interrupted = calling(&asks, Interrupt::default());
    answered(interrupted).await.expect("it stops");
    // What the turn did not read is a turn of its own.
    two.old.model.say(1, "done").await;
    let last = soon("the turn ends", two.old.session.wait_idle()).await;
    assert_eq!(last.unwrap().text, "done");
    let _ = answered(set).await;
    assert_eq!(read(&two.old), ["go", "and this"]);
    assert_eq!(two.mover.asked(), 0);
}

/// A command can be at work for as long as it likes, and whoever asks where the session goes
/// on waits for it. Nobody else does, and nobody at all once a turn has started.
#[tokio::test]
async fn nobody_else_waits_for_a_command_that_a_move_waits_for() {
    let go = Arc::new(Notify::new());
    let work = Arc::clone(&go);
    let works = Doing::new(move |services, _| {
        let work = Arc::clone(&work);
        async move {
            services.print("at work");
            work.notified().await;
            Ok(())
        }
        .boxed()
    });
    let commands = vec![Arc::new(SlashCommandEntry::ordinary(Arc::new(works)))];
    let old = Contributed {
        commands,
        ..Contributed::default()
    };
    let two = Two::with(old, Contributed::default());
    let (asks, mut runs) = (two.old.join().await, two.old.join().await);
    let ran = runs.run();
    assert!(matches!(runs.next().await, Some(HostSaid::Print(_))));
    let settled = calling(&asks, Place::default());
    settle().await;
    let named = calling(&runs, Set::Name("tidy the shed".to_owned()));
    answered(named).await.expect("it is named");
    let interrupted = calling(&runs, Interrupt::default());
    answered(interrupted).await.expect("idle is no error");
    assert!(!settled.is_finished());

    at_work_by_itself(&two.old).await;
    assert_eq!(answered(settled).await.unwrap(), Settled::default());
    let interrupted = calling(&asks, Interrupt::default());
    answered(interrupted).await.expect("it stops");
    let last = soon("the turn ends", two.old.session.wait_idle()).await;
    assert_eq!(last.unwrap().reason, TurnReason::Interrupted);
    assert!(!ran.is_finished());
    go.notify_one();
    answered(ran).await.expect("it ran");
    assert_eq!(two.mover.asked(), 0);
}

/// Like any other message, one that was left from before begins the session.
#[tokio::test]
async fn a_session_that_was_sent_what_was_left_stays() {
    let two = Two::new();
    let mut host = left_with_messages().await;
    host.server = host.server.placed_by(Arc::clone(&two.mover) as _);
    let surface = host.join().await;
    let sent = SendUnsent::new(QueueId::new("queue_3"));
    surface.client.call(sent).await.expect("it is sent");
    host.model.say(0, "done").await;
    let ended = soon("the turn ends", host.session.wait_idle()).await;
    ended.expect("it went well");
    let settled = answered(calling(&surface, Place::default())).await;
    assert_eq!(settled.unwrap(), Settled::default());
    assert_eq!(two.mover.asked(), 0);
}

/// An interrupt reaches what was forwarded.
#[tokio::test]
async fn an_interrupt_on_the_session_that_moved_stops_the_one_that_took_its_place() {
    let two = Two::new();
    let asks = two.old.join().await;
    two.mover.go();
    let settled = asks.client.call(Place::default()).await;
    settled.expect("it moves");
    asks.send("one").await;
    eventually("it is at work", || two.new.session.activity().busy).await;
    let interrupted = asks.client.call(Interrupt::default()).await;
    interrupted.expect("it stops");
    let last = soon("the turn ends", two.new.session.wait_idle()).await;
    assert_eq!(last.unwrap().reason, TurnReason::Interrupted);
}

/// The person typed the name where the file was not committed.
#[tokio::test]
async fn what_a_message_names_is_read_where_it_was_typed() {
    let two = Two::new();
    std::fs::write(two.old.cwd.join("a.txt"), "not committed").unwrap();
    std::fs::write(two.new.cwd.join("a.txt"), "committed").unwrap();
    let asks = two.old.join().await;
    two.mover.go();
    let settled = asks.client.call(Place::default()).await;
    settled.expect("it moves");

    let look = |at: &str| {
        let text = format!("{at} @a.txt");
        let name = text.len() - 6..text.len();
        SendInput::new(text).with_expand(one(name))
    };
    let (new, other) = (two.new.join().await, two.new.join().await);
    // It says that the next one was typed there. Somebody else's was not.
    let from = Place::default().with_from(Some(two.old.session.id()));
    new.client.call(from).await.expect("it stays");
    other.client.call(look("one")).await.expect("it is sent");
    new.client.call(look("two")).await.expect("it is sent");
    new.client.call(look("three")).await.expect("it is sent");
    // What arrives by way of the first session was typed there.
    asks.client.call(look("four")).await.expect("it is sent");
    // One that this session did not take the place of has no folder here.
    let from = Place::default().with_from(Some("sess_other".into()));
    new.client.call(from).await.expect("it stays");
    new.client.call(look("five")).await.expect("it is sent");
    for turn in 0..5 {
        two.new.model.say(turn, "done").await;
    }
    eventually("all are read", || read(&two.new).len() == 5).await;
    let with = |at: &str, body: &str| format!("{at} @a.txt{}", mention_block("a.txt", body));
    assert_eq!(
        read(&two.new),
        [
            with("one", "committed"),
            with("two", "not committed"),
            with("three", "committed"),
            with("four", "not committed"),
            with("five", "committed"),
        ]
    );
}

/// The files of a message were uploaded to the first session.
#[tokio::test]
async fn a_file_that_was_uploaded_goes_along_with_its_message() {
    let two = Two::new();
    let (asks, other) = (two.old.join().await, two.old.join().await);
    let file = Attach::new("a.png", STANDARD.encode(b"\x89PNG\r\n\x1a\nrest"));
    let file = other.client.call(file).await.expect("it is kept");
    let settled = two.placing(&asks).await;
    let look = SendInput::new("look").with_attachments(vec![file.attachment_id]);
    let sent = calling(&other, look);
    settle().await;
    two.mover.go();
    answered(settled).await.expect("it moved");
    answered(sent).await.expect("it is sent");
    let stored = two.new.sink.committed().iter().find_map(|event| {
        let EventPayload::UserMessage { content, .. } = &event.payload else {
            return None;
        };
        content.iter().find_map(|part| match part {
            servo_agent_plugin_sdk::ContentPart::Image { blob, .. } => Some(blob.clone()),
            _ => None,
        })
    });
    let stored = stored.expect("the message has a file");
    two.new.blobs.read(&stored).expect("it is kept there");
    two.old.blobs.read(&stored).expect_err("and not here");
}

/// A listener ends the first session, and nobody is left waiting at its socket.
#[cfg(unix)]
#[tokio::test]
async fn a_socket_goes_with_the_session_that_moved() {
    let two = Two::new();
    let path = socket_path();
    let listener = two.old.server.listen(&path).expect("it listens");
    let serving = tokio::spawn(listener.serve());
    let connect = || async {
        let hello = Hello::new(ClientKind::Surface, "1.2.3");
        let connected = Client::connect(&path, hello).await.expect("it connects");
        let Connected::Ready {
            client, from_host, ..
        } = connected
        else {
            panic!("both ends are this build");
        };
        (client, from_host)
    };
    let ((asks, _said), (stays, mut said)) = (connect().await, connect().await);
    two.mover.go();
    asks.call(Place::default()).await.expect("it moves");
    asks.call(Leave::default()).await.expect("it leaves");
    // The other one is given time to go, and is then told that this session is over.
    let mut state = State::default();
    soon("it is told", async {
        while let Some(said) = said.next().await {
            if let HostSaid::State(change) = said {
                state.merge(*change);
            }
        }
    })
    .await;
    assert_eq!(Surface::phase(&state), Some(Phase::Ended));
    drop(stays);
    soon("the listener is done", serving).await.expect("it ran");
    assert!(two.old.session.activity().ended);
    assert!(!two.new.session.activity().ended);
    assert!(!path.exists());
}

/// Whoever waits for an answer from the session that is left gets it, however long the
/// first one is over.
#[cfg(unix)]
#[tokio::test]
async fn a_call_that_was_passed_on_is_answered_after_the_first_session_is_over() {
    let two = Two::new();
    let path = socket_path();
    let listener = two.old.server.listen(&path).expect("it listens");
    let serving = tokio::spawn(listener.serve());
    let hello = Hello::new(ClientKind::Surface, "1.2.3");
    let connected = Client::connect(&path, hello).await.expect("it connects");
    let Connected::Ready {
        client, from_host, ..
    } = connected
    else {
        panic!("both ends are this build");
    };
    let locked = two.new.model.key.lock().await;
    two.mover.go();
    client.call(Place::default()).await.expect("it moves");
    let sending = {
        let client = client.clone();
        tokio::spawn(async move { client.call(SendInput::new("one")).await })
    };
    let over = || two.old.session.activity().ended && !path.exists();
    eventually("the first session is over", over).await;
    settle().await;
    assert!(!sending.is_finished());
    drop(locked);
    answered(sending).await.expect("it is sent");
    two.new.model.say(0, "done").await;
    eventually("it is read", || read(&two.new) == ["one"]).await;
    drop((client, from_host));
    soon("the listener is done", serving).await.expect("it ran");
}
