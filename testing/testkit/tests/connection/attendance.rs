//! Who is at a host, and closing it to more while nobody is.

use std::sync::atomic::AtomicBool;

use servo_agent_core::connection::{Attendance, Door, RemoteSession};
use servo_agent_plugin_sdk::protocol::connection::{Leave, ReadModels};
use tokio::net::UnixStream;

use super::*;

/// What runs in the host asks the session itself.
#[tokio::test]
async fn the_session_says_how_many_show_it_to_what_runs_beside_it() {
    let host = Host::start();
    let shown = |host: &Host| host.session.activity().surfaces;
    assert_eq!(shown(&host), None, "it ends with its surface");
    host.closer().shown_by(host.server.attendance());
    assert_eq!(shown(&host), Some(0));
    let surface = host.join().await;
    let _second = host.join().await;
    assert_eq!(shown(&host), Some(2));
    surface.client.call(Leave::default()).await.expect("it may");
    let mut told = host.server.attendance();
    let fewer = told.wait_for(|now| now.surfaces == 1);
    drop(soon("one is gone", fewer).await);
    assert_eq!(shown(&host), Some(1));
}

/// A host that listens, and what a test asks of it.
struct Listening {
    host: Host,
    socket: PathBuf,
    door: Door,
    serving: JoinHandle<()>,
}

impl Listening {
    fn start() -> Self {
        let host = Host::start();
        let (_, socket) = socket_in_home();
        let listener = host.server.listen(&socket).expect("it listens");
        Self {
            host,
            socket,
            door: listener.door(),
            serving: tokio::spawn(listener.serve()),
        }
    }

    /// Wait until who is there is as `wanted`.
    async fn until(&self, wanted: impl FnMut(&Attendance) -> bool) -> Attendance {
        let mut told = self.host.server.attendance();
        let now = soon("who is there changes", told.wait_for(wanted)).await;
        *now.expect("the server is there")
    }

    async fn connect(&self, client_kind: ClientKind) -> Client {
        let hello = Hello::new(client_kind, "1.2.3");
        let client = match Client::connect(&self.socket, hello).await {
            Ok(Connected::Ready { client, .. }) => client,
            other => panic!("it is greeted: {other:?}"),
        };
        // One that never asks for anything is not missed when it is gone.
        if client_kind == ClientKind::Surface {
            let asked = client.call(ReadModels::default()).await;
            drop(asked);
        }
        client
    }

    async fn turned_away(&self) -> bool {
        let hello = Hello::new(ClientKind::Surface, "1.2.3");
        Client::connect(&self.socket, hello).await.is_err()
    }
}

/// An answer that is given as soon as it is asked for, and whether it was.
fn at_once(answer: bool) -> (Arc<AtomicBool>, impl Future<Output = bool> + Send) {
    let asked = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&asked);
    let answering = async move {
        seen.store(true, Ordering::Relaxed);
        answer
    };
    (asked, answering)
}

#[tokio::test]
async fn only_a_persons_screen_is_counted_as_a_surface() {
    let at = Listening::start();
    let nobody = *at.host.server.attendance().borrow();
    assert_eq!((nobody.surfaces, nobody.arriving), (0, 0));
    assert_eq!(nobody.left, None);

    let script = at.connect(ClientKind::Script).await;
    let _preview = at.connect(ClientKind::Preview).await;
    let now = at.until(|now| now.arriving == 0).await;
    assert_eq!((now.surfaces, now.previews, now.anybody()), (0, 1, false));
    let mut surface = at.host.join().await;
    let _second = at.host.join().await;
    at.until(|now| now.surfaces == 2).await;
    surface.until(|state| state.surfaces == Some(2)).await;

    surface.open().await;
    drop(script);
    drop(surface);
    let now = at.until(|now| now.surfaces == 1).await;
    assert_eq!(now.left, Some(Left::Lost));
}

#[tokio::test]
async fn how_the_last_surface_went_is_known() {
    let at = Listening::start();
    let first = at.connect(ClientKind::Surface).await;
    let second = at.connect(ClientKind::Surface).await;
    let script = at.connect(ClientKind::Script).await;

    first.call(Leave::default()).await.expect("it may");
    let now = at.until(|now| now.surfaces == 1).await;
    assert_eq!(now.left, Some(Left::Deliberately));
    drop(second);
    let now = at.until(|now| now.surfaces == 0).await;
    assert_eq!(now.left, Some(Left::Lost));

    // A script that says it is leaving says nothing of a person.
    script.call(Leave::default()).await.expect("it may");
    let third = at.connect(ClientKind::Surface).await;
    at.until(|now| now.surfaces == 1).await;
    third.call(Leave::default()).await.expect("it may");
    let now = at.until(|now| now.surfaces == 0).await;
    assert_eq!(now.left, Some(Left::Deliberately));
}

/// It was greeted, and gone before it showed anything. What the loss of a terminal means is
/// not done for it.
#[tokio::test]
async fn a_surface_that_gives_up_right_after_its_greeting_was_never_there() {
    let at = Listening::start();
    let hello = Hello::new(ClientKind::Surface, "1.2.3");
    let given_up = Client::connect(&at.socket, hello).await.expect("greeted");
    let now = at.until(|now| now.surfaces == 1).await;
    assert_eq!(now.left, None);
    drop(given_up);
    let now = at.until(|now| now.surfaces == 0).await;
    assert_eq!((now.left, now.left_at), (None, None));
}

/// Whoever drops a session before it is joined takes leave of it.
#[tokio::test]
async fn a_surface_that_gives_up_while_it_joins_says_that_it_goes() {
    let at = Listening::start();
    let hello = Hello::new(ClientKind::Surface, "1.2.3");
    let connected = Client::connect(&at.socket, hello).await.expect("greeted");
    {
        let joining = RemoteSession::join(connected);
        futures::pin_mut!(joining);
        // Polled once, so what opens the session is on its way.
        assert!(joining.as_mut().now_or_never().is_none());
    }
    let now = at.until(|now| now.left.is_some()).await;
    assert_eq!((now.surfaces, now.left), (0, Some(Left::Deliberately)));
}

#[tokio::test]
async fn a_slash_command_is_counted_while_it_runs_whoever_is_there() {
    let go = Arc::new(tokio::sync::Notify::new());
    let waits = Arc::clone(&go);
    let host = Host::doing(Doing::new(move |_, _| {
        let waits = Arc::clone(&waits);
        Box::pin(async move {
            waits.notified().await;
            Ok(())
        })
    }));
    let mut told = host.server.attendance();
    let surface = host.join().await;
    let typed = surface.run();
    let now = soon("it runs", told.wait_for(|now| now.commands == 1)).await;
    assert_eq!(now.expect("told").surfaces, 1);
    typed.abort();
    let _ = typed.await;
    drop(surface);
    let now = soon("nobody is there", told.wait_for(|now| now.surfaces == 0)).await;
    assert_eq!(now.expect("told").commands, 1);
    go.notify_one();
    let now = soon("it is over", told.wait_for(|now| now.commands == 0)).await;
    drop(now);
}

/// Any surface needs the session.
fn shows(now: &Attendance) -> bool {
    now.surfaces > 0
}

#[tokio::test]
async fn a_door_shuts_while_nobody_is_there_and_who_is_connected_hears_the_end() {
    let at = Listening::start();
    let script = at.connect(ClientKind::Script).await;
    let (asked, yes) = at_once(true);
    assert!(soon("it shuts", at.door.shut(shows, yes)).await);
    assert!(asked.load(Ordering::Relaxed));
    assert!(!at.socket.exists(), "nobody finds it any more");
    assert!(at.turned_away().await);

    // It is served to the end of the session, which is not yet.
    script
        .call(Interrupt::default())
        .await
        .expect("it is answered");
    assert!(!at.serving.is_finished());
    script.call(Stop::default()).await.expect("it stops");
    soon("nobody is served any more", at.serving).await.unwrap();
}

#[tokio::test]
async fn a_door_stays_open_for_a_surface_and_when_it_is_told_to() {
    let at = Listening::start();
    let surface = at.connect(ClientKind::Surface).await;
    let (asked, yes) = at_once(true);
    assert!(!soon("it answers", at.door.shut(shows, yes)).await);
    assert!(!asked.load(Ordering::Relaxed), "there is nothing to decide");

    drop(surface);
    at.until(|now| now.surfaces == 0).await;
    let (_, no) = at_once(false);
    assert!(!soon("it answers", at.door.shut(shows, no)).await);
    drop(at.connect(ClientKind::Surface).await);
}

/// It has been taken in, so it was not turned away, and what it is shows in a moment.
#[tokio::test]
async fn a_door_stays_open_for_whoever_has_not_said_what_they_are() {
    let at = Listening::start();
    let silent = UnixStream::connect(&at.socket).await.expect("it connects");
    let (asked, yes) = at_once(true);
    assert!(!soon("it answers", at.door.shut(shows, yes)).await);
    assert!(!asked.load(Ordering::Relaxed));
    at.until(|now| now.arriving == 1).await;

    drop(silent);
    let now = at.until(|now| now.arriving == 0).await;
    assert_eq!(now.left, None, "no surface was there");
    let (_, yes) = at_once(true);
    assert!(soon("it shuts", at.door.shut(shows, yes)).await);
}

#[tokio::test]
async fn whoever_connects_while_it_is_decided_is_served_or_turned_away_whole() {
    for goes in [false, true] {
        let at = Listening::start();
        let (decide, decided) = tokio::sync::oneshot::channel();
        let (asked, was_asked) = tokio::sync::oneshot::channel();
        let door = at.door.clone();
        let shutting = tokio::spawn(async move {
            door.shut(shows, async move {
                let _ = asked.send(());
                decided.await.unwrap_or(false)
            })
            .await
        });
        soon("it is decided", was_asked).await.unwrap();
        let socket = at.socket.clone();
        let hello = Hello::new(ClientKind::Surface, "1.2.3");
        let mut coming = tokio::spawn(async move { Client::connect(&socket, hello).await });
        // Nobody answers it before that is settled.
        let early = tokio::time::timeout(Duration::from_millis(200), &mut coming).await;
        assert!(early.is_err(), "{early:?}");
        decide.send(goes).unwrap();
        assert_eq!(shutting.await.unwrap(), goes);
        let came = soon("it hears", coming).await.unwrap();
        assert_eq!(came.is_err(), goes, "{came:?}");
    }
}

#[tokio::test]
async fn a_door_is_shut_once_nobody_listens() {
    let at = Listening::start();
    let script = at.connect(ClientKind::Script).await;
    script.call(Stop::default()).await.expect("it stops");
    soon("nobody is served any more", at.serving).await.unwrap();
    let (asked, yes) = at_once(true);
    assert!(soon("it answers", at.door.shut(shows, yes)).await);
    assert!(!asked.load(Ordering::Relaxed));
}

/// The clients are told of the end for some seconds, and a host nobody can reach any more
/// must not look as though it could be.
#[tokio::test]
async fn a_session_that_ended_is_not_connected_to_while_its_clients_are_told() {
    let at = Listening::start();
    // It never reads, so it is waited for.
    let mut slow = UnixStream::connect(&at.socket).await.expect("it connects");
    at.until(|now| now.arriving == 1).await;
    let script = at.connect(ClientKind::Script).await;
    script.call(Stop::default()).await.expect("it stops");
    soon("the socket is taken away", async {
        while at.socket.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(at.turned_away().await);
    tokio::io::AsyncWriteExt::shutdown(&mut slow).await.unwrap();
    soon("nobody is served any more", at.serving).await.unwrap();
}

#[tokio::test]
async fn a_door_shuts_on_a_surface_that_does_not_need_the_session() {
    let at = Listening::start();
    let _surface = at.connect(ClientKind::Surface).await;
    at.until(|now| now.surfaces == 1).await;
    let (_, yes) = at_once(true);
    assert!(soon("it shuts", at.door.shut(|_| false, yes)).await);
}
