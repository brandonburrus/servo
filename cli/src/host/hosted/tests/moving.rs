//! A session that moves into a worktree inside its host, over real git and processes.

use std::path::PathBuf;

use servo_agent_core::connection::{Client, Connected};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello, Place};
use servo_agent_plugin_sdk::{Input, PermissionMode};

use super::*;
use crate::manager::tests::moving::{Moving, SOON};
use crate::tests::in_throwaway_home;

/// Run `body` in a home whose sessions get a worktree on their first message.
fn moving<F: Future<Output = ()>>(test: &str, body: impl FnOnce(Moving) -> F) {
    let test = format!("host::hosted::tests::moving::{test}");
    in_throwaway_home(&test, &[("SERVO_MODELS_DEV_URL", "")], |root| {
        crate::driving_runtime()
            .expect("a runtime")
            .block_on(body(Moving::at(root)));
    });
}

/// A new session in its host, as `terminal` opened it.
async fn new_session(terminal: &Hosted, home: &Moving) -> Arc<dyn SessionHandle> {
    let mut opts = CreateOpts::none().with_cwd(&home.project);
    opts.worktree = WorktreeChoice::Auto;
    terminal.create(opts).await.expect("it opens").session
}

/// The same session for another terminal.
async fn joined(home: &Moving, id: &SessionId) -> (Hosted, Arc<dyn SessionHandle>) {
    let terminal = hosted(&home.root);
    let joined = terminal.hosts.join_as_is::<Arc<RemoteSession>>(id).await;
    let session = joined.expect("it is joined");
    terminal.open.remember(&session);
    (terminal, session)
}

async fn moved(terminal: &Hosted, session: &Arc<dyn SessionHandle>) -> Arc<dyn SessionHandle> {
    match terminal.before_first_send(session).await {
        Ok(Placed::Moved { opened, note }) => {
            assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
            assert!(!note.is_empty());
            opened.session
        }
        other => panic!("it moves: {other:?}"),
    }
}

async fn close(terminal: &Hosted, session: Arc<dyn SessionHandle>) {
    let ended = format!("{session:?}, {:?}", session.activity());
    let closed = terminal.close(session, EndReason::Completed).await;
    closed.unwrap_or_else(|error| panic!("{error}: {ended}"));
}

/// The sessions that have a host, with its process.
fn hosts(home: &Moving) -> Vec<(SessionId, u32)> {
    let listed = files(&home.root).list().expect("the folder can be read");
    assert!(listed.unreadable.is_empty(), "{listed:?}");
    let hosts = listed.hosts.into_iter();
    hosts.map(|host| (host.session, host.pid)).collect()
}

/// Everything in the home that has the ID of `session` in its name.
fn traces(home: &Moving, session: &SessionId) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![home.root.join("home/.servo")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.to_string_lossy().contains(session.as_str()) {
                found.push(path);
            } else if path.is_dir() {
                folders.push(path);
            }
        }
    }
    found
}

async fn hook_is_asked(home: &Moving) {
    let asked = home.root.join("asked");
    eventually("the hook was asked", || asked.exists()).await;
}

#[test]
fn a_session_moves_inside_its_host_with_what_was_chosen() {
    moving(
        "a_session_moves_inside_its_host_with_what_was_chosen",
        |home| async move {
            let terminal = hosted(&home.root);
            let session = new_session(&terminal, &home).await;
            let old = session.id();
            let [(_, pid)] = hosts(&home)[..] else {
                panic!("it has one host");
            };
            let socket = files(&home.root).find(&old).expect("read").expect("it");
            home.mark("refuse");
            let refused = terminal.before_first_send(&session).await.unwrap_err();
            assert!(refused.to_string().contains("not now"), "{refused}");
            assert_eq!(hosts(&home), [(old.clone(), pid)]);
            home.clear("refuse");
            session.rename("tidy the shed").await.expect("it has a log");
            let manual = PermissionMode::Manual;
            session.set_permission_mode(manual).await.expect("chosen");
            session.set_reasoning(Some("high")).await.expect("chosen");

            // Git does not have it, and it is typed before there is a worktree.
            std::fs::write(home.project.join("notes"), "remember the milk").expect("write");
            let there = moved(&terminal, &session).await;
            let folder = there.cwd().expect("a folder");
            assert!(folder.starts_with(home.root.canonicalize().unwrap().join("trees")));
            assert_eq!(there.title().as_deref(), Some("tidy the shed"));
            assert_eq!(there.permissions().await.expect("a report").mode, manual);
            assert_eq!(there.reasoning().effort.as_deref(), Some("high"));
            let input = Input::new("look at @notes").with_expand(std::iter::once(8..14).collect());
            there.send(input).await.expect("it is sent");
            let asked = home.asked.recv_timeout(SOON).expect("the model was asked");
            assert!(asked.to_string().contains("remember the milk"), "{asked}");

            // What the terminal does with the session it had, which is not ended by it.
            close(&terminal, session).await;
            eventually("the first session is over", || hosts(&home).len() == 1).await;
            assert_eq!(hosts(&home), [(there.id(), pid)]);
            let gone = || traces(&home, &old).is_empty() && !socket.socket.exists();
            eventually("it left nothing", gone).await;
            assert_eq!((home.worktrees(), home.stored()), (1, 1));

            close(&terminal, there).await;
            eventually("the host is gone", || !runs(pid)).await;
            assert!(hosts(&home).is_empty());
        },
    );
}

/// Whoever is first has the worktree made, and the other is taken there.
#[test]
fn two_terminals_that_send_at_once_go_to_the_same_session() {
    moving(
        "two_terminals_that_send_at_once_go_to_the_same_session",
        |home| async move {
            let terminal = hosted(&home.root);
            let session = new_session(&terminal, &home).await;
            let (other, same) = joined(&home, &session.id()).await;
            let (one, two) = tokio::join!(moved(&terminal, &session), moved(&other, &same));
            assert_eq!(one.id(), two.id());
            assert_eq!(home.worktrees(), 1);
            let (first, second) =
                tokio::join!(one.send(Input::new("one")), two.send(Input::new("two")),);
            first.expect("it is sent");
            second.expect("it is sent");
            close(&terminal, session).await;
            close(&other, same).await;
            eventually("the first session is over", || hosts(&home).len() == 1).await;
            assert!(!one.activity().ended && !two.activity().ended);
            // The other terminal still has it, so closing it here leaves it to that one.
            close(&other, two).await;
            assert!(!one.activity().ended);
            close(&terminal, one).await;
            eventually("no host is left", || hosts(&home).is_empty()).await;
        },
    );
}

/// What somebody says who never asked where the session belongs.
#[test]
fn a_message_from_a_script_while_the_session_moves_goes_along() {
    moving(
        "a_message_from_a_script_while_the_session_moves_goes_along",
        |home| async move {
            let terminal = hosted(&home.root);
            let session = new_session(&terminal, &home).await;
            let (_script, said_by) = joined(&home, &session.id()).await;
            home.mark("hold");
            let (there, turn) = tokio::join!(moved(&terminal, &session), async {
                hook_is_asked(&home).await;
                let sending = said_by.send(Input::new("where is it?"));
                futures::pin_mut!(sending);
                let early = tokio::time::timeout(Duration::from_millis(200), &mut sending).await;
                assert!(early.is_err(), "it does not start here: {early:?}");
                home.clear("hold");
                sending.await
            });
            let turn = turn.expect("it is sent");
            let asked = home.asked.recv_timeout(SOON).expect("the model was asked");
            assert!(asked.to_string().contains("where is it?"), "{asked}");
            let outcome = there.wait_idle().await.expect("a turn ran");
            assert_eq!(outcome.turn_id, turn);
            close(&terminal, session).await;
            close(&terminal, there).await;
            eventually("no host is left", || hosts(&home).is_empty()).await;
            eventually("the first one is not stored", || home.stored() == 1).await;
        },
    );
}

#[test]
fn a_session_that_cannot_be_published_in_its_worktree_stays() {
    moving(
        "a_session_that_cannot_be_published_in_its_worktree_stays",
        |home| async move {
            let terminal = hosted(&home.root);
            let session = new_session(&terminal, &home).await;
            let before = hosts(&home);
            let run = home.root.join("home/.servo/run");
            let (folder, aside) = (run.join("hosts"), run.join("aside"));
            std::fs::rename(&folder, &aside).expect("it is there");
            std::fs::write(&folder, "").expect("write");
            let failed = terminal.before_first_send(&session).await.unwrap_err();
            std::fs::remove_file(&folder).expect("it is there");
            // The host writes its record again once it can. When it did so by now, that is the
            // one in force, and the old one is of no use.
            if let Err(error) = std::fs::rename(&aside, &folder) {
                assert_eq!(error.kind(), std::io::ErrorKind::DirectoryNotEmpty);
                eventually("its record is back", || hosts(&home) == before).await;
            }
            assert!(
                failed.to_string().contains("could not say where"),
                "{failed}"
            );
            assert_eq!(hosts(&home), before);
            assert_eq!((home.worktrees(), home.stored()), (0, 1));

            let there = moved(&terminal, &session).await;
            assert_eq!(home.worktrees(), 1);
            close(&terminal, session).await;
            close(&terminal, there).await;
        },
    );
}

/// The next one that sends has it asked again.
#[test]
fn a_terminal_that_is_gone_while_its_worktree_is_made_leaves_none() {
    moving(
        "a_terminal_that_is_gone_while_its_worktree_is_made_leaves_none",
        |home| async move {
            let terminal = hosted(&home.root);
            let session = new_session(&terminal, &home).await;
            let (other, same) = joined(&home, &session.id()).await;
            let before = hosts(&home);
            home.mark("hold");
            let socket = files(&home.root).find(&session.id()).expect("read");
            let hello = Hello::new(ClientKind::Surface, "0.0.0");
            let socket = socket.expect("it has a host").socket;
            let connected = Client::connect(&socket, hello).await.expect("it answers");
            let placing = tokio::spawn(async move {
                let Connected::Ready { client, .. } = &connected else {
                    panic!("it speaks the same protocol");
                };
                client.call(Place::default()).await
            });
            hook_is_asked(&home).await;
            placing.abort();
            assert!(placing.await.unwrap_err().is_cancelled());
            // Until the host has seen it go.
            tokio::time::sleep(Duration::from_millis(300)).await;
            home.clear("hold");
            // Whoever asks next is answered after what was made is gone.
            home.mark("refuse");
            let refused = other.before_first_send(&same).await.unwrap_err();
            assert!(refused.to_string().contains("not now"), "{refused}");
            assert_eq!(hosts(&home), before);
            assert_eq!((home.worktrees(), home.stored()), (0, 1));
            home.clear("refuse");
            let there = moved(&other, &same).await;
            assert_eq!(home.worktrees(), 1);
            close(&terminal, session).await;
            close(&other, same).await;
            close(&other, there).await;
        },
    );
}

#[test]
fn a_session_that_is_ended_while_its_worktree_is_made_ends() {
    moving(
        "a_session_that_is_ended_while_its_worktree_is_made_ends",
        |home| async move {
            let terminal = hosted(&home.root);
            let session = new_session(&terminal, &home).await;
            let (other, same) = joined(&home, &session.id()).await;
            let [(_, pid)] = hosts(&home)[..] else {
                panic!("it has one host");
            };
            home.mark("hold");
            let (placed, ()) = tokio::join!(terminal.before_first_send(&session), async {
                hook_is_asked(&home).await;
                // Ended whoever else has it, which closing it would not do.
                let remote = other.open.remote(&same).expect("it is open");
                let closing = async move { remote.stop().await.expect("it ends") };
                futures::pin_mut!(closing);
                let early = tokio::time::timeout(Duration::from_millis(200), &mut closing).await;
                assert!(early.is_err(), "it waits for what is being made");
                home.clear("hold");
                closing.await;
            });
            // The refusal and the end come to the terminal apart. One that knows of the end
            // by then is told of no place, and hears it from what it sends.
            assert!(matches!(placed, Err(_) | Ok(Placed::Kept { note: None })));
            eventually("it ended", || session.activity().ended).await;
            session.send(Input::new("one")).await.expect_err("it ended");
            eventually("the host is gone", || !runs(pid)).await;
            assert!(hosts(&home).is_empty());
            // The hook that was asked is in its log, which is all there is.
            assert_eq!((home.worktrees(), home.stored()), (0, 1));
        },
    );
}

/// The message is still with the person, and what the host had is cleared away.
#[test]
fn a_host_that_is_killed_while_a_worktree_is_made_is_told_and_forgotten() {
    moving(
        "a_host_that_is_killed_while_a_worktree_is_made_is_told_and_forgotten",
        |home| async move {
            let terminal = hosted(&home.root);
            let session = new_session(&terminal, &home).await;
            let [(_, pid)] = hosts(&home)[..] else {
                panic!("it has one host");
            };
            home.mark("hold");
            let (placed, ()) = tokio::join!(terminal.before_first_send(&session), async {
                hook_is_asked(&home).await;
                let kill = std::process::Command::new("/bin/kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
                assert!(kill.expect("it can be sent").success());
            });
            let lost = placed.unwrap_err();
            assert!(lost.to_string().contains("was lost"), "{lost}");
            home.clear("hold");
            // Its connection closes a moment before its lock does.
            let forgotten = || hosts(&home).is_empty();
            eventually("nobody takes it for one that runs", forgotten).await;
            assert_eq!(home.worktrees(), 0);
            let next = new_session(&terminal, &home).await;
            let there = moved(&terminal, &next).await;
            assert_eq!(home.worktrees(), 1);
            close(&terminal, next).await;
            close(&terminal, there).await;
        },
    );
}
