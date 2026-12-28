use std::io::{BufRead as _, BufReader, Read as _, Write as _};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use servo_agent_core::ConfigOverride;
use servo_agent_sdk::{Input, PermissionMode, SessionDriver as _, SessionHandle, SessionRef as _};

use super::super::tests::{
    SOON, STORED, asked, at_home, at_home_with, effort, eventually, files, hang, hold, new_in,
    posing, program, runs, scripted, stored,
};
use super::*;
use crate::app::Given;
use crate::sessions::running::tests::host;
use crate::tests::store_session;

fn hosts(root: &Path) -> Hosts {
    Hosts::new(root.join("home/.servo"), program(root))
}

/// Store a session in `root`'s home, and give a way to open it.
fn saved(root: &Path) -> Start {
    store_session(root, STORED, &root.join("project").to_string_lossy());
    asked(stored())
}

fn pid(root: &Path, session: &dyn SessionHandle) -> u32 {
    let record = files(root).find(&session.id()).expect("it can be read");
    record.expect("it has a host").pid
}

async fn end(root: &Path, session: &RemoteSession) {
    let pid = pid(root, session);
    session.stop().await.expect("it ends");
    eventually("the host is gone", || !runs(pid)).await;
}

#[test]
fn a_session_that_has_a_host_is_joined_there() {
    at_home(
        "host::open::tests::a_session_that_has_a_host_is_joined_there",
        |root| async move {
            let hosts = hosts(&root);
            let start = asked(new_in(root.join("project")));
            let first = hosts.open(&start, true).await.expect("it opens");
            assert!(first.warnings.is_empty(), "{:?}", first.warnings);
            let first = first.session;
            let host = pid(&root, &*first);

            let mut again = asked(Asked::Stored {
                id: first.id(),
                model: None,
            });
            let second = hosts.open(&again, true).await.expect("it is joined");
            assert!(second.warnings.is_empty(), "{:?}", second.warnings);
            let second = second.session;
            assert_eq!(pid(&root, &*second), host);
            // Nobody asked for its end, so it does not end with who opened it.
            drop(first);
            assert!(!second.activity().ended);

            // What a command line says is of the start of a session, except for the model,
            // how much it thinks, and how it asks.
            again.session = Asked::Stored {
                id: second.id(),
                model: Some("mock/other".to_owned()),
            };
            again.effort = effort("low");
            again.permissions = Some(PermissionMode::Manual);
            let third = hosts.open(&again, true).await.expect("it is joined");
            assert!(third.warnings.is_empty(), "{:?}", third.warnings);
            let third = third.session;
            assert_eq!(third.model(), "mock/other");
            assert_eq!(third.reasoning().effort.as_deref(), Some("low"));
            let permissions = third.permissions().await.expect("a report");
            assert_eq!(permissions.mode, PermissionMode::Manual);

            let dark = ConfigOverride::parse("theme=dark").expect("an override");
            again.given.overrides = vec![dark];
            let warnings = hosts
                .open(&again, true)
                .await
                .expect("it is joined")
                .warnings;
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].message.contains("-c"), "{warnings:?}");
            again.given.simple = true;
            let later = hosts.open(&again, false).await.expect("it is joined");
            let [warning] = &later.warnings[..] else {
                panic!("{:?}", later.warnings);
            };
            assert!(warning.message.contains("--simple"), "{warning:?}");
            again.given = Given::default();
            // One that is wrong is said, and not taken for a session that has ended.
            again.session = Asked::Stored {
                id: third.id(),
                model: Some("nobody/knows".to_owned()),
            };
            let refused = hosts.open(&again, true).await.unwrap_err().to_string();
            assert!(refused.contains("nobody"), "{refused}");
            end(&root, &third).await;
        },
    );
}

/// What the terminal would take to be in force must not be left out, or said too late.
#[test]
fn what_only_a_new_process_can_give_a_session_is_refused_for_one_that_runs() {
    at_home(
        "host::open::tests::what_only_a_new_process_can_give_a_session_is_refused_for_one_that_runs",
        |root| async move {
            let hosts = hosts(&root);
            let session = hosts.open(&saved(&root), true).await;
            let session = session.expect("it opens").session;
            let stored = || Asked::Stored {
                id: session.id(),
                model: None,
            };
            let with = |change: fn(&mut Start)| {
                let mut start = asked(stored());
                change(&mut start);
                start
            };
            for (flag, start) in [
                ("--read-only", with(|start| start.read_only = true)),
                (
                    "--agent",
                    with(|start| start.agent = Some("reviewer".to_owned())),
                ),
                ("--simple", with(|start| start.given.simple = true)),
            ] {
                let refused = hosts.open(&start, true).await.unwrap_err().to_string();
                assert!(refused.contains("runs already"), "{refused}");
                assert!(refused.contains(flag), "{refused}");
                assert!(refused.contains("servo session stop"), "{refused}");
            }
            assert_eq!(session.activity().surfaces, Some(1), "none was let in");
            end(&root, &session).await;
        },
    );
}

/// Whoever mistypes a model has not lost their terminal, for which the session would end.
#[test]
fn a_session_goes_on_after_a_terminal_that_could_not_open_it() {
    at_home(
        "host::open::tests::a_session_goes_on_after_a_terminal_that_could_not_open_it",
        |root| async move {
            let config = root.join("home/.servo/config.json");
            let said = std::fs::read_to_string(&config).expect("a config");
            let mut said: serde_json::Value = serde_json::from_str(&said).expect("JSON");
            said["session"] = serde_json::json!({ "on_disconnect": "stop" });
            std::fs::write(&config, said.to_string()).expect("written");

            let hosts = hosts(&root);
            let session = hosts.open(&saved(&root), true).await;
            let session = session.expect("it opens").session;
            let host = pid(&root, &*session);
            session.leave().await.expect("it is left");

            let of = |model: Option<&str>| {
                asked(Asked::Stored {
                    id: session.id(),
                    model: model.map(str::to_owned),
                })
            };
            hosts
                .open(&of(Some("nobody/knows")), true)
                .await
                .unwrap_err();
            tokio::time::sleep(Duration::from_secs(1)).await;
            let again = hosts.open(&of(None), true).await.expect("it is joined");
            assert_eq!(pid(&root, &*again.session), host, "it never ended");
            end(&root, &again.session).await;
        },
    );
}

/// Each finds no host and starts one, and only one of those gets the session.
/// It takes a model only between turns, and nobody waits for that.
#[test]
fn a_session_at_work_is_joined_at_once_and_told_the_rest_later() {
    at_home(
        "host::open::tests::a_session_at_work_is_joined_at_once_and_told_the_rest_later",
        |root| async move {
            // A model that never answers.
            let model = std::net::TcpListener::bind("127.0.0.1:0").expect("bound");
            let address = model.local_addr().expect("an address").to_string();
            let config = root.join("home/.servo/config.json");
            let text = std::fs::read_to_string(&config).expect("a config");
            let text = text.replace("https://api.example.test", &format!("http://{address}"));
            std::fs::write(&config, text).expect("written");

            let hosts = hosts(&root);
            let start = saved(&root);
            let first = hosts.open(&start, true).await.expect("it opens").session;
            first.send(Input::new("work")).await.expect("it is sent");
            eventually("it is at work", || first.activity().busy).await;

            let mut again = asked(Asked::Stored {
                id: first.id(),
                model: Some("mock/other".to_owned()),
            });
            again.effort = effort("low");
            again.permissions = Some(PermissionMode::Manual);
            let began = Instant::now();
            let joined = hosts.open(&again, true).await.expect("it is joined");
            assert!(
                began.elapsed() < Duration::from_secs(5),
                "{:?}",
                began.elapsed()
            );
            let [warning] = &joined.warnings[..] else {
                panic!("{:?}", joined.warnings);
            };
            assert!(warning.message.contains("-m and --effort"), "{warning:?}");
            let joined = joined.session;
            let permissions = joined.permissions().await.expect("a report");
            assert_eq!(permissions.mode, PermissionMode::Manual);
            assert_eq!(joined.model(), "mock/scenario");

            joined.interrupt().await.expect("it stops");
            eventually("it has the model", || joined.model() == "mock/other").await;
            eventually("it has the effort", || {
                joined.reasoning().effort.as_deref() == Some("low")
            })
            .await;
            end(&root, &joined).await;
        },
    );
}

/// The host moves to the folder of its session, and a relative home must not move with it.
#[test]
fn a_host_keeps_a_home_that_is_a_relative_path() {
    at_home_with(
        "host::open::tests::a_host_keeps_a_home_that_is_a_relative_path",
        &[("SERVO_HOME", "../home/.servo")],
        |root| async move {
            let folder = root.join("far/away");
            std::fs::create_dir_all(&folder).expect("a folder");
            let hosts = Hosts::new("../home/.servo".into(), program(&root));
            let start = asked(new_in(folder));
            let session = hosts.open(&start, true).await.expect("it opens").session;
            let record = files(&root).find(&session.id()).expect("it can be read");
            let record = record.expect("it is where it was asked for");
            assert!(record.socket.is_absolute(), "{:?}", record.socket);
            end(&root, &session).await;
        },
    );
}

#[test]
fn two_who_open_a_session_at_once_share_one_host() {
    at_home(
        "host::open::tests::two_who_open_a_session_at_once_share_one_host",
        |root| async move {
            let start = saved(&root);
            let (one, other) = (hosts(&root), hosts(&root));
            let (one, other) = tokio::join!(one.open(&start, true), other.open(&start, true));
            let one = one.expect("it opens").session;
            let other = other.expect("it opens").session;
            assert_eq!(files(&root).list().expect("read").hosts.len(), 1);
            end(&root, &one).await;
            assert!(other.activity().ended);
        },
    );
}

/// The system can take longer to let a program run for the first time than a session is
/// waited for, and another one that starts it has the session by then.
#[test]
fn a_session_is_waited_for_after_a_host_that_was_slow_to_run() {
    at_home(
        "host::open::tests::a_session_is_waited_for_after_a_host_that_was_slow_to_run",
        |root| async move {
            let start = saved(&root);
            let host = std::fs::read_to_string(program(&root)).expect("a script");
            let host = host.trim_start_matches("#!/bin/sh\n");
            let ran = root.join("ran");
            let slow = format!("[ -e '{0}' ] || {{ sleep 4; touch '{0}'; }}", ran.display());
            let mut hosts = Hosts::new(
                root.join("home/.servo"),
                scripted(&root, &format!("{slow}\n{host}")),
            );
            hosts.patience = Duration::from_secs(3);
            let held = hold(&root);
            let freed = async {
                while !ran.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                drop(held);
            };
            let (opened, ()) = tokio::join!(hosts.open(&start, true), freed);
            end(&root, &opened.expect("it is free now").session).await;
        },
    );
}

#[test]
fn a_session_that_another_process_has_is_waited_for_and_then_given_up() {
    at_home(
        "host::open::tests::a_session_that_another_process_has_is_waited_for_and_then_given_up",
        |root| async move {
            let start = saved(&root);
            let mut hosts = hosts(&root);
            let held = hold(&root);

            hosts.patience = Duration::from_millis(500);
            let refused = hosts.open(&start, true).await.unwrap_err();
            let Error::Locked(refused) = refused else {
                panic!("it is held: {refused}");
            };
            assert!(
                refused.contains(&std::process::id().to_string()),
                "{refused}"
            );
            assert!(files(&root).list().expect("read").hosts.is_empty());

            hosts.patience = SOON;
            let freed = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                drop(held);
            };
            let (opened, ()) = tokio::join!(hosts.open(&start, true), freed);
            end(&root, &opened.expect("it is free now").session).await;
        },
    );
}

/// A host that is on its way out still has its file and the session for a moment.
#[test]
fn a_host_that_ends_is_waited_for() {
    at_home(
        "host::open::tests::a_host_that_ends_is_waited_for",
        |root| async move {
            let start = saved(&root);
            let opened = hosts(&root)
                .open(&start, true)
                .await
                .expect("it opens")
                .session;
            let mut record = files(&root)
                .find(&opened.id())
                .expect("read")
                .expect("a host");
            end(&root, &opened).await;

            for state in [HostState::Ending, HostState::Idle] {
                let held = hold(&root);
                // The socket goes first, so nobody can be reached there.
                record.state = state;
                record.pid = std::process::id();
                let file = files(&root).publish(&record).expect("published");
                let gone = async {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    file.remove().expect("removed");
                    drop(held);
                };
                let hosts = hosts(&root);
                let (opened, ()) = tokio::join!(hosts.open(&start, true), gone);
                let opened = opened.expect("another host has it").session;
                assert_ne!(pid(&root, &*opened), std::process::id());
                end(&root, &opened).await;
            }
        },
    );
}

#[test]
fn a_session_that_cannot_be_opened_says_why() {
    at_home(
        "host::open::tests::a_session_that_cannot_be_opened_says_why",
        |root| async move {
            let mut start = asked(new_in(root.join("project")));
            let absent = Hosts::new(root.join("home/.servo"), root.join("no/servo"));
            let absent = absent.open(&start, true).await.unwrap_err();
            assert!(absent.to_string().contains("no/servo"), "{absent}");

            start.session = Asked::New {
                cwd: Some(root.join("project")),
                model: Some("nobody/knows".to_owned()),
                worktree: servo_agent_sdk::WorktreeChoice::Off,
                unsaved: false,
            };
            let refused = hosts(&root)
                .open(&start, true)
                .await
                .unwrap_err()
                .to_string();
            // Its own words, with what to do about it.
            assert!(
                refused.contains("nobody") && refused.contains('('),
                "{refused}"
            );
        },
    );
}

/// What a terminal says of a session that it could not open.
async fn refused(hosts: &Hosts, start: &Start) -> String {
    hosts.open(start, true).await.unwrap_err().to_string()
}

/// Store `id` as an agent that `parent` started.
fn saved_agent(root: &Path, id: &str, parent: &str) -> Start {
    store_session(root, id, &root.join("project").to_string_lossy());
    let log = root
        .join("home/.servo/sessions")
        .join(id)
        .join("events.jsonl");
    let text = std::fs::read_to_string(&log).expect("a log");
    let agent = format!("\"depth\":1,\"parent_id\":\"{parent}\"");
    let changed = text.replacen("\"depth\":0", &agent, 1);
    assert_ne!(changed, text);
    std::fs::write(&log, changed).expect("written");
    asked(Asked::Stored {
        id: SessionId::new(id),
        model: None,
    })
}

#[test]
fn an_agent_that_runs_is_named_with_the_session_it_runs_in() {
    at_home(
        "host::open::tests::an_agent_that_runs_is_named_with_the_session_it_runs_in",
        |root| async move {
            const AGENT: &str = "20261218-100000-a001";
            const BELOW: &str = "20261218-100000-a002";
            const ALONE: &str = "20261218-100000-a003";
            saved(&root);
            let agent = saved_agent(&root, AGENT, STORED);
            let below = saved_agent(&root, BELOW, AGENT);
            let alone = saved_agent(&root, ALONE, "20261218-100000-gone");
            let store = SessionStore::new(root.join("home/.servo"));
            let locks = [AGENT, BELOW, ALONE]
                .map(|id| store.lock_only(&SessionId::new(id)).expect("it is free"));
            let mut hosts = hosts(&root);
            hosts.patience = Duration::from_millis(100);
            let (file, _listener) = posing(&root, std::process::id());

            for (start, id) in [(&agent, AGENT), (&below, BELOW)] {
                let error = hosts.open(start, true).await.unwrap_err();
                assert!(matches!(error, Error::Locked(_)), "{error:?}");
                let why = Fail::read(error.message(), "none");
                assert!(why.problem().contains(id), "{why:?}");
                let runs_in = format!("runs in session {STORED}");
                assert!(why.problem().contains(&runs_in), "{why:?}");
                let way = format!("servo session resume {STORED}");
                assert!(why.hint().contains(&way), "{why:?}");
            }
            // Its parent is not what holds it.
            let why = refused(&hosts, &alone).await;
            assert!(why.contains("is open in another servo process"), "{why}");
            file.remove().expect("removed");

            // Another process than this one, which has the agent, runs the parent.
            let (file, _listener) = posing(&root, std::os::unix::process::parent_id());
            let why = refused(&hosts, &agent).await;
            assert!(why.contains("is open in another servo process"), "{why}");
            file.remove().expect("removed");
            drop(locks);
        },
    );
}

#[test]
fn a_host_that_hangs_is_named_with_what_ends_it() {
    at_home(
        "host::open::tests::a_host_that_hangs_is_named_with_what_ends_it",
        |root| async move {
            let start = saved(&root);
            let hosts = hosts(&root);
            let first = hosts.open(&start, true).await.expect("it opens").session;
            let host = pid(&root, &*first);
            hang(host).await;

            let asked = Instant::now();
            let why = refused(&hosts, &start).await;
            assert!(asked.elapsed() < SOON, "{:?}", asked.elapsed());
            assert!(why.contains("does not answer"), "{why}");
            assert!(why.contains(&host.to_string()), "{why}");
            assert!(
                why.contains(&format!("servo session stop {STORED}")),
                "{why}"
            );

            kill(Pid::from_raw(host.cast_signed()), Signal::SIGCONT).expect("it is ours");
            end(&root, &first).await;
        },
    );
}

#[test]
fn a_host_of_another_protocol_is_named_with_its_version() {
    at_home(
        "host::open::tests::a_host_of_another_protocol_is_named_with_its_version",
        |root| async move {
            let start = saved(&root);
            let held = hold(&root);
            // An older one and a newer one.
            for protocol in [0, 7] {
                let (file, listener) = posing(&root, std::process::id());
                let host = std::thread::spawn(move || {
                    let (mut stream, _) = listener.accept().expect("somebody connects");
                    let mut lines = BufReader::new(stream.try_clone().expect("cloned")).lines();
                    let hello = lines.next().expect("a line").expect("text");
                    let hello: serde_json::Value = serde_json::from_str(&hello).expect("JSON");
                    let welcome = serde_json::json!({
                        "jsonrpc": "2.0", "id": hello["id"],
                        "result": {
                            "protocol": protocol, "version": "9.9.9", "session_id": STORED,
                            "running": {"turn": true, "queued": 0, "jobs": 0},
                        },
                    });
                    writeln!(stream, "{welcome}").expect("written");
                    lines.next().is_none()
                });
                let why = refused(&hosts(&root), &start).await;
                assert!(why.contains("Servo 9.9.9"), "{why}");
                assert!(
                    why.contains(&format!("servo session stop {STORED}")),
                    "{why}"
                );
                assert!(
                    host.join().expect("it answered"),
                    "it is asked nothing more"
                );
                file.remove().expect("removed");
            }
            drop(held);
        },
    );
}

#[test]
fn nothing_is_said_to_a_process_that_is_not_the_host() {
    at_home(
        "host::open::tests::nothing_is_said_to_a_process_that_is_not_the_host",
        |root| async move {
            let start = saved(&root);
            let (file, listener) = posing(&root, std::os::unix::process::parent_id());
            let why = refused(&hosts(&root), &start).await;
            assert!(why.contains(STORED), "{why}");
            let us = format!("process {} listens at its socket", std::process::id());
            assert!(why.contains(&us), "{why}");
            let (mut stream, _) = listener.accept().expect("somebody connected");
            let mut heard = String::new();
            stream.read_to_string(&mut heard).expect("it is closed");
            assert_eq!(heard, "");
            file.remove().expect("removed");
        },
    );
}

/// Both in the same moment, in either order, with something to set on the way. The session
/// that is joined can end right after, and then the next one opens it.
#[test]
fn a_session_opens_at_the_very_moment_its_host_ends() {
    at_home(
        "host::open::tests::a_session_opens_at_the_very_moment_its_host_ends",
        |root| async move {
            let mut start = saved(&root);
            start.effort = effort("low");
            start.permissions = Some(PermissionMode::Manual);
            let hosts = hosts(&root);
            let mut session = hosts.open(&start, true).await.expect("it opens").session;
            for round in 0..20_u64 {
                let stop = async {
                    tokio::time::sleep(Duration::from_millis(round % 10)).await;
                    session.stop().await
                };
                let (stopped, opened) = tokio::join!(stop, hosts.open(&start, true));
                stopped.unwrap_or_else(|error| panic!("round {round}: it ends: {error}"));
                opened.unwrap_or_else(|error| panic!("round {round}: it opens: {error}"));
                let next = hosts.open(&start, true).await;
                session = next
                    .unwrap_or_else(|error| panic!("round {round}: it opens again: {error}"))
                    .session;
            }
            end(&root, &session).await;
        },
    );
}

/// A script has something to tell a session, or waits for it. It is no surface of it, and
/// only the first of the two starts anything.
#[test]
fn a_script_reaches_the_session_that_runs_and_is_no_surface_of_it() {
    at_home(
        "host::open::tests::a_script_reaches_the_session_that_runs_and_is_no_surface_of_it",
        |root| async move {
            saved(&root);
            let id = SessionId::new(STORED);
            let mut hosts = hosts(&root).of(ClientKind::Script);
            hosts.patience = Duration::from_millis(300);
            assert!(hosts.running(&id).await.expect("a look").is_none());
            assert!(
                files(&root).find(&id).expect("a look").is_none(),
                "none is started"
            );

            let held = hold(&root);
            let refused = hosts.running(&id).await.map(drop).unwrap_err();
            let pid = std::process::id().to_string();
            assert!(refused.message().contains(&pid), "{refused:?}");
            drop(held);

            // One that is ending takes as long as its hooks do.
            let ending = host(STORED, HostState::Ending);
            let file = files(&root).publish(&ending).expect("published");
            let looks = timeout(hosts.patience * 3, hosts.running(&id)).await;
            assert!(looks.is_err(), "it is not over");
            file.remove().expect("removed");
            assert!(hosts.running(&id).await.expect("a look").is_none());

            let policy = ProjectConfigPolicy::RequireTrust;
            let opened = hosts.open_stored(id.clone(), Vec::new(), policy).await;
            let opened = opened.expect("it opens").session;
            let joined = hosts.running(&id).await.expect("a look").expect("it runs");
            assert_eq!(joined.id(), id);
            // The two of them are told of before the one that shows it.
            let surface = Hosts::new(root.join("home/.servo"), program(&root));
            let shown = surface.open_stored(id.clone(), Vec::new(), policy).await;
            let _shown = shown.expect("it is joined");
            let surfaces = || {
                let host = files(&root).find(&id).expect("a look");
                host.expect("it runs").surfaces
            };
            eventually("the surface is counted", || surfaces() > 0).await;
            assert_eq!(surfaces(), 1);
            end(&root, &opened).await;
        },
    );
}

/// Git may need longer for a large checkout than a host that is stuck is waited for.
#[test]
fn a_host_that_makes_a_worktree_has_longer_to_answer() {
    let new = |worktree| {
        asked(Asked::New {
            cwd: None,
            model: None,
            worktree,
            unsaved: false,
        })
    };
    let made = new(WorktreeChoice::New(None));
    assert_eq!(patience(&made), PATIENCE_WITH_GIT);
    let mut plain = new(WorktreeChoice::Auto);
    assert_eq!(patience(&plain), PATIENCE);
    // Its definition can ask for a worktree.
    plain.agent = Some("builder".to_owned());
    assert_eq!(patience(&plain), PATIENCE_WITH_GIT);
    let mut stored = asked(Asked::Stored {
        id: SessionId::new("01JR0000000000000000000HST"),
        model: None,
    });
    assert_eq!(patience(&stored), PATIENCE);
    stored.agent = Some("builder".to_owned());
    assert_eq!(patience(&stored), PATIENCE);
}
