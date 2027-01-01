use std::fs;
use std::sync::Arc;

use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    BashArgs, BashCall, CallId, ExecutorInfo, ProcessExecutor, SessionId, SessionView, TurnId,
    TurnReason,
};

use super::*;
use crate::ID;
use crate::git::testing::repository;

/// A session that works in `cwd`, as the host lays it out.
struct World {
    _temp: tempfile::TempDir,
    cwd: PathBuf,
    state: SessionState,
}

impl World {
    fn new() -> Self {
        Self::confined(false)
    }

    /// One whose commands are said to run in a sandbox, or not.
    fn confined(confined: bool) -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = temp.path().canonicalize().expect("canonical");
        let cwd = base.join("proj");
        fs::create_dir(&cwd).expect("dir");
        let state = SessionState::new();
        state.set_session_dir(Some(base.join("session")));
        let path = std::env::var("PATH").expect("PATH");
        state.set_confinement(
            Arc::new(ProcessExecutor::new(
                "none",
                ExecutorInfo::new(confined, "none"),
            )),
            vec![("PATH".to_owned(), path)],
        );
        Self {
            _temp: temp,
            cwd,
            state,
        }
    }

    fn ctx(&self) -> SessionCtx {
        self.state.ctx(&SessionId::from("ses_1"), &self.cwd, ID)
    }

    fn dir(&self) -> PathBuf {
        self.ctx().plugin_dir().expect("a session has one")
    }

    async fn turn_ends(&self, turn: &str) {
        TurnEnd { most: 100 }
            .call(
                TurnEndInput::new(TurnId::from(turn), TurnReason::Completed),
                &self.ctx(),
            )
            .await
            .expect("the turn goes on");
    }

    fn knows(&self, turn: &str) -> bool {
        turns::find(&self.dir(), &self.cwd, turn, &|_| false)
            .expect("git answers")
            .is_ok()
    }
}

/// A wait that an interrupt drops leaves the recording for the next one to wait for.
#[tokio::test]
async fn a_cancelled_wait_leaves_the_recording_to_the_next() {
    let world = World::new();
    let ctx = world.ctx();
    let (done, recording) = watch::channel(());
    ctx.with_state(|state: &mut Recording| state.0 = Some(recording));
    let brief = Duration::from_millis(20);
    for _ in 0..2 {
        assert!(
            tokio::time::timeout(brief, recorded(&ctx)).await.is_err(),
            "it is still being recorded"
        );
    }
    drop(done);
    recorded(&ctx).await;
}

/// A command waits for the files of the turn before it, and so does the end of the session.
#[tokio::test]
async fn a_command_finds_the_last_turn_recorded() {
    let world = World::new();
    repository(&world.cwd, false);
    fs::write(world.cwd.join("new"), "one\n").expect("written");
    world.turn_ends("turn_1").await;
    let call = BashCall::new(
        BashArgs::new("true".to_owned(), "Do nothing".to_owned(), None, None),
        CallId::from("call_1"),
    );
    let answer = Before
        .call(ToolBeforeInput::new(call), &world.ctx())
        .await
        .expect("the call goes on");
    assert_eq!(answer, ToolBeforeAnswer::unchanged());
    assert!(world.knows("turn_1"));

    world.turn_ends("turn_2").await;
    recorded(&world.ctx()).await;
    assert!(world.knows("turn_2"));
}

/// An agent's session cannot be forked, and there is nothing to record outside git.
#[tokio::test]
async fn nothing_is_kept_where_no_fork_could_have_it() {
    let world = World::new();
    world.turn_ends("turn_1").await;
    recorded(&world.ctx()).await;
    assert!(!world.dir().exists());

    repository(&world.cwd, false);
    world.state.set_view(SessionView::default().with_depth(1));
    world.turn_ends("turn_1").await;
    recorded(&world.ctx()).await;
    assert!(!world.dir().exists());
}

/// The model can have written what a filter of the repository runs, or the setting that
/// names it. Without a sandbox nothing of it is started when nobody asked, and what the
/// owner set for themselves everywhere still is.
#[tokio::test]
async fn a_filter_of_the_repository_runs_only_in_a_sandbox() {
    for (confined, key, knows) in [
        (false, "filter.trap.clean", false),
        (false, "filter.trap.process", false),
        (false, "filters.trap", true),
        (true, "filter.trap.clean", true),
    ] {
        let world = World::confined(confined);
        repository(&world.cwd, false);
        let ran = world.cwd.with_file_name("ran");
        let trap = format!("touch {}; cat", ran.display());
        crate::git::testing::run(&world.cwd, &["config", key, &trap]);
        fs::write(world.cwd.join(".gitattributes"), "* filter=trap\n").expect("written");
        world.turn_ends("turn_1").await;
        recorded(&world.ctx()).await;
        assert_eq!(world.knows("turn_1"), knows, "{confined} {key}");
        assert_eq!(ran.exists(), confined, "{confined} {key}");
    }
}

/// A filter of the project could never end.
#[tokio::test]
async fn what_takes_too_long_is_stopped() {
    let world = World::new();
    let store = turns::store(&world.dir()).expect("made");
    let soon = Instant::now() + Duration::from_millis(200);
    let left = world.cwd.join("left");
    let line = format!("(sleep 1; touch {}) & sleep 60", left.display());
    let refused = run(&world.ctx(), &store, &line, soon).await;
    assert_eq!(
        refused.expect_err("stopped"),
        "it took longer than 10 seconds to record them"
    );
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!left.exists(), "what it started is stopped too");
}

/// What the session stored since the last turn makes the oldest files go, before anything
/// else is stored.
#[tokio::test]
async fn a_session_over_its_limit_lets_the_files_of_its_turns_go() {
    let world = World::new();
    repository(&world.cwd, false);
    fs::write(world.cwd.join("new"), "one\n").expect("written");
    world.turn_ends("turn_1").await;
    recorded(&world.ctx()).await;
    assert!(world.knows("turn_1"));

    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    world.state.set_storage(Arc::new(move |_| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        StorageRoom::Trim(1)
    }));
    let ctx = world.ctx();
    let start = || {
        let turn = TurnStartInput::new(TurnId::from("turn_2"), Vec::new());
        TurnStart.call(turn, &ctx)
    };
    start().await.expect("the turn starts");
    assert!(!world.knows("turn_1"));
    // With nothing here to drop, the host is not asked.
    start().await.expect("the turn starts");
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
}
