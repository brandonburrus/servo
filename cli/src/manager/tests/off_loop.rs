//! What a frontend awaits from the manager leaves the thread it awaits on free.
//!
//! Each test runs on a runtime with one thread and stops a file the call has to read
//! from answering, so a call that reads it on that thread stops everything else there.

use std::fs;
use std::pin::pin;
use std::sync::mpsc;
use std::time::Duration;

use servo_agent_plugin_sdk::{
    ConfigScope, Frontend, FrontendHost, FrontendStart, SettingChange, SettingEdit,
};
use tokio::sync::oneshot;

use super::*;
use crate::tests::{in_throwaway_home, store_session};
use crate::worktree::testing::repository;

/// A file that has stopped answering: a pipe in its place, which whatever reads it waits
/// on until it is let go of. The file itself is back for every read after that one.
struct Stalled {
    reading: oneshot::Receiver<()>,
    release: mpsc::Sender<()>,
}

fn stall(path: &Path) -> Stalled {
    let text = fs::read(path).expect("read");
    let aside = path.with_extension("aside");
    fs::rename(path, &aside).expect("moved aside");
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    let (begun, reading) = oneshot::channel();
    let (release, released) = mpsc::channel();
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        // Opening waits for the read.
        let mut pipe = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("a read");
        let _ = begun.send(());
        // A test whose one thread is what is reading cannot let go, so this does, and
        // it fails instead of hanging.
        let _ = released.recv_timeout(Duration::from_secs(10));
        fs::rename(&aside, &path).expect("moved back");
        std::io::Write::write_all(&mut pipe, &text).expect("answered");
    });
    Stalled { reading, release }
}

/// What `call` answers, once it has been seen waiting on `stalled` while this thread
/// went on with something else.
async fn beside<T>(stalled: Stalled, call: impl Future<Output = T>) -> T {
    let mut call = pin!(call);
    let mut reading = stalled.reading;
    tokio::select! {
        biased;
        _ = &mut call => panic!("nothing else ran while it read"),
        begun = &mut reading => begun.expect("a read"),
    }
    let mut ticks = tokio::time::interval(Duration::from_millis(1));
    for _ in 0..10 {
        tokio::select! {
            biased;
            _ = &mut call => panic!("it ended with its read still waiting"),
            _ = ticks.tick() => {}
        }
    }
    let let_go = stalled.release.send(());
    let_go.expect("nothing else ran while it read");
    call.await
}

/// [`beside`] for a call that reads nothing a pipe can stand in for: it is the pool that
/// has stopped answering.
async fn beside_a_busy_pool<T>(call: impl Future<Output = T>) -> T {
    let (release, released) = mpsc::channel::<()>();
    let busy = tokio::task::spawn_blocking(move || released.recv());
    let mut call = pin!(call);
    tokio::select! {
        biased;
        _ = &mut call => panic!("it did not wait for the pool"),
        () = tokio::task::yield_now() => {}
    }
    drop(release);
    let _ = busy.await.expect("let go of");
    call.await
}

/// Run `body` on a runtime with one thread, given the user config of a home that is only
/// this test's. The blocking pool has one thread too, so what is sent there runs once all
/// that was sent before it has ended.
fn on_one_thread(test: &str, body: impl AsyncFnOnce(&Path)) {
    on_one_thread_with(test, &[], body);
}

/// [`on_one_thread`] with `env` set over what the home sets.
fn on_one_thread_with(test: &str, env: &[(&str, &str)], body: impl AsyncFnOnce(&Path)) {
    in_throwaway_home(&format!("manager::tests::off_loop::{test}"), env, |root| {
        let config = root.join("home/.servo/config.json");
        fs::write(&config, crate::assemble::tests::CONFIG).expect("a config");
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .expect("a runtime")
            .block_on(body(&config));
    });
}

/// What the user config at `config` holds now.
fn held(config: &Path) -> serde_json::Value {
    let text = fs::read_to_string(config).expect("the config");
    serde_json::from_str(&text).expect("JSON")
}

#[test]
fn listing_the_plugins_leaves_the_thread_free() {
    on_one_thread(
        "listing_the_plugins_leaves_the_thread_free",
        async |config| {
            let sessions = manager();

            let listed = beside(stall(config), sessions.plugins())
                .await
                .expect("a listing");

            assert!(listed.iter().any(|plugin| plugin.id == "core"));
        },
    );
}

#[test]
fn listing_the_plugins_for_a_session_leaves_the_thread_free() {
    on_one_thread(
        "listing_the_plugins_for_a_session_leaves_the_thread_free",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let sessions = manager();
            let session = opened_session(&sessions, dir.path()).await;

            let listed = beside(stall(config), sessions.plugins_for_session(&session))
                .await
                .expect("a listing");

            let needed = |id: &str| {
                let mut plugins = listed.iter();
                plugins.find(|one| one.id == id).unwrap().needed.clone()
            };
            assert!(needed("core").is_some());
            assert_eq!(needed("btw"), None);
        },
    );
}

#[test]
fn listing_the_settings_leaves_the_thread_free() {
    on_one_thread(
        "listing_the_settings_leaves_the_thread_free",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let sessions = manager();
            let session = opened_session(&sessions, dir.path()).await;

            let settings = beside(stall(config), sessions.config_settings(&session))
                .await
                .expect("the settings");

            let mut settings = settings.iter();
            let model = settings.find(|one| one.key == "model.default").unwrap();
            assert!(model.set.is_some());
        },
    );
}

#[test]
fn toggling_a_plugin_leaves_the_thread_free() {
    on_one_thread("toggling_a_plugin_leaves_the_thread_free", async |config| {
        let sessions = manager();

        let toggled = beside(stall(config), sessions.set_plugin_enabled("btw", false))
            .await
            .expect("toggled");

        assert!(toggled.changed && !toggled.plugin.enabled);
        assert_eq!(held(config)["btw"]["disabled"], true);
    });
}

#[test]
fn toggling_a_plugin_for_a_session_leaves_the_thread_free() {
    on_one_thread(
        "toggling_a_plugin_for_a_session_leaves_the_thread_free",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let sessions = manager();
            let session = opened_session(&sessions, dir.path()).await;

            let toggled = beside(
                stall(config),
                sessions.set_plugin_enabled_for_session(&session, "btw", false),
            )
            .await
            .expect("toggled");

            assert!(toggled.changed && !toggled.plugin.enabled);
            assert_eq!(held(config)["btw"]["disabled"], true);
        },
    );
}

#[test]
fn editing_a_plugin_setting_leaves_the_thread_free() {
    on_one_thread(
        "editing_a_plugin_setting_leaves_the_thread_free",
        async |config| {
            let sessions = manager();
            let edit = SettingEdit::new(
                "worktree",
                vec!["auto".to_owned()],
                SettingChange::Set(true.into()),
                ConfigScope::User,
            );

            let edited = beside(stall(config), sessions.edit_plugin_setting(&edit))
                .await
                .expect("edited");

            assert!(edited.changed);
            assert_eq!(held(config)["worktree"]["auto"], true);
        },
    );
}

#[test]
fn listing_the_config_leaves_the_thread_free() {
    on_one_thread(
        "listing_the_config_leaves_the_thread_free",
        async |config| {
            let sessions = manager();

            let entries = beside(stall(config), sessions.config_list())
                .await
                .expect("the entries");

            assert!(entries.iter().any(|entry| entry.key == "model.default"));
        },
    );
}

#[test]
fn getting_a_config_value_leaves_the_thread_free() {
    on_one_thread(
        "getting_a_config_value_leaves_the_thread_free",
        async |config| {
            let sessions = manager();

            let model = beside(stall(config), sessions.config_get("model.default"))
                .await
                .expect("the value");

            assert_eq!(model, Some("openai/gpt-5".into()));
        },
    );
}

#[test]
fn setting_a_config_value_leaves_the_thread_free() {
    on_one_thread(
        "setting_a_config_value_leaves_the_thread_free",
        async |config| {
            let sessions = manager();

            let change = beside(stall(config), sessions.config_set("theme", "light"))
                .await
                .expect("set");

            assert!(change.changed);
            assert_eq!(held(config)["theme"], "light");
        },
    );
}

#[test]
fn unsetting_a_config_value_leaves_the_thread_free() {
    on_one_thread(
        "unsetting_a_config_value_leaves_the_thread_free",
        async |config| {
            let sessions = manager();
            sessions.config_set("theme", "light").await.expect("set");

            let change = beside(stall(config), sessions.config_unset("theme"))
                .await
                .expect("unset");

            assert!(change.changed);
            assert_eq!(held(config).get("theme"), None);
        },
    );
}

#[test]
fn reading_a_theme_leaves_the_thread_free() {
    on_one_thread("reading_a_theme_leaves_the_thread_free", async |config| {
        let file = config.with_file_name("themes").join("mine.json");
        fs::create_dir_all(file.parent().expect("a folder")).expect("the themes");
        fs::write(&file, r#"{"extends": "dark"}"#).expect("a theme");

        let theme = beside(stall(&file), manager().theme("mine"))
            .await
            .expect("the theme");

        assert_eq!(theme.name(), "mine");
    });
}

#[test]
fn listing_the_themes_leaves_the_thread_free() {
    on_one_thread("listing_the_themes_leaves_the_thread_free", async |_| {
        let listed = beside_a_busy_pool(manager().themes())
            .await
            .expect("the themes");

        assert!(!listed.entries.is_empty());
    });
}

#[test]
fn looking_for_a_directory_to_work_in_leaves_the_thread_free() {
    on_one_thread(
        "looking_for_a_directory_to_work_in_leaves_the_thread_free",
        async |config| {
            let gone = config.with_file_name("gone");
            let sessions = manager();

            let created = CreateOpts::none().with_cwd(&gone);
            let created = beside_a_busy_pool(sessions.create(created)).await;
            let resumed = ResumeOpts::new(ResumeTarget::Latest, &gone);
            let resumed = beside_a_busy_pool(sessions.resume(resumed)).await;

            let refused = Some(Error::Invalid(format!(
                "{} is not a directory this process can use: No such file or directory (os error 2)",
                gone.display()
            )));
            assert_eq!(created.err(), refused);
            assert_eq!(resumed.err(), refused);
        },
    );
}

/// A home that is not there is what is found out before any session is looked for.
#[test]
fn looking_for_the_stored_sessions_to_fork_leaves_the_thread_free() {
    on_one_thread_with(
        "looking_for_the_stored_sessions_to_fork_leaves_the_thread_free",
        &[("SERVO_HOME", ""), ("HOME", "")],
        async |_| {
            let forked = beside_a_busy_pool(manager().fork(ForkOpts::new("any"))).await;

            assert_eq!(
                forked.err(),
                Some(Error::Hinted {
                    problem: "there is no home directory to keep sessions in".to_owned(),
                    hint: "set SERVO_HOME to a directory servo may write to".to_owned(),
                })
            );
        },
    );
}

#[test]
fn setting_a_config_value_for_a_session_leaves_the_thread_free() {
    on_one_thread(
        "setting_a_config_value_for_a_session_leaves_the_thread_free",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let sessions = manager();
            let off = deferred(dir.path(), &dir.path().join("trees"), false);
            let session = open_in(&sessions, dir.path(), Some(off)).await.session;

            let write = sessions.config_set_for_session(&session, "worktree.auto", "true");
            let change = beside(stall(config), write).await.expect("set");

            assert!(change.changed);
            assert_eq!(held(config)["worktree"]["auto"], true);
            let note = kept(sessions.before_first_send(&session).await);
            assert!(note.is_some(), "the first send follows what was written");
        },
    );
}

#[test]
fn unsetting_a_config_value_for_a_session_leaves_the_thread_free() {
    on_one_thread(
        "unsetting_a_config_value_for_a_session_leaves_the_thread_free",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let sessions = manager();
            let on = deferred(dir.path(), &dir.path().join("trees"), true);
            let session = open_in(&sessions, dir.path(), Some(on)).await.session;
            sessions
                .config_set("worktree.auto", "true")
                .await
                .expect("set");

            let write = sessions.config_unset_for_session(&session, "worktree.auto");
            let change = beside(stall(config), write).await.expect("unset");

            assert!(change.changed);
            assert_eq!(held(config)["worktree"].get("auto"), None);
            let note = kept(sessions.before_first_send(&session).await);
            assert_eq!(note, None, "the first send follows what was written");
        },
    );
}

/// The setting is written by then, so what is said is that this session did not take it.
#[test]
fn a_setting_a_session_could_not_read_again_is_said_to_be_saved() {
    on_one_thread(
        "a_setting_a_session_could_not_read_again_is_said_to_be_saved",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let sessions = manager();
            let off = deferred(dir.path(), &dir.path().join("trees"), false);
            let session = open_in(&sessions, dir.path(), Some(off)).await.session;
            fs::write(dir.path().join(".servo.json"), "{").expect("a broken project file");

            let refused = sessions
                .config_set_for_session(&session, "worktree.auto", "true")
                .await
                .expect_err("it reads no settings");

            assert_eq!(
                refused,
                Error::Invalid(format!(
                    "worktree.auto was saved, but this session could not read the settings \
                     again, so its first prompt follows the old ones: {} is not valid JSONC: \
                     Unterminated object on line 1 column 2 (fix the syntax at the line and \
                     column above)",
                    dir.path().join(".servo.json").display()
                ))
            );
            assert_eq!(held(config)["worktree"]["auto"], true);
        },
    );
}

#[test]
fn removing_a_worktree_leaves_the_thread_free() {
    on_one_thread(
        "removing_a_worktree_leaves_the_thread_free",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let repo = dir.path().join("proj");
            repository(&repo, false);
            let sessions = manager();
            let worktrees = sessions.worktrees(&repo).expect("the settings");
            let made = worktrees.create(&repo, Some("fix")).expect("a worktree");
            let path = made.created.path;

            let removed = beside(stall(config), sessions.remove_worktree(&path, false))
                .await
                .expect("removed");

            assert!(removed.branch_deleted);
            assert!(!path.exists());
        },
    );
}

/// A first prompt can be sent while the settings are being read again. It goes where the
/// ones already read say, and not to the session's directory for want of any.
#[test]
fn a_first_send_during_a_setting_read_still_follows_a_setting() {
    on_one_thread(
        "a_first_send_during_a_setting_read_still_follows_a_setting",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let sessions = manager();
            let on = deferred(dir.path(), &dir.path().join("trees"), true);
            let session = open_in(&sessions, dir.path(), Some(on)).await.session;
            let stalled = stall(config);
            let read = {
                let (sessions, session) = (sessions.clone(), session.clone());
                std::thread::spawn(move || sessions.resettle(&session, "worktree.auto"))
            };
            stalled.reading.await.expect("a read");

            let note = kept(sessions.before_first_send(&session).await);

            assert!(note.is_some(), "the session's place was decided");
            stalled.release.send(()).expect("still reading");
            read.join().expect("joined").expect("read again");
        },
    );
}

/// A frontend draws and reads keys while a large project is walked. Once it has the answer
/// the work is over, so a command line that waits for the pool waits for nothing.
#[test]
fn settling_the_project_leaves_the_thread_free() {
    on_one_thread(
        "settling_the_project_leaves_the_thread_free",
        async |config| {
            let sessions = for_surface(None);
            assert!(!sessions.is_settling(), "nobody has asked");

            let step = beside(stall(config), sessions.startup()).await;

            assert!(!sessions.is_settling(), "it has answered");
            assert!(matches!(step.expect("settled"), StartupStep::Ask(_)));
        },
    );
}

/// This is what tells the command line not to wait: the frontend has gone, and the project
/// is still being read.
#[test]
fn a_start_nobody_waits_for_is_running_until_it_ends() {
    on_one_thread(
        "a_start_nobody_waits_for_is_running_until_it_ends",
        async |config| {
            let sessions = for_surface(None);
            let Stalled { reading, release } = stall(config);
            tokio::select! {
                biased;
                _ = sessions.startup() => panic!("nothing else ran while it read"),
                begun = reading => begun.expect("a read"),
            }

            assert!(sessions.is_settling());

            release.send(()).expect("still reading");
            tokio::task::spawn_blocking(|| ()).await.expect("the pool");
            assert!(!sessions.is_settling());
        },
    );
}

/// A frontend that is left once the start has got as far as `until`, or without having
/// asked for the start at all.
struct Left {
    until: std::sync::Mutex<Option<oneshot::Receiver<()>>>,
    gone: mpsc::Sender<()>,
    with: fn() -> Result<u8>,
}

impl Left {
    fn once(until: Option<oneshot::Receiver<()>>, with: fn() -> Result<u8>) -> Self {
        Self {
            until: std::sync::Mutex::new(until),
            gone: mpsc::channel().0,
            with,
        }
    }
}

#[async_trait]
impl Frontend for Left {
    fn id(&self) -> &str {
        "tui"
    }

    async fn run(&self, host: FrontendHost, _: FrontendStart) -> Result<u8> {
        let until = self.until.lock().expect("not poisoned").take();
        if let Some(until) = until {
            let control = host.control().expect("a surface's host");
            tokio::select! {
                biased;
                _ = control.startup() => panic!("it ended with its read still waiting"),
                begun = until => begun.expect("a read"),
            }
        }
        let _ = self.gone.send(());
        (self.with)()
    }
}

const LEFTOVER: &str = "20261218-100000-abcd";

/// A stored session with a record of a command in its `run/`, which the pass over what a
/// killed servo left takes away. The record says nothing that could be signalled.
fn leftover(root: &Path) -> PathBuf {
    store_session(root, LEFTOVER, root.join("project").to_str().expect("utf8"));
    let run = root.join("home/.servo/sessions").join(LEFTOVER).join("run");
    fs::create_dir_all(&run).expect("run");
    let record = run.join("5000-0.guard");
    fs::write(&record, "not a record\n").expect("a record");
    record
}

/// Run `frontend` over a resume of `resume`, as the command line does.
fn attended(resume: Option<ResumeTarget>, frontend: &Left) -> Result<u8> {
    let runtime = crate::driving_runtime().expect("a runtime");
    let manager = Arc::new(for_surface(resume));
    crate::attend(
        runtime,
        &manager,
        frontend,
        crate::host::Own::default(),
        FrontendStart::default(),
    )
    .map(|(code, _)| code)
}

fn resuming() -> Option<ResumeTarget> {
    Some(ResumeTarget::Id(LEFTOVER.to_owned()))
}

/// A stored session of a run that was not to be saved and is over, as a crash leaves one.
fn unsaved_run(root: &Path, id: &str) -> PathBuf {
    store_session(root, id, root.join("project").to_str().expect("utf8"));
    let session = root.join("home/.servo/sessions").join(id);
    let mark = session.join(servo_agent_plugin_sdk::UNSAVED_FILE);
    fs::write(mark, format!("{id}\n")).expect("the mark");
    session
}

/// Deleting one can stop processes and wait for git, so it is not done on the way to the
/// first frame but as the start is settled, whether or not that works out.
#[test]
fn settling_the_start_deletes_the_runs_that_were_not_saved() {
    in_throwaway_home(
        "manager::tests::off_loop::settling_the_start_deletes_the_runs_that_were_not_saved",
        &[],
        |root| {
            let over = unsaved_run(root, "20261219-100000-beef");
            let going = unsaved_run(root, "20261219-100000-cafe");
            let (store, _) = sessions::store().expect("the store");
            let held = store
                .lock_only(&SessionId::from("20261219-100000-cafe".to_owned()))
                .expect("its lock");
            fs::write(root.join("home/.servo/config.json"), "{not json").expect("a config");
            let manager = for_surface(None);
            assert!(over.exists(), "nothing is done before the surface asks");

            let runtime = tokio::runtime::Runtime::new().expect("a runtime");
            assert!(runtime.block_on(manager.startup()).is_err(), "a bad config");

            assert!(!over.exists());
            assert!(going.exists(), "a run that is still going is left alone");
            drop(held);
        },
    );
}

/// The next start finishes a deletion that is cut short, but the processes a crashed run
/// left are stopped by this one, so it is not ended with that still to do.
#[test]
fn a_surface_left_before_the_host_was_asked_still_deletes_an_unsaved_run() {
    in_throwaway_home(
        "manager::tests::off_loop::a_surface_left_before_the_host_was_asked_still_deletes_an_unsaved_run",
        &[],
        |root| {
            let session = unsaved_run(root, "20261219-100000-beef");
            let frontend = Left::once(None, || Ok(0));

            assert_eq!(attended(None, &frontend), Ok(0));

            assert!(!session.exists());
        },
    );
}

/// The surface can be left before the host has been asked for anything, by a person or by
/// a terminal that will not draw, and the processes a killed servo left must not go on
/// writing to the workspace once this one has ended.
#[test]
fn a_resume_left_before_the_host_was_asked_still_stops_what_was_left_running() {
    in_throwaway_home(
        "manager::tests::off_loop::a_resume_left_before_the_host_was_asked_still_stops_what_was_left_running",
        &[],
        |root| {
            let ends: [fn() -> Result<u8>; 3] = [
                || Ok(0),
                || Err(Error::Other("the frame could not be drawn".to_owned())),
                || panic!("the frontend panics"),
            ];
            for end in ends {
                let record = leftover(root);
                let frontend = Left::once(None, end);

                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    attended(resuming(), &frontend)
                }));

                assert!(!record.exists(), "the pass did not run");
            }
        },
    );
}

/// One under way holds the session's lock, so a second pass is turned away at once: it is
/// the one under way that has to be waited for.
#[test]
fn a_resume_left_during_the_leftover_pass_waits_for_it() {
    in_throwaway_home(
        "manager::tests::off_loop::a_resume_left_during_the_leftover_pass_waits_for_it",
        &[],
        |root| {
            let record = leftover(root);
            let Stalled { reading, release } = stall(&record);
            let (gone, left) = mpsc::channel();
            let frontend = Left {
                gone,
                ..Left::once(Some(reading), || Ok(0))
            };
            let run = std::thread::spawn(move || attended(resuming(), &frontend));
            left.recv_timeout(Duration::from_secs(5)).expect("left");

            std::thread::sleep(Duration::from_millis(300));
            assert!(!run.is_finished(), "it ended with the pass under way");

            release.send(()).expect("still reading");
            assert_eq!(run.join().expect("no panic"), Ok(0));
            assert!(!record.exists(), "the pass did not finish");
        },
    );
}

/// The project can take as long to settle as it is large, and nobody who has left waits
/// for that: only for what a killed servo left running, which there is only on a resume.
#[test]
fn a_surface_that_is_left_waits_for_no_more_than_the_leftover_pass() {
    in_throwaway_home(
        "manager::tests::off_loop::a_surface_that_is_left_waits_for_no_more_than_the_leftover_pass",
        &[],
        |root| {
            let config = root.join("home/.servo/config.json");
            fs::write(&config, crate::assemble::tests::CONFIG).expect("a config");
            let record = leftover(root);
            for resume in [None, resuming()] {
                let Stalled { reading, release } = stall(&config);
                let frontend = Left::once(Some(reading), || Ok(0));
                let resumed = resume.is_some();
                let run = std::thread::spawn(move || attended(resume, &frontend));

                let began = std::time::Instant::now();
                while !run.is_finished() {
                    assert!(began.elapsed() < Duration::from_secs(5), "{resumed}");
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(run.join().expect("no panic"), Ok(0));
                assert_eq!(record.exists(), !resumed, "only a resume has leftovers");
                release.send(()).expect("still reading");
                // The config is back once the read it stalled has been answered.
                while !fs::metadata(&config).expect("a file").is_file() {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        },
    );
}

/// A frontend that is left in the middle of writing a setting.
struct Writing(
    std::sync::Mutex<Option<oneshot::Receiver<()>>>,
    mpsc::Sender<()>,
);

#[async_trait]
impl Frontend for Writing {
    fn id(&self) -> &str {
        "tui"
    }

    async fn run(&self, host: FrontendHost, _: FrontendStart) -> Result<u8> {
        let begun = self
            .0
            .lock()
            .expect("not poisoned")
            .take()
            .expect("one run");
        let config = host.config().expect("a surface's host");
        tokio::select! {
            biased;
            _ = config.config_set("tui.bash_verbosity", "output") => panic!("it was written"),
            begun = begun => begun.expect("a read"),
        }
        let _ = self.1.send(());
        Ok(0)
    }
}

/// Leaving gives up nothing the person asked to have written.
#[test]
fn a_surface_that_is_left_waits_for_a_setting_to_be_written() {
    in_throwaway_home(
        "manager::tests::off_loop::a_surface_that_is_left_waits_for_a_setting_to_be_written",
        &[],
        |root| {
            let config = root.join("home/.servo/config.json");
            fs::write(&config, crate::assemble::tests::CONFIG).expect("a config");
            let Stalled { reading, release } = stall(&config);
            let (gone, left) = mpsc::channel();
            let frontend = Writing(std::sync::Mutex::new(Some(reading)), gone);
            let run = std::thread::spawn(move || {
                let runtime = crate::driving_runtime().expect("a runtime");
                let manager = Arc::new(for_surface(None));
                crate::attend(
                    runtime,
                    &manager,
                    &frontend,
                    crate::host::Own::default(),
                    FrontendStart::default(),
                )
                .map(|(code, _)| code)
            });
            left.recv_timeout(Duration::from_secs(5)).expect("left");

            std::thread::sleep(Duration::from_millis(300));
            assert!(!run.is_finished(), "it ended with the write under way");

            release.send(()).expect("still reading");
            assert_eq!(run.join().expect("no panic"), Ok(0));
            let written = fs::read_to_string(&config).expect("the config");
            assert!(written.contains("bash_verbosity"), "{written}");
        },
    );
}

/// The answer reads the config again, and walks the project a second time to do it.
#[test]
fn answering_the_startup_question_leaves_the_thread_free() {
    on_one_thread(
        "answering_the_startup_question_leaves_the_thread_free",
        async |_| {
            for accept in [true, false] {
                let checkouts = Checkouts::untrusted();
                let sessions = asking(&checkouts);
                let config = checkouts.sources(&checkouts.main()).user_config;
                let stalled = stall(&config.expect("a user config"));

                let answer = beside(stalled, sessions.answer_startup(accept))
                    .await
                    .expect("answered");

                assert!(answer.proceed);
                assert!(sessions.take_startup().is_some(), "accept: {accept}");
            }
        },
    );
}

/// What a call that was dropped in the middle of its read leaves behind, once the pool
/// has ended what it was sent.
async fn abandoned<T>(stalled: Stalled, call: impl Future<Output = T>) {
    let Stalled { reading, release } = stalled;
    tokio::select! {
        biased;
        _ = call => panic!("nothing else ran while it read"),
        begun = reading => begun.expect("a read"),
    }
    release.send(()).expect("nothing else ran while it read");
    tokio::task::spawn_blocking(|| ()).await.expect("the pool");
}

#[test]
fn a_toggle_nobody_waits_for_is_still_written() {
    on_one_thread(
        "a_toggle_nobody_waits_for_is_still_written",
        async |config| {
            let sessions = manager();

            abandoned(stall(config), sessions.set_plugin_enabled("btw", false)).await;

            assert_eq!(held(config)["btw"]["disabled"], true);
        },
    );
}

/// The session follows the setting too, or its first prompt would go where the old one
/// says while the file holds the new.
#[test]
fn a_config_write_nobody_waits_for_still_reaches_its_session() {
    on_one_thread(
        "a_config_write_nobody_waits_for_still_reaches_its_session",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let sessions = manager();
            let off = deferred(dir.path(), &dir.path().join("trees"), false);
            let session = open_in(&sessions, dir.path(), Some(off)).await.session;

            let write = sessions.config_set_for_session(&session, "worktree.auto", "true");
            abandoned(stall(config), write).await;

            assert_eq!(held(config)["worktree"]["auto"], true);
            assert!(kept(sessions.before_first_send(&session).await).is_some());
        },
    );
}

/// A grant that is stored is one the manager acts on: the sessions opened after it read
/// the project's config.
#[test]
fn a_trust_answer_nobody_waits_for_still_takes_effect() {
    on_one_thread(
        "a_trust_answer_nobody_waits_for_still_takes_effect",
        async |_| {
            let checkouts = Checkouts::untrusted();
            let sessions = asking(&checkouts);
            let config = checkouts.sources(&checkouts.main()).user_config;
            let stalled = stall(&config.expect("a user config"));

            abandoned(stalled, sessions.answer_startup(true)).await;

            assert_eq!(checkouts.store().roots().expect("roots").len(), 1);
            assert_eq!(sessions.policy(), ProjectConfigPolicy::RequireTrust);
            let startup = sessions.take_startup().expect("what a session opens with");
            assert!(has_project_skill(&startup.plugins));
        },
    );
}

#[test]
fn a_worktree_nobody_waits_for_is_still_removed() {
    on_one_thread(
        "a_worktree_nobody_waits_for_is_still_removed",
        async |config| {
            let dir = tempfile::tempdir().expect("temp");
            let repo = dir.path().join("proj");
            repository(&repo, false);
            let sessions = manager();
            let worktrees = sessions.worktrees(&repo).expect("the settings");
            let made = worktrees.create(&repo, Some("fix")).expect("a worktree");
            let path = made.created.path;

            abandoned(stall(config), sessions.remove_worktree(&path, false)).await;

            assert!(!path.exists());
        },
    );
}

/// What refuses a call is said in the words, and as the kind of error, it was when the
/// thread that asked did the work.
#[test]
fn a_refusal_keeps_its_words_and_its_kind() {
    on_one_thread("a_refusal_keeps_its_words_and_its_kind", async |config| {
        let sessions = manager();
        let not_a_plugin = SettingEdit::new(
            "model",
            vec!["default".to_owned()],
            SettingChange::Remove,
            ConfigScope::User,
        );
        // A failure of the CLI crosses with its hint apart from its problem.
        let other = |text: &str| {
            let told = text.strip_suffix(')').expect("a hint");
            let (problem, hint) = told.split_once(" (").expect("a hint");
            Some(Error::Hinted {
                problem: problem.to_owned(),
                hint: hint.to_owned(),
            })
        };
        let file = config.display();

        assert_eq!(
            sessions.set_plugin_enabled("core", false).await.err(),
            other(
                "the core plugin cannot be disabled (this build requires it to start; leave it \
                 enabled)"
            )
        );
        assert_eq!(
            sessions.edit_plugin_setting(&not_a_plugin).await.err(),
            other(
                "model is not a plugin whose settings can be edited (name an installed plugin; \
                 core settings are changed in the config file directly)"
            )
        );
        let warn_limit = "budgets.system_prompt_warn_limit";
        assert_eq!(
            sessions.config_set(warn_limit, "x").await.err(),
            other(&format!(
                "{file} sets {warn_limit} to a string, where a whole number is expected (write \
                 {warn_limit} as a whole number; nothing was written)"
            ))
        );
        assert_eq!(
            sessions.theme("nope").await.err(),
            other(
                "nope is not a theme (use one of: auto, dark, light, dark-high-contrast, \
                 light-high-contrast, ansi)"
            )
        );
        assert_eq!(
            sessions.remove_worktree(config, false).await.err(),
            Some(Error::Invalid(format!(
                "{} is not under the worktree root {}, so Servo did not create it (remove it \
                 with git worktree remove if it should go)",
                config.canonicalize().expect("canonical").display(),
                config.with_file_name("worktrees").display()
            )))
        );
        fs::write(config, "{").expect("a config that does not parse");
        let broken = other(&format!(
            "{file} is not valid JSONC: Unterminated object on line 1 column 2 (fix the syntax \
             at the line and column above)"
        ));
        assert_eq!(sessions.plugins().await.err(), broken);
        assert_eq!(sessions.config_list().await.err(), broken);
        assert_eq!(sessions.config_get("theme").await.err(), broken);
        assert_eq!(sessions.config_unset("theme").await.err(), broken);
        assert_eq!(sessions.remove_worktree(config, false).await.err(), broken);
    });
}

/// A panic ends the call it happened in, and not the frontend that made it.
#[tokio::test]
async fn work_that_panics_is_an_error_of_the_call() {
    let ended: Result<()> = manager()
        .on_blocking_pool("the probe", |_| panic!("gave up"))
        .await;

    let error = ended.expect_err("it panicked");
    assert!(
        matches!(&error, Error::Other(text) if text.starts_with("the probe did not finish: ")),
        "{error:?}"
    );
}
