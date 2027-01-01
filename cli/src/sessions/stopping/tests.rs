use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use servo_agent_core::host::HostState;

use super::*;
use crate::host::tests::{STORED, at_home, eventually, files, hang, running, runs, scripted};
use crate::tests::store_session;

fn stopping(root: &Path) -> Stopping {
    let home = root.join("home/.servo");
    Stopping {
        store: SessionStore::new(&home),
        files: HostFiles::new(&home),
        home,
        patience: Duration::from_secs(20),
    }
}

/// What is said of each session, the ones that ended first.
async fn said(stopping: Stopping, ids: &[&str], all: bool) -> (Vec<String>, Vec<String>) {
    let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    let (mut done, mut refused) = (Vec::new(), Vec::new());
    let each = stopping.each(&ids, all, |said| {
        match said {
            Ok(line) => done.push(line),
            Err(why) => refused.push(why.message().to_owned()),
        }
        Ok(())
    });
    each.await.expect("the hosts can be looked for");
    done.sort();
    refused.sort();
    (done, refused)
}

fn sorted(mut lines: Vec<String>) -> Vec<String> {
    lines.sort();
    lines
}

fn pid(root: &Path, session: &SessionId) -> u32 {
    let host = files(root).find(session).expect("it can be read");
    host.expect("it has a host").pid
}

/// A process that is no host and that nobody but the test ends.
struct Bystander(Child);

impl Bystander {
    fn start() -> Self {
        let sleeping = Command::new("/bin/sleep").arg("60").spawn();
        Self(sleeping.expect("it starts"))
    }
}

impl Drop for Bystander {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What a host file could say, for a session that is stored.
fn record(root: &Path, pid: u32, socket: PathBuf) -> HostRecord {
    store_session(root, STORED, "/elsewhere");
    let mut record = crate::sessions::running::tests::host(STORED, HostState::Idle);
    record.pid = pid;
    record.socket = socket;
    record
}

/// Where the hosts of `root` have their sockets. The path of one has to be short.
fn sockets(root: &Path) -> PathBuf {
    let folder = servo_agent_core::connection::socket_path();
    let folder = folder.parent().and_then(Path::file_name);
    let folder = root.join("home/.servo/run").join(folder.expect("a folder"));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .expect("made");
    folder
}

#[test]
fn a_session_is_ended_by_the_start_of_its_id() {
    at_home(
        "sessions::stopping::tests::a_session_is_ended_by_the_start_of_its_id",
        |root| async move {
            let one = running(&root, root.join("project")).await;
            let other = running(&root, root.join("project")).await;
            let (one_pid, other_pid) = (pid(&root, &one), pid(&root, &other));

            // Two that start in the same moment differ only in the end of their ids.
            let start = one.as_str()[..25].to_lowercase();
            let (done, refused) = said(stopping(&root), &[&start, one.as_str()], false).await;
            assert_eq!(refused, [] as [&str; 0]);
            assert_eq!(done, [format!("Stopped {one}.")], "once");
            eventually("its process is gone", || !runs(one_pid)).await;
            assert!(runs(other_pid));

            store_session(&root, STORED, "/elsewhere");
            let (done, _) = said(stopping(&root), &[STORED], false).await;
            assert_eq!(done, [format!("{STORED} is not running.")]);

            let (done, refused) = said(stopping(&root), &[], true).await;
            assert_eq!(refused, [] as [&str; 0]);
            assert_eq!(done, [format!("Stopped {other}.")]);
            eventually("its process is gone", || !runs(other_pid)).await;
            let (done, refused) = said(stopping(&root), &[], true).await;
            assert_eq!(refused, [] as [&str; 0]);
            assert_eq!(done, ["No session is running."]);
        },
    );
}

#[test]
fn one_that_is_not_known_keeps_no_other_from_ending() {
    at_home(
        "sessions::stopping::tests::one_that_is_not_known_keeps_no_other_from_ending",
        |root| async move {
            let id = running(&root, root.join("project")).await;
            let ids = ["zzz", id.as_str(), "no/id"];
            let (done, refused) = said(stopping(&root), &ids, false).await;
            assert_eq!(done, [format!("Stopped {id}.")]);
            assert_eq!(refused.len(), 2, "{refused:?}");
            assert!(refused[1].contains("zzz"), "{refused:?}");

            store_session(&root, STORED, "/elsewhere");
            store_session(&root, &STORED.replace("HST", "HSU"), "/elsewhere");
            let (_, refused) = said(stopping(&root), &["01JR"], false).await;
            assert!(refused[0].contains("01JR"), "{refused:?}");
            assert!(refused[0].contains(STORED), "{refused:?}");
        },
    );
}

#[test]
fn one_that_hangs_is_killed() {
    at_home(
        "sessions::stopping::tests::one_that_hangs_is_killed",
        |root| async move {
            let hung = running(&root, root.join("project")).await;
            let other = running(&root, root.join("project")).await;
            let pid = pid(&root, &hung);
            hang(pid).await;

            let mut stopping = stopping(&root);
            stopping.patience = Duration::from_secs(3);
            let (done, refused) = said(stopping, &[], true).await;
            assert_eq!(refused, [] as [&str; 0]);
            let killed = format!("Killed {hung}, which had not ended after 3 seconds.");
            assert_eq!(done, sorted(vec![killed, format!("Stopped {other}.")]));
            assert!(!runs(pid));
            // What it held is free.
            let store = SessionStore::new(root.join("home/.servo"));
            assert_eq!(store.holder(&hung).expect("it is there"), None);
        },
    );
}

/// A file outlives its host when that crashed, and another process can have the number by
/// then. Such a file also is what any program of the owner could write.
#[test]
fn a_process_that_is_not_the_host_is_never_killed() {
    at_home(
        "sessions::stopping::tests::a_process_that_is_not_the_host_is_never_killed",
        |root| async move {
            let bystander = Bystander::start();
            let pid = bystander.0.id();
            let ran = root.join("ran");
            let trap = scripted(&root, &format!("touch '{}'", ran.display()));

            // Nobody listens, somebody else does, and it is somewhere else altogether.
            let unheard = sockets(&root).join("0.sock");
            let ours = sockets(&root).join("1.sock");
            let _listener = UnixListener::bind(&ours).expect("bound");
            let elsewhere = root.join("s.sock");
            let _other = UnixListener::bind(&elsewhere).expect("bound");
            for (socket, why) in [
                (unheard, "could not be reached"),
                (ours, "listens at its socket, and not its own"),
                (elsewhere, "folder"),
            ] {
                let mut record = record(&root, pid, socket);
                record.program = trap.clone();
                let file = files(&root).publish(&record).expect("published");
                for (ids, all) in [(&[STORED][..], false), (&[], true)] {
                    let mut stopping = stopping(&root);
                    stopping.patience = Duration::from_millis(300);
                    let (done, refused) = said(stopping, ids, all).await;
                    assert_eq!(done, [] as [&str; 0]);
                    assert!(refused[0].contains(STORED), "{refused:?}");
                    assert!(refused[0].contains(why), "{refused:?}");
                    assert!(refused[0].contains(&pid.to_string()), "{refused:?}");
                }
                file.remove().expect("removed");
            }
            assert!(runs(pid), "it is not ours to end");
            assert!(!ran.exists(), "nothing runs the program of a file");
        },
    );
}

#[test]
fn a_session_that_no_host_runs_is_named_and_goes_on() {
    at_home(
        "sessions::stopping::tests::a_session_that_no_host_runs_is_named_and_goes_on",
        |root| async move {
            store_session(&root, STORED, "/elsewhere");
            let stopping = || {
                let mut stopping = stopping(&root);
                stopping.patience = Duration::from_millis(300);
                stopping
            };
            let held = stopping().store.lock_only(&SessionId::new(STORED));
            let (done, refused) = said(stopping(), &[STORED], false).await;
            assert_eq!(done, [] as [&str; 0]);
            let pid = std::process::id().to_string();
            assert!(
                refused[0].contains(STORED) && refused[0].contains(&pid),
                "{refused:?}"
            );
            let (done, _) = said(stopping(), &[], true).await;
            assert_eq!(done, ["No session is running."]);
            drop(held);

            // An agent's session is open in the process of the one that started it.
            let agent = STORED.replace("HST", "HSU");
            store_session(&root, &agent, "/elsewhere");
            let log = root.join(format!("home/.servo/sessions/{agent}/events.jsonl"));
            let written = std::fs::read_to_string(&log).expect("a log");
            let parent = format!("\"depth\":1,\"parent_id\":\"{STORED}\"");
            let written = written.replacen("\"depth\":0", &parent, 1);
            std::fs::write(&log, written).expect("written");
            let _held = stopping().store.lock_only(&SessionId::new(&agent));
            let (_, refused) = said(stopping(), &[&agent], false).await;
            assert!(
                refused[0].contains(&format!("servo session stop {STORED}")),
                "{refused:?}"
            );
        },
    );
}

/// It ends by itself while it is asked to.
#[test]
fn one_that_ends_meanwhile_is_no_failure() {
    at_home(
        "sessions::stopping::tests::one_that_ends_meanwhile_is_no_failure",
        |root| async move {
            // Its socket goes first, and the file a moment later.
            let record = record(&root, std::process::id(), sockets(&root).join("0.sock"));
            let file = files(&root).publish(&record).expect("published");
            let gone = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                file.remove().expect("removed");
            };
            let ((done, refused), ()) = tokio::join!(said(stopping(&root), &[STORED], false), gone);
            assert_eq!(refused, [] as [&str; 0]);
            assert_eq!(done, [format!("Stopped {STORED}.")]);
        },
    );
}

/// A host of another version is told to end in the words that never change.
#[test]
fn a_host_of_another_protocol_is_ended() {
    at_home(
        "sessions::stopping::tests::a_host_of_another_protocol_is_ended",
        |root| async move {
            let record = record(&root, std::process::id(), sockets(&root).join("0.sock"));
            let listener = UnixListener::bind(&record.socket).expect("bound");
            let file = files(&root).publish(&record).expect("published");
            let host = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("somebody connects");
                let mut lines = BufReader::new(stream.try_clone().expect("cloned")).lines();
                let mut next = || {
                    let line = lines.next().expect("a line").expect("text");
                    serde_json::from_str::<serde_json::Value>(&line).expect("JSON")
                };
                let hello = next();
                let welcome = serde_json::json!({
                    "jsonrpc": "2.0", "id": hello["id"],
                    "result": {
                        "protocol": servo_agent_plugin_sdk::protocol::connection::PROTOCOL + 1, "version": "9.9.9", "session_id": STORED,
                        "running": {"turn": true, "queued": 0, "jobs": 0},
                    },
                });
                writeln!(stream, "{welcome}").expect("written");
                let stop = next();
                file.remove().expect("removed");
                let done = serde_json::json!({"jsonrpc": "2.0", "id": stop["id"], "result": {}});
                writeln!(stream, "{done}").expect("written");
                stop["method"].clone()
            });
            let (done, refused) = said(stopping(&root), &[STORED], false).await;
            assert_eq!(refused, [] as [&str; 0]);
            assert_eq!(done, [format!("Stopped {STORED}.")]);
            assert_eq!(host.join().expect("it answered"), "stop");
        },
    );
}

/// A process that has `session` open, and ignores the signal that asks it to end.
fn stuck(stopping: &Stopping, session: &str) -> Bystander {
    let lock = stopping.store.root().join(session);
    let lock = lock.join(servo_agent_plugin_sdk::LOCK_FILE);
    let mut lock = std::fs::File::create(lock).expect("its lock");
    lock.lock().expect("held");
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "trap '' TERM; echo ready; exec sleep 60"]);
    command.stdin(lock.try_clone().expect("the lock"));
    command.stdout(std::process::Stdio::piped());
    let mut stuck = Bystander(command.spawn().expect("it starts"));
    let said = stuck.0.stdout.take().expect("its output");
    let ready = BufReader::new(said).lines().next().expect("a line");
    assert_eq!(ready.expect("text"), "ready");
    writeln!(lock, "{}", stuck.0.id()).expect("its number");
    stuck
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_does_not_let_go_of_its_session_is_killed() {
    let root = tempfile::tempdir().expect("a folder");
    store_session(root.path(), STORED, "/elsewhere");
    let mut stopping = stopping(root.path());
    stopping.patience = Duration::from_millis(100);
    let mut stuck = stuck(&stopping, STORED);
    let open = stopping.open().expect("what is open");
    assert_eq!((open.len(), open.hosts.len()), (1, 0));
    let mut lines = Vec::new();
    let mut said = |line| {
        lines.push(line);
        Ok(())
    };
    let ended = stopping.end_held(&mut said).await;
    ended.expect("it is killed");
    let killed = format!("Killed {STORED}, which had not ended after 0.1 seconds.");
    assert_eq!(lines, [killed]);
    let status = stuck.0.wait().expect("it is ours");
    assert!(!status.success());
    assert_eq!(stopping.open().expect("what is open").len(), 0);
}

#[test]
fn a_number_that_is_no_single_other_process_is_never_signalled() {
    for pid in [0, 1, std::process::id(), u32::MAX, 1 << 31] {
        assert_eq!(other_process(pid), None, "{pid}");
    }
}
