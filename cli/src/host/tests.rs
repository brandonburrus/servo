use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use servo_agent_core::connection::{Client, RemoteSession};
use servo_agent_core::host::HostFile;
use servo_agent_core::{LoadedConfig, LockedDir, ProjectConfigPolicy};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello};
use servo_agent_plugin_sdk::{ReasoningEffort, SessionId, SessionRef as _, WorktreeChoice};
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;

use super::start::{Launched, Starting, launch};
use super::*;
use crate::app::Given;
use crate::checkouts::{Checkouts, names_project_skill};
use crate::tests::{ThrowawayHome, in_throwaway_home, store_session};

pub(crate) const SOON: Duration = Duration::from_secs(20);

/// The provider is the one [`store_session`] says its session ran on.
const CONFIG: &str = r#"{
    "model": {"default": "mock/scenario"},
    "providers": {
        "mock": {
            "base_url": "https://api.example.test/v1",
            "api_key_env": "PATH",
            "capabilities": {"reasoning": {"efforts": ["low", "high"]}}
        }
    }
}"#;

pub(crate) const STORED: &str = "01JR0000000000000000000HST";

/// The process [`program`] starts: a host whose answer goes where the script put its
/// standard output, since the test harness writes to its own.
#[test]
fn hosting_child() {
    if std::env::var_os("SERVO_CLI_TEST_HOST").is_none() {
        return;
    }
    let answers = File::options().write(true).open("/dev/fd/3");
    dup2_stdout(answers.expect("somebody reads the answer")).expect("an answer goes there");
    let code = crate::dispatch("servo", std::iter::once("servo-host".into()));
    // Not by the harness, which would say that a test failed.
    std::process::exit(i32::from(code != ExitCode::SUCCESS));
}

/// A program in `root` that is a host whatever it is started as.
pub(crate) fn program(root: &Path) -> PathBuf {
    let this = std::env::current_exe().expect("this binary");
    let script = format!(
        "exec 3>&1 >/dev/null\nSERVO_CLI_TEST_HOST=1 exec '{}' \
         host::tests::hosting_child --exact --nocapture --test-threads=1",
        this.display()
    );
    scripted(root, &script)
}

/// A program in `root` that does what `script` says.
///
/// What a host shows a notification with is replaced by programs that do nothing, or one
/// that nobody attached to would put it on the screen of whoever runs the tests.
pub(crate) fn scripted(root: &Path, script: &str) -> PathBuf {
    let notifiers = root.join("notifiers");
    std::fs::create_dir_all(&notifiers).expect("a folder");
    for name in ["osascript", "notify-send"] {
        executable(notifiers.join(name), "exit 0");
    }
    let path = format!("PATH='{}':\"$PATH\"", notifiers.display());
    executable(root.join("servo"), &format!("{path}\n{script}"))
}

fn executable(path: PathBuf, script: &str) -> PathBuf {
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("write");
    let mut mode = std::fs::metadata(&path).expect("it is there").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
    std::fs::set_permissions(&path, mode).expect("it can be run");
    path
}

/// Run `body` with a home of its own, a config that names a model, and a runtime.
pub(crate) fn at_home<F: Future<Output = ()>>(test: &str, body: impl FnOnce(PathBuf) -> F) {
    at_home_with(test, &[], body);
}

/// [`at_home`] with `env` set beside what it sets itself.
pub(crate) fn at_home_with<F: Future<Output = ()>>(
    test: &str,
    env: &[(&str, &str)],
    body: impl FnOnce(PathBuf) -> F,
) {
    let env = [&[("SERVO_MODELS_DEV_URL", "")], env].concat();
    in_throwaway_home(test, &env, |root| {
        std::fs::write(root.join("home/.servo/config.json"), CONFIG).expect("write");
        crate::driving_runtime()
            .expect("a runtime")
            .block_on(body(root.to_path_buf()));
    });
}

/// Store the session `id`, which the session `parent` started as an agent.
pub(super) fn store_agent(root: &Path, id: &str, parent: &str) {
    crate::tests::store_session(root, id, &root.join("project").to_string_lossy());
    let log = root
        .join("home/.servo/sessions")
        .join(id)
        .join("events.jsonl");
    let text = std::fs::read_to_string(&log).expect("a log");
    let agent = format!("\"depth\":1,\"parent_id\":\"{parent}\"");
    let changed = text.replacen("\"depth\":0", &agent, 1);
    assert_ne!(changed, text);
    std::fs::write(&log, changed).expect("written");
}

/// Start a host for a new session in `cwd`, and let it go on by itself.
pub(crate) async fn running(root: &Path, cwd: PathBuf) -> SessionId {
    let (starting, ready) = ready(root, new_in(cwd)).await;
    starting.let_go();
    ready.session
}

pub(super) fn asked(session: Asked) -> Start {
    Start::plain(session, Given::default(), ProjectConfigPolicy::RequireTrust)
}

pub(super) fn effort(level: &str) -> Option<ReasoningEffort> {
    Some(ReasoningEffort::parse(level).expect("a level"))
}

pub(super) fn new_in(cwd: PathBuf) -> Asked {
    Asked::New {
        cwd: Some(cwd),
        model: None,
        worktree: WorktreeChoice::Off,
        unsaved: false,
    }
}

pub(super) fn stored() -> Asked {
    Asked::Stored {
        id: SessionId::new(STORED),
        model: None,
    }
}

async fn ready(root: &Path, session: Asked) -> (Starting, Ready) {
    let launched = launch(Command::new(program(root)), &asked(session), SOON).await;
    match launched {
        Ok(Launched::Ready(starting, ready)) => (starting, ready),
        other => panic!("it is ready: {other:?}"),
    }
}

/// This process has the stored session, and is no host of it.
pub(crate) fn hold(root: &Path) -> LockedDir {
    let store = SessionStore::new(root.join("home/.servo"));
    store
        .lock_only(&SessionId::new(STORED))
        .expect("it is free")
}

/// Publish a host of the stored session that is this process, and listen where it says.
pub(crate) fn posing(root: &Path, pid: u32) -> (HostFile, UnixListener) {
    posing_in(root, pid, HostState::Working)
}

pub(crate) fn posing_in(root: &Path, pid: u32, state: HostState) -> (HostFile, UnixListener) {
    let folder = servo_agent_core::connection::socket_path();
    let folder = folder.parent().and_then(Path::file_name);
    let folder = root.join("home/.servo/run").join(folder.expect("a folder"));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .expect("made");
    let mut record = crate::sessions::running::tests::host(STORED, state);
    record.pid = pid;
    record.socket = folder.join("0.sock");
    // What one before it left there.
    let _ = std::fs::remove_file(&record.socket);
    let listener = UnixListener::bind(&record.socket).expect("bound");
    let file = files(root).publish(&record).expect("published");
    (file, listener)
}

pub(crate) fn files(root: &Path) -> HostFiles {
    HostFiles::new(&root.join("home/.servo"))
}

pub(crate) async fn eventually(what: &str, so: impl Fn() -> bool) {
    let give_up = Instant::now() + SOON;
    while !so() {
        assert!(Instant::now() < give_up, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Whether the process `pid` is running, and not only waiting to be cleared away.
pub(crate) fn runs(pid: u32) -> bool {
    let state = state(pid);
    !state.is_empty() && !state.starts_with('Z')
}

/// Make the process `pid` hang, and wait until it does. The signal is only on its way when
/// `kill` returns, and until it lands another thread of the process can still answer.
pub(crate) async fn hang(pid: u32) {
    let process = nix::unistd::Pid::from_raw(pid.cast_signed());
    nix::sys::signal::kill(process, nix::sys::signal::SIGSTOP).expect("it is ours");
    eventually("the process hangs", || state(pid).starts_with('T')).await;
}

/// What `ps` says of the process `pid`, which is nothing once it is gone.
fn state(pid: u32) -> String {
    let listed = std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&listed.stdout).trim().to_owned()
}

#[test]
fn a_host_is_not_started_from_a_command_of_the_agent() {
    let home = ThrowawayHome::new();
    let ran = home.start("/bin/servo-host", &[], &[("SERVO_BASH", "1")], "{}");
    let ran = ran.exits(2);
    assert!(
        ran.stderr.contains("from a bash tool call"),
        "{}",
        ran.stderr
    );
    assert!(ran.stdout.trim().is_empty(), "{}", ran.stdout);
}

#[test]
fn a_host_that_is_told_nonsense_says_so() {
    let ran = ThrowawayHome::new().start("servo-host", &[], &[], "{\"session\":");
    let ran = ran.exits(2);
    let lines: Vec<_> = ran.stdout.trim().lines().collect();
    let [start::RUNNING, answer] = lines[..] else {
        panic!("it says that it runs, and answers: {lines:?}");
    };
    let answer: Answer = serde_json::from_str(answer).expect("JSON");
    assert!(
        matches!(&answer, Answer::Failed { problem, .. } if problem.contains("what to open")),
        "{answer:?}"
    );
}

#[test]
fn a_new_session_is_found_reached_and_ended() {
    at_home(
        "host::tests::a_new_session_is_found_reached_and_ended",
        |root| async move {
            let project = root.join("project").canonicalize().expect("a folder");
            let (_starting, ready) = ready(&root, new_in(project.clone())).await;
            let found = files(&root).find(&ready.session).expect("it can be read");
            let record = found.expect("it is published");
            assert_eq!(record.socket, ready.socket);
            assert_eq!(record.cwd, project);
            assert_eq!(record.state, HostState::Idle);
            assert_eq!(record.version, SERVO_VERSION);
            assert!(
                record
                    .program
                    .starts_with(root.join("home/.servo/programs"))
            );
            assert_ne!(record.pid, std::process::id());
            // Its own group, so nothing that is sent to the terminal's reaches it.
            assert_eq!(
                nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(record.pid as i32)))
                    .expect("it runs")
                    .as_raw(),
                record.pid as i32
            );

            let hello = Hello::new(ClientKind::Surface, SERVO_VERSION);
            let connected = Client::connect(&record.socket, hello).await;
            let session = RemoteSession::join(connected.expect("it answers")).await;
            let session = session.expect("it is joined");
            assert_eq!(session.id(), ready.session);
            session.stop().await.expect("it ends");
            eventually("the host is gone", || !runs(record.pid)).await;
            assert_eq!(files(&root).find(&ready.session).expect("read"), None);
            assert!(!record.socket.exists());
        },
    );
}

/// The next host of a session publishes as soon as the session is free, so the file of the
/// last one must never still be there then, nor go later.
#[test]
fn a_host_has_no_file_once_the_session_is_free() {
    at_home(
        "host::tests::a_host_has_no_file_once_the_session_is_free",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let (_starting, ready) = ready(&root, stored()).await;
            assert_eq!(ready.session, SessionId::new(STORED));
            let (store, _) = sessions::store().expect("a store");

            // Only one process has a session, and the next is told which answer that is.
            let second = launch(Command::new(program(&root)), &asked(stored()), SOON).await;
            assert!(matches!(second, Ok(Launched::Locked)), "{second:?}");
            let record = files(&root).find(&ready.session).expect("read");
            let record = record.expect("it is still there");
            let title = record.title;
            assert_eq!(title.as_deref(), Some("tidy the shed"));

            let hello = Hello::new(ClientKind::Surface, SERVO_VERSION);
            let connected = Client::connect(&ready.socket, hello)
                .await
                .expect("it answers");
            let session = RemoteSession::join(connected).await.expect("it is joined");
            assert_eq!(session.title(), title);
            let looking = std::thread::spawn(move || {
                let give_up = Instant::now() + SOON;
                while store.lock_only(&SessionId::new(STORED)).is_err() {
                    assert!(Instant::now() < give_up, "the session is never free");
                }
                root.join(format!("home/.servo/run/hosts/{STORED}.json"))
                    .exists()
            });
            session.stop().await.expect("it ends");
            assert!(!looking.join().expect("it looked"));
            eventually("the host is gone", || !runs(record.pid)).await;
        },
    );
}

#[test]
fn a_host_that_cannot_open_the_session_leaves_nothing() {
    at_home(
        "host::tests::a_host_that_cannot_open_the_session_leaves_nothing",
        |root| async move {
            // A session that is not there, and a config that names no model.
            let absent = launch(Command::new(program(&root)), &asked(stored()), SOON).await;
            let absent = absent.unwrap_err();
            assert!(absent.to_string().contains(STORED), "{absent}");

            let config = root.join("home/.servo/config.json");
            std::fs::write(config, r#"{"model": {"default": "nobody/knows"}}"#).expect("write");
            let failed = asked(new_in(root.join("project")));
            let failed = launch(Command::new(program(&root)), &failed, SOON).await;
            let failed = failed.unwrap_err();
            assert!(failed.to_string().contains("nobody"), "{failed}");
            assert!(!failed.hint().is_empty());
            let left = files(&root).list().expect("the folder can be read");
            assert!(
                left.hosts.is_empty() && left.unreadable.is_empty(),
                "{left:?}"
            );
        },
    );
}

/// Whoever started it can be gone by the time it is ready, and then nobody ever ends it.
#[test]
fn a_host_nobody_waits_for_ends_itself() {
    at_home(
        "host::tests::a_host_nobody_waits_for_ends_itself",
        |root| async move {
            let mut host = Command::new(program(&root))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("it starts");
            drop(host.stdout.take());
            let start = serde_json::to_vec(&asked(new_in(root.join("project"))));
            let mut stdin = host.stdin.take().expect("it reads");
            stdin
                .write_all(&start.expect("JSON"))
                .await
                .expect("it is told");
            drop(stdin);
            let ended = tokio::time::timeout(SOON, host.wait()).await;
            assert!(!ended.expect("it ends").expect("it ended").success());
            let left = files(&root).list().expect("the folder can be read");
            assert!(left.hosts.is_empty(), "{left:?}");
        },
    );
}

/// Its standard error goes nowhere, so the log is where a panic is seen.
#[test]
fn a_panic_in_a_host_goes_to_the_diagnostic_log() {
    at_home(
        "host::tests::a_panic_in_a_host_goes_to_the_diagnostic_log",
        |root| async move {
            let start = asked(new_in(root.join("project")));
            let (manager, opened, _) = open(start).await.expect("it opens").expect("it is free");
            manager.log_panics(opened.session.id());
            tokio::spawn(async { panic!("hunter2") }).await.unwrap_err();
            manager
                .close(opened.session, EndReason::Completed)
                .await
                .expect("it ends");
            // From here on a panic is this test failing, which has to be seen.
            drop(std::panic::take_hook());
            let logs = root.join("home/.servo/logs");
            let read = || {
                std::fs::read_dir(&logs)
                    .expect("a log is kept")
                    .map(|entry| std::fs::read_to_string(entry.expect("an entry").path()))
                    .collect::<Result<String, _>>()
                    .expect("it can be read")
            };
            // The log is written by a thread of its own.
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut written = read();
            while !written.contains("process.panicked") && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(10)).await;
                written = read();
            }
            assert!(written.contains("process.panicked"), "{written}");
            assert!(written.contains("cli/src/host/tests.rs:"), "{written}");
            assert!(!written.contains("hunter2"), "{written}");
        },
    );
}

/// The terminal has walked the project to decide on trust, which is most of what a start
/// takes when the project is large.
#[test]
fn a_host_does_not_walk_what_was_walked_for_it() {
    at_home(
        "host::tests::a_host_does_not_walk_what_was_walked_for_it",
        |root| async move {
            let checkouts = Checkouts::untrusted();
            checkouts.grant_in(&root.join("home/.servo"));
            store_session(&root, STORED, checkouts.main().to_str().expect("utf8"));
            let walked = |cwd: &Path| {
                let sources = crate::app::sources_at(
                    Some(cwd),
                    ProjectConfigPolicy::RequireTrust,
                    &Given::default(),
                );
                let mut sources = sources.expect("sources");
                LoadedConfig::read_reviewed(&mut sources).expect("a trusted project");
                sources.walk()
            };
            for (session, cwd) in [
                (new_in(checkouts.main()), checkouts.main()),
                (new_in(checkouts.worktree()), checkouts.worktree()),
                (stored(), checkouts.main()),
            ] {
                let start = Start {
                    walk: walked(&cwd),
                    ..asked(session)
                };
                let before = checkouts.walked();
                let (manager, opened, _) =
                    open(start).await.expect("it opens").expect("it is free");
                assert_eq!(checkouts.walked(), before, "{}", cwd.display());
                let surfaces = crate::served_by(&manager);
                let commands = surfaces
                    .surfaces()
                    .expect("what a surface shows")
                    .slash_commands(&opened.session)
                    .expect("its commands");
                assert!(names_project_skill(&commands), "the project is trusted");
                manager
                    .close(opened.session, EndReason::Completed)
                    .await
                    .expect("it ends");
            }

            // It is read as it is now, and one that changed is not what was trusted.
            let walk = walked(&checkouts.main());
            checkouts.add_skill();
            let start = Start {
                walk,
                ..asked(new_in(checkouts.main()))
            };
            let Err(changed) = open(start).await else {
                panic!("it sets a key only a trusted one may");
            };
            assert!(changed.to_string().contains("trust"), "{changed}");
        },
    );
}

/// Each start looks for them, so what a crash or an update leaves does not stay.
#[test]
fn a_host_that_starts_clears_away_the_programs_that_nobody_uses() {
    at_home(
        "host::tests::a_host_that_starts_clears_away_the_programs_that_nobody_uses",
        |root| async move {
            let copies = ProgramCopies::new(&root.join("home/.servo"));
            let old = {
                let copy = copies.prepare(&program(&root), "0.0.1").expect("a copy");
                copy.path().to_path_buf()
            };
            let used = copies.prepare(&program(&root), "0.0.2").expect("a copy");

            let (_starting, ready) = ready(&root, new_in(root.join("project"))).await;
            eventually("the old one is gone", || !old.exists()).await;
            assert!(used.path().exists(), "somebody has it");
            let record = files(&root).find(&ready.session).expect("it can be read");
            let record = record.expect("it is published");
            assert!(record.program.exists(), "it runs from it");
            end(&record).await;
        },
    );
}

/// End the session of `host`, and wait until the process is gone.
async fn end(host: &HostRecord) {
    let hello = Hello::new(ClientKind::Surface, SERVO_VERSION);
    let connected = Client::connect(&host.socket, hello).await;
    let session = RemoteSession::join(connected.expect("it answers")).await;
    session
        .expect("it is joined")
        .stop()
        .await
        .expect("it ends");
    eventually("the host is gone", || !runs(host.pid)).await;
}

struct Waits(fn() -> Option<OwnerNeed>);

impl StatusContribution for Waits {
    fn id(&self) -> &'static str {
        "waits"
    }

    fn status(&self) -> Option<String> {
        None
    }

    fn needs_owner(&self) -> Option<OwnerNeed> {
        self.0()
    }
}

/// The file of a session is kept beside its plugins, and goes on being kept whatever one does.
#[test]
fn a_plugin_that_panics_hides_no_other_that_waits() {
    let waits = |need: fn() -> Option<OwnerNeed>| Arc::new(Waits(need)) as Arc<_>;
    let broken = waits(|| panic!("it is broken"));
    let keychain = waits(|| Some(OwnerNeed::Keychain));
    assert_eq!(need_of(&[waits(|| None), Arc::clone(&broken)]), None);
    assert_eq!(need_of(&[broken, keychain]), Some(OwnerNeed::Keychain));
}

/// A package manager puts each version in a folder of its own and links to it.
#[test]
fn a_program_is_known_by_the_link_that_stays() {
    let folder = tempfile::tempdir().expect("a folder");
    let (bin, cellar) = (folder.path().join("bin"), folder.path().join("cellar/1.0"));
    std::fs::create_dir_all(&bin).expect("made");
    std::fs::create_dir_all(&cellar).expect("made");
    let work = Path::new("/nowhere");
    let program = cellar.join("servo");
    std::fs::write(&program, "").expect("written");
    let path = std::env::join_paths([Path::new("relative"), &bin, &cellar]).expect("a path");
    assert_eq!(linked(&program, &path, work).as_deref(), Some(&*program));
    std::os::unix::fs::symlink(&program, bin.join("servo")).expect("linked");
    assert_eq!(linked(&program, &path, work), Some(bin.join("servo")));
    assert_eq!(linked(&program, "".as_ref(), work), None);
    assert_eq!(linked(&cellar.join("other"), &path, work), None);
    assert_eq!(
        linked(&program, &path, &bin),
        Some(program),
        "one a command could have made"
    );
}
