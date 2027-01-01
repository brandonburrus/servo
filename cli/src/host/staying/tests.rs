use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use servo_agent_core::OnAskDetached;
use servo_agent_core::connection::{Client, Connected, RemoteSession, Server, socket_path};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello, Present};
use servo_agent_plugin_sdk::{Input, SessionDriver as _, SessionId, SessionRef as _};
use tokio::task::JoinHandle;

use super::*;
use crate::host::newest;
use crate::host::tests::{SOON, STORED, asked, at_home, new_in, stored};
use crate::host::{Asked, SERVO_VERSION, staying};
use crate::sessions;
use crate::tests::store_session;
use crate::update::version::Version;

/// Long enough to see that something stays.
const A_WHILE: Duration = Duration::from_millis(600);
const NEVER: Duration = Duration::from_secs(600);

/// A session that is hosted by this process.
struct Hosting {
    id: SessionId,
    socket: PathBuf,
    ended: JoinHandle<()>,
    /// How it ended, once it has.
    reason: Arc<Mutex<Option<EndReason>>>,
    /// Held to the end, as by a session that this one took the place of.
    _server: Server,
}

impl Hosting {
    async fn of(session: Asked, patience: Patience) -> Self {
        let opened = crate::host::open(asked(session)).await.expect("it opens");
        let (manager, opened, _) = opened.expect("it is free");
        let session = opened.session;
        let id = session.id();
        let server = Server::new(
            Arc::clone(&session),
            crate::served_by(&manager),
            SERVO_VERSION,
        );
        let listener = server.listen(&socket_path()).expect("a socket");
        let socket = listener.path().to_path_buf();
        let attendance = server.attendance();
        let newest = Newest::of(&sessions::home().expect("a home"));
        let staying = staying(&manager, session, &listener, attendance, patience, newest);
        let staying = staying.expect("it is open");
        let reason = Arc::new(Mutex::new(None));
        let said = Arc::clone(&reason);
        let ended = tokio::spawn(async move {
            tokio::join!(listener.serve(), async {
                let ended = staying.keep(CancellationToken::new()).await;
                *said.lock().unwrap_or_else(PoisonError::into_inner) = Some(ended);
            });
        });
        Self {
            id,
            socket,
            ended,
            reason,
            _server: server,
        }
    }

    async fn joined_by(&self, kind: ClientKind) -> Arc<RemoteSession> {
        joined(&self.socket, kind).await.expect("it answers")
    }

    async fn ends(self, what: &str) -> EndReason {
        let ended = tokio::time::timeout(SOON, self.ended).await;
        ended.expect(what).expect("it did not fall over");
        let reason = *self.reason.lock().unwrap_or_else(PoisonError::into_inner);
        reason.expect("it says how")
    }

    async fn stays(&self, how_long: Duration, what: &str) {
        tokio::time::sleep(how_long).await;
        assert!(!self.ended.is_finished(), "{what}");
    }
}

async fn joined(socket: &Path, kind: ClientKind) -> Option<Arc<RemoteSession>> {
    let client = Client::connect(socket, Hello::new(kind, SERVO_VERSION)).await;
    RemoteSession::join(client.ok()?).await.ok()
}

fn patience(empty: Duration) -> Patience {
    Patience {
        empty,
        ..Patience::default()
    }
}

/// Whether anything of session `id` is in the store.
fn is_stored(root: &Path, id: &SessionId) -> bool {
    root.join("home/.servo/sessions").join(id.as_str()).exists()
}

fn configured(root: &Path, on_disconnect: &str) {
    let config = root.join("home/.servo/config.json");
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config).expect("read")).expect("JSON");
    value["session"]["on_disconnect"] = on_disconnect.into();
    std::fs::write(config, value.to_string()).expect("write");
}

#[test]
fn an_unused_session_ends_when_its_last_surface_leaves() {
    at_home(
        "host::staying::tests::an_unused_session_ends_when_its_last_surface_leaves",
        |root| async move {
            for says_so in [true, false] {
                let hosting = Hosting::of(new_in(root.join("project")), patience(NEVER)).await;
                let id = hosting.id.clone();
                let first = hosting.joined_by(ClientKind::Surface).await;
                let second = hosting.joined_by(ClientKind::Surface).await;
                first.leave().await.expect("it leaves");
                hosting.stays(A_WHILE, "a surface shows it").await;
                if says_so {
                    second.leave().await.expect("it leaves");
                }
                drop(second);
                let reason = hosting.ends("nothing is in it").await;
                assert_eq!(reason, EndReason::Completed);
                assert!(!is_stored(&root, &id), "it leaves nothing");
            }
        },
    );
}

#[test]
fn a_session_that_somebody_ended_is_over() {
    at_home(
        "host::staying::tests::a_session_that_somebody_ended_is_over",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let hosting = Hosting::of(stored(), patience(NEVER)).await;
            let surface = hosting.joined_by(ClientKind::Surface).await;
            surface.stop().await.expect("it ends");
            hosting.ends("it was told to").await;
        },
    );
}

/// The terminal that started it can be killed before it connects.
#[test]
fn a_new_session_waits_a_while_for_its_first_surface() {
    at_home(
        "host::staying::tests::a_new_session_waits_a_while_for_its_first_surface",
        |root| async move {
            let first = Duration::from_millis(1500);
            let short = Patience {
                owned: false,
                first,
                ..patience(NEVER)
            };
            let hosting = Hosting::of(new_in(root.join("project")), short).await;
            hosting.stays(A_WHILE, "it can still come").await;
            // A script that looks in is not the terminal, and does not hold it up.
            let script = hosting.joined_by(ClientKind::Script).await;
            let id = hosting.id.clone();
            hosting.ends("nobody came").await;
            drop(script);
            assert!(!is_stored(&root, &id), "it leaves nothing");
            assert_eq!(Patience::default().first, Duration::from_secs(60));
        },
    );
}

#[test]
fn an_empty_session_ends_a_while_after_no_surface_shows_it() {
    at_home(
        "host::staying::tests::an_empty_session_ends_a_while_after_no_surface_shows_it",
        |root| async move {
            assert_eq!(Patience::default().empty, Duration::from_secs(900));
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let empty = A_WHILE * 3;
            let hosting = Hosting::of(stored(), patience(empty)).await;
            // Whoever comes back starts the time over, and whoever only looks does not.
            for _ in 0..2 {
                let surface = hosting.joined_by(ClientKind::Surface).await;
                surface.leave().await.expect("it leaves");
                drop(surface);
                hosting.stays(A_WHILE * 2, "it is not over yet").await;
            }
            let preview = hosting.joined_by(ClientKind::Preview).await;
            assert_eq!(hosting.ends("the time is over").await, EndReason::Completed);
            drop(preview);
            assert!(is_stored(&root, &SessionId::new(STORED)));
            let (store, _) = sessions::store().expect("a store");
            store
                .lock_only(&SessionId::new(STORED))
                .expect("it is free");
        },
    );
}

/// A surface that opens the session again when it is needed, such as the page of an app.
async fn reopening(hosting: &Hosting, version: &str, in_view: bool) -> Client {
    let hello = Hello::new(ClientKind::Surface, version);
    let connected = Client::connect(&hosting.socket, hello).await;
    let Ok(Connected::Ready { client, .. }) = connected else {
        panic!("it answers");
    };
    let present = Present::new(ClientKind::Surface, in_view).with_reopens(true);
    client.call(present).await.expect("it is taken");
    client
}

#[test]
fn an_app_keeps_an_empty_session_only_while_it_is_looked_at() {
    at_home(
        "host::staying::tests::an_app_keeps_an_empty_session_only_while_it_is_looked_at",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let hosting = Hosting::of(stored(), patience(A_WHILE)).await;
            let app = reopening(&hosting, SERVO_VERSION, true).await;
            hosting.stays(A_WHILE * 3, "it is looked at").await;
            let away = Present::new(ClientKind::Surface, false).with_reopens(true);
            app.call(away).await.expect("it is taken");
            assert_eq!(hosting.ends("nobody looks").await, EndReason::Completed);
        },
    );
}

#[test]
fn an_empty_session_ends_at_once_when_a_newer_servo_is_installed() {
    at_home(
        "host::staying::tests::an_empty_session_ends_at_once_when_a_newer_servo_is_installed",
        |root| async move {
            let home = sessions::home().expect("a home");
            let other = Version::parse("99.0.0").expect("a version");
            // A command that runs is noted there.
            let notes = home.join("sessions").join(STORED).join("run");
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            std::fs::create_dir_all(notes).expect("a folder");

            // Neither work nor a terminal is interrupted, and an app that is of the new version
            // opens the session again.
            let hosting = Hosting::of(stored(), patience(NEVER)).await;
            let terminal = hosting.joined_by(ClientKind::Surface).await;
            let _app = reopening(&hosting, "99.0.0", true).await;
            let go_on = root.join("go-on");
            let waits = format!("until [ -e '{}' ]; do sleep 0.05; done", go_on.display());
            terminal.run_shell(&waits).await.expect("it runs");
            newest::installed(&home, other).expect("it is written");
            hosting.stays(A_WHILE * 3, "a terminal shows it").await;
            terminal.leave().await.expect("it leaves");
            drop(terminal);
            hosting.stays(A_WHILE * 3, "a command runs").await;
            std::fs::write(go_on, "").expect("write");
            assert_eq!(hosting.ends("it is empty").await, EndReason::Completed);

            // One that began beside the other version is used in its own.
            let hosting = Hosting::of(stored(), patience(NEVER)).await;
            hosting
                .stays(A_WHILE * 3, "nothing was installed since")
                .await;
            let surface = hosting.joined_by(ClientKind::Surface).await;
            surface.stop().await.expect("it ends");
            hosting.ends("it was stopped").await;
        },
    );
}

/// It never had a client: a start can be killed in the middle.
#[test]
fn a_stored_session_ends_when_nobody_ever_came() {
    at_home(
        "host::staying::tests::a_stored_session_ends_when_nobody_ever_came",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let short = Patience {
                owned: false,
                first: A_WHILE,
                empty: A_WHILE,
            };
            let hosting = Hosting::of(stored(), short).await;
            assert_eq!(hosting.ends("nobody came").await, EndReason::Completed);
        },
    );
}

#[test]
fn a_session_with_something_at_work_stays() {
    at_home(
        "host::staying::tests::a_session_with_something_at_work_stays",
        |root| async move {
            let hosting = Hosting::of(new_in(root.join("project")), patience(Duration::ZERO)).await;
            let surface = hosting.joined_by(ClientKind::Surface).await;
            let go_on = root.join("go-on");
            let waits = format!("until [ -e '{}' ]; do sleep 0.05; done", go_on.display());
            surface.run_shell(&waits).await.expect("it runs");
            surface.leave().await.expect("it leaves");
            drop(surface);
            hosting.stays(A_WHILE, "a command runs").await;
            std::fs::write(go_on, "").expect("write");
            let id = hosting.id.clone();
            assert_eq!(hosting.ends("it is done").await, EndReason::Completed);
            assert!(is_stored(&root, &id), "what ran is kept");
        },
    );
}

/// `finish_turn` has only a turn to wait for.
#[test]
fn a_lost_surface_ends_the_session_where_the_user_wants_that() {
    at_home(
        "host::staying::tests::a_lost_surface_ends_the_session_where_the_user_wants_that",
        |root| async move {
            for (wanted, over) in [
                ("detach", None),
                ("stop", Some(EndReason::Interrupted)),
                ("finish_turn", Some(EndReason::Interrupted)),
            ] {
                configured(&root, wanted);
                let hosting = Hosting::of(new_in(root.join("project")), patience(NEVER)).await;
                let surface = hosting.joined_by(ClientKind::Surface).await;
                surface.run_shell("sleep 600").await.expect("it runs");
                // One that says it leaves is not lost, whatever the config says.
                surface.leave().await.expect("it leaves");
                drop(surface);
                hosting.stays(A_WHILE, "it was left on purpose").await;

                let (surface, other) = (
                    hosting.joined_by(ClientKind::Surface).await,
                    hosting.joined_by(ClientKind::Surface).await,
                );
                drop(surface);
                hosting.stays(A_WHILE, "another one shows it").await;
                drop(other);
                match over {
                    Some(reason) => assert_eq!(hosting.ends(wanted).await, reason, "{wanted}"),
                    None => {
                        hosting.stays(A_WHILE, "it goes on").await;
                        let surface = hosting.joined_by(ClientKind::Surface).await;
                        assert!(surface.activity().busy);
                        surface.stop().await.expect("it ends");
                        hosting.ends("it was stopped").await;
                    }
                }
            }
        },
    );
}

/// Nobody comes back to the session of a program, whatever the user has theirs do.
#[test]
fn the_session_of_a_program_ends_with_whoever_has_it() {
    at_home(
        "host::staying::tests::the_session_of_a_program_ends_with_whoever_has_it",
        |root| async move {
            configured(&root, "detach");
            for says_so in [true, false] {
                let session = new_in(root.join("project"));
                let hosting = Hosting::of(session, Patience::OF_A_PROGRAM).await;
                let surface = hosting.joined_by(ClientKind::Surface).await;
                surface.run_shell("sleep 600").await.expect("it runs");
                hosting.stays(A_WHILE, "it is there").await;
                if says_so {
                    surface.leave().await.expect("it leaves");
                }
                drop(surface);
                let reason = hosting.ends("nobody has it").await;
                assert_eq!(reason, EndReason::Interrupted);
            }
        },
    );
}

/// A config that broke while the session ran must not end what nobody asked to end.
#[test]
fn a_config_that_cannot_be_read_leaves_the_session_running() {
    at_home(
        "host::staying::tests::a_config_that_cannot_be_read_leaves_the_session_running",
        |root| async move {
            configured(&root, "stop");
            let hosting = Hosting::of(new_in(root.join("project")), patience(NEVER)).await;
            let surface = hosting.joined_by(ClientKind::Surface).await;
            surface.run_shell("sleep 600").await.expect("it runs");
            std::fs::write(root.join("home/.servo/config.json"), "{").expect("write");
            drop(surface);
            hosting.stays(A_WHILE, "it goes on").await;
            let surface = hosting.joined_by(ClientKind::Surface).await;
            surface.stop().await.expect("it ends");
            hosting.ends("it was stopped").await;
        },
    );
}

/// A surface arrives while the session ends because the last one left. It is either served,
/// and then the session stays for it and has every message it was told is taken, or it is
/// turned away, and then the session is soon free.
#[test]
fn a_surface_that_arrives_as_the_session_ends_is_served_or_turned_away() {
    const ROUNDS: u64 = 100;
    at_home(
        "host::staying::tests::a_surface_that_arrives_as_the_session_ends_is_served_or_turned_away",
        |root| async move {
            // Nobody answers there, and nothing leaves this machine.
            let config = root.join("home/.servo/config.json");
            let text = std::fs::read_to_string(&config).expect("read");
            let text = text.replace("https://api.example.test/v1", "http://127.0.0.1:9/v1");
            std::fs::write(&config, text).expect("write");
            let (served, turned_away) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let (served, turned_away) = (&served, &turned_away);
            for round in 0..ROUNDS {
                let hosting = Hosting::of(new_in(root.join("project")), patience(NEVER)).await;
                let id = hosting.id.clone();
                let first = hosting.joined_by(ClientKind::Surface).await;
                let socket = hosting.socket.clone();
                // Each a while before the other in some rounds, and at once in others.
                let after = Duration::from_millis;
                let (left, arrived) = tokio::join!(
                    async {
                        tokio::time::sleep(after(round % 10)).await;
                        first.leave().await
                    },
                    async {
                        tokio::time::sleep(after(round / 10)).await;
                        joined(&socket, ClientKind::Surface).await
                    }
                );
                left.expect("it leaves");
                drop(first);
                let Some(surface) = arrived else {
                    turned_away.fetch_add(1, Ordering::Relaxed);
                    hosting.ends("it turned a surface away").await;
                    assert!(!is_stored(&root, &id));
                    continue;
                };
                served.fetch_add(1, Ordering::Relaxed);
                let text = format!("message {round}");
                let sent = surface.send(Input::new(text.clone())).await;
                sent.expect("whoever is served can send");
                assert!(!surface.activity().ended);
                surface.stop().await.expect("it ends");
                hosting.ends("it was stopped").await;
                let log = root.join("home/.servo/sessions").join(id.as_str());
                let log = std::fs::read_to_string(log.join("events.jsonl")).expect("a log");
                assert!(log.contains(&text), "{log}");
            }
            let count = |of: &AtomicUsize| of.load(Ordering::Relaxed);
            assert!(
                count(served) > 0 && count(turned_away) > 0,
                "they never met"
            );
        },
    );
}

/// The key is the user's alone, and a config that broke since says nothing.
#[test]
fn what_becomes_of_a_question_is_what_the_users_config_says_now() {
    at_home(
        "host::staying::tests::what_becomes_of_a_question_is_what_the_users_config_says_now",
        |root| async move {
            let opened = crate::host::open(asked(new_in(root.join("project")))).await;
            let (manager, opened, _) = opened.expect("it opens").expect("it is free");
            let config = root.join("home/.servo/config.json");
            let text = std::fs::read_to_string(&config).expect("read");
            let says = |wanted: &str| {
                let mut value: serde_json::Value = serde_json::from_str(&text).expect("JSON");
                value["session"]["on_ask_detached"] = wanted.into();
                std::fs::write(&config, value.to_string()).expect("write");
            };
            assert_eq!(manager.on_ask_detached(), OnAskDetached::Wait);
            says("refuse");
            assert_eq!(manager.on_ask_detached(), OnAskDetached::Refuse);
            let project = root.join("project/.servo.json");
            let theirs = r#"{"session": {"on_ask_detached": "wait"}}"#;
            std::fs::write(project, theirs).expect("write");
            says("90s");
            let time = Duration::from_secs(90);
            assert_eq!(manager.on_ask_detached(), OnAskDetached::After(time));
            says("soon");
            assert_eq!(manager.on_ask_detached(), OnAskDetached::Wait);
            let closed = manager.close(opened.session, EndReason::Completed);
            closed.await.expect("it closes");
        },
    );
}
