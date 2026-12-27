use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{
    BackgroundEntry, BackgroundProcesses as _, BackgroundStart, BackgroundState, BackgroundStatus,
    BackgroundWakeEvent, ChildSpec, Command, CommandEffect, CommandIo, Invocation, Result,
    SessionId, SessionOps, SessionRef, Spawned,
};
use tokio::io::AsyncWrite;
use tokio::sync::mpsc::UnboundedReceiver;

use super::{Wake, has_something_to_wake_on};
use crate::background::Background;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl AsyncWrite for Capture {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

struct Session(Arc<Background>);

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::new("s")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn background(&self) -> Option<Arc<dyn servo_agent_sdk::BackgroundProcesses>> {
        Some(Arc::clone(&self.0) as _)
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        unreachable!("a wake starts nothing")
    }
}

/// A session with real processes and a listener for its wakes.
struct Running {
    background: Arc<Background>,
    events: UnboundedReceiver<BackgroundWakeEvent>,
    root: tempfile::TempDir,
}

impl Running {
    /// Start `jobs`, each a name and a shell script, under ids `1` and up.
    async fn start(jobs: &[(Option<&str>, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let background = Background::new(
            Arc::new(crate::exec::LocalExecutor::new()),
            vec![("PATH".to_owned(), "/usr/bin:/bin".to_owned())],
            Duration::from_millis(200),
            root.path(),
        );
        let (tx, events) = tokio::sync::mpsc::unbounded_channel();
        background.set_wake_listener(Some(Arc::new(move |event| {
            let _ = tx.send(event);
        })));
        for (index, (name, script)) in jobs.iter().enumerate() {
            let argv = ["/bin/sh", "-c", script].map(str::to_owned).to_vec();
            let job = BackgroundStart::new((index + 1).to_string(), argv, root.path())
                .with_label(name.map(str::to_owned));
            background.start_for(&job).await.unwrap();
        }
        Self {
            background,
            events,
            root,
        }
    }

    /// Run `wake` with `line`'s words, and answer the exit code and what it wrote.
    async fn wake(&self, line: &str) -> (i32, String, String) {
        let out = Capture::default();
        let err = Capture::default();
        let argv = line.split_whitespace().map(str::to_owned).collect();
        let mut invocation = Invocation::new(argv, self.root.path().to_path_buf());
        invocation.session = Some(Arc::new(Session(Arc::clone(&self.background))));
        let code = Wake
            .invoke(invocation, CommandIo::new(out.clone(), err.clone()))
            .await
            .unwrap();
        let text = |held: &Capture| String::from_utf8(held.0.lock().unwrap().clone()).unwrap();
        (code, text(&out), text(&err))
    }

    async fn ended(&self, id: &str) {
        self.background
            .wait(id, Some(Duration::from_secs(5)))
            .await
            .unwrap();
    }

    /// The next wake, as the model reads it.
    async fn message(&mut self) -> String {
        let event = tokio::time::timeout(Duration::from_secs(5), self.events.recv())
            .await
            .expect("a wake arrives")
            .expect("the listener stays");
        crate::wake_prompt(&event)
    }

    fn armed(&self) -> Vec<String> {
        self.background
            .entries()
            .into_iter()
            .filter(|entry| entry.wake_armed)
            .map(|entry| entry.id)
            .collect()
    }
}

const RUNS_ON: (Option<&str>, &str) = (None, "exec sleep 30");
const ENDS_SOON: (Option<&str>, &str) = (None, "sleep 0.3");

#[tokio::test]
async fn several_ids_are_waited_for_together_and_told_in_one_message() {
    let mut running = Running::start(&[
        (Some("build the docs!"), "sleep 0.2"),
        (None, "sleep 0.4; exit 3"),
    ])
    .await;

    let (code, out, _) = running.wake("1 2 1").await;

    assert_eq!((code, out.as_str()), (0, "wake armed for 1, 2\n"));
    assert_eq!(running.armed(), ["1", "2"]);
    assert_eq!(
        running.message().await,
        "Background jobs you asked to wake on ended:\n\
         - 1 (build-the-docs-): exited 0 after 0s\n\
         - 2: exited 3 after 0s\n\
         Use job logs <id> for the output, then continue."
    );
    assert!(running.armed().is_empty());
}

#[tokio::test]
async fn a_job_that_has_ended_is_printed_and_the_others_are_armed() {
    let mut running = Running::start(&[(None, "exit 0"), ENDS_SOON]).await;
    running.ended("1").await;

    let (code, out, _) = running.wake("1 2").await;

    assert_eq!(code, 0);
    assert_eq!(
        out,
        "wake armed for 2\n1 already ended (exited 0); no wake armed\n"
    );
    let message = running.message().await;
    assert!(!message.contains("- 1"), "{message}");
}

#[tokio::test]
async fn all_and_any_say_what_they_cover_or_that_nothing_runs() {
    let running = Running::start(&[RUNS_ON, RUNS_ON]).await;
    for line in ["", "all", "any", "--only commands", "any --only=commands"] {
        assert_eq!(
            running.wake(line).await.1,
            "wake armed for 1, 2\n",
            "{line}"
        );
    }
    assert_eq!(
        running.wake("--only agents").await.1,
        "no agents are running\n"
    );
    running.background.stop_all().await.unwrap();

    let idle = Running::start(&[]).await;
    assert_eq!(idle.wake("").await.1, "no background jobs are running\n");
    assert_eq!(
        idle.wake("any --only commands").await.1,
        "no background commands are running\n"
    );
}

#[tokio::test]
async fn nothing_is_armed_when_one_id_is_unknown() {
    let running = Running::start(&[RUNS_ON]).await;

    let (code, out, err) = running.wake("1 9").await;

    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.ends_with("background job 9 is unknown\n"), "{err}");
    assert!(running.armed().is_empty());
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn a_job_of_an_earlier_run_of_the_session_has_ended() {
    let running = Running::start(&[]).await;
    let jobs = running.root.path().join("jobs");
    std::fs::create_dir_all(&jobs).unwrap();
    std::fs::write(jobs.join("4.log"), "done\n").unwrap();

    let (code, out, _) = running.wake("4").await;

    assert_eq!(
        (code, out.as_str()),
        (0, "4 already ended; no wake armed\n")
    );
}

#[tokio::test]
async fn an_agent_of_an_agent_is_refused() {
    let running = Running::start(&[]).await;

    let (code, _, err) = running.wake("3.1").await;

    assert_eq!(code, 1);
    assert!(err.contains("agent 3.1 reports to agent 3"), "{err}");
}

#[tokio::test]
async fn lines_that_do_not_fit_are_refused_with_the_usage() {
    let running = Running::start(&[]).await;
    for (line, said) in [
        ("all 1", "all and any take no id beside them"),
        ("1 any", "all and any take no id beside them"),
        ("1 --only agents", "--only narrows all or any, not an id"),
        ("--only jobs", "--only takes agents or commands"),
        ("--only", "--only takes agents or commands"),
        ("--only agents --only commands", "--only was given twice"),
        ("--timeout 1", "unknown option --timeout"),
    ] {
        let (code, out, err) = running.wake(line).await;
        assert_eq!((code, out.as_str()), (2, ""), "{line}");
        assert_eq!(err, format!("wake: {said}\n{}\n", super::USAGE), "{line}");
    }
}

#[tokio::test]
async fn waiting_asks_nothing_and_works_read_only() {
    assert_eq!(
        Wake.effect(&["all".to_owned()]).await,
        CommandEffect::Session
    );
    assert!(Wake.honors_read_only());
    assert!(!Wake.requires_owner());
    let spec = Wake.spec();
    assert!(spec.help.contains("you can safely end your turn"));
    assert!(spec.summary.contains("prefer it over `sleep`"));
}

#[test]
fn wake_goes_with_what_it_waits_for() {
    for commands in [&["job"][..], &["agent", "skill"]] {
        assert!(
            has_something_to_wake_on(commands.iter().copied()),
            "{commands:?}"
        );
    }
    assert!(!has_something_to_wake_on(["skill", "wake"]));
}

#[test]
fn a_job_that_cannot_be_checked_is_named_and_not_armed() {
    let stuck = BackgroundEntry::command(
        "2",
        BackgroundStatus::new(BackgroundState::Running, "/x", 0)
            .with_unverified(Some("no guard".to_owned())),
    );
    let running = BackgroundEntry::command(
        "1",
        BackgroundStatus::new(BackgroundState::Running, "/x", 0),
    );

    let said = super::report(&[running, stuck.clone()], false).unwrap();
    assert_eq!(
        said,
        [
            "wake armed for 1",
            "unverified background job 2 was not armed: no guard"
        ]
    );
    let refused = super::report(&[stuck], false).unwrap_err();
    assert!(refused.to_string().contains("no guard"), "{refused}");
}

impl Running {
    /// Start `script` under `id`, as `made` sets the start up.
    async fn add(
        &self,
        id: &str,
        script: &str,
        made: impl FnOnce(BackgroundStart) -> BackgroundStart,
    ) {
        let argv = ["/bin/sh", "-c", script].map(str::to_owned).to_vec();
        let job = made(BackgroundStart::new(id, argv, self.root.path()));
        self.background.start_for(&job).await.unwrap();
    }
}

#[tokio::test]
async fn all_and_any_leave_an_excluded_job_out_and_its_id_does_not() {
    let mut running = Running::start(&[ENDS_SOON]).await;
    running
        .add("2", "exec sleep 30", |job| job.with_excluded(true))
        .await;

    for line in ["all", "any", "--only commands"] {
        assert_eq!(running.wake(line).await.1, "wake armed for 1\n", "{line}");
    }
    assert_eq!(running.armed(), ["1"]);
    running.message().await;
    assert_eq!(running.wake("2").await.1, "wake armed for 2\n");
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn only_excluded_jobs_running_is_said_and_arms_nothing() {
    let running = Running::start(&[]).await;
    running
        .add("1", "exec sleep 30", |job| {
            job.with_excluded(true)
                .with_label(Some("dev server".to_owned()))
        })
        .await;
    assert_eq!(
        running.wake("").await.1,
        "nothing to wait for: job 1 (dev-server) is excluded; wake 1 waits for it\n"
    );
    running
        .add("2", "exec sleep 30", |job| job.with_excluded(true))
        .await;
    assert_eq!(
        running.wake("any").await.1,
        "nothing to wait for: jobs 1, 2 are excluded; wake 1 2 waits for them\n"
    );
    assert_eq!(
        running.wake("--only agents").await.1,
        "no agents are running\n"
    );
    assert!(!running.background.has_pending_wake());
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn an_excluded_job_that_ended_by_itself_is_told_once_with_the_next_wake() {
    let mut running = Running::start(&[ENDS_SOON, (None, "sleep 1")]).await;
    running
        .add("3", "exit 1", |job| {
            job.with_excluded(true).with_label(Some("dev".to_owned()))
        })
        .await;
    running.ended("3").await;
    // It starts no turn of its own.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(running.events.try_recv().is_err());

    running.wake("1").await;
    let first = running.message().await;
    assert!(
        first.contains("Excluded jobs that ended too:\n- 3 (dev): exited 1 after 0s\n"),
        "{first}"
    );
    running.wake("2").await;
    let second = running.message().await;
    assert!(!second.contains("Excluded"), "{second}");
}

#[tokio::test]
async fn a_wake_armed_as_a_job_starts_hears_one_that_ends_at_once() {
    let mut running = Running::start(&[]).await;
    running.add("1", "exit 0", |job| job.with_wake(true)).await;
    assert!(running.message().await.contains("- 1: exited 0"));
}

#[tokio::test]
async fn a_start_that_cannot_arm_its_wake_starts_nothing() {
    let running = Running::start(&[]).await;
    running.background.set_wake_listener(None);
    let argv = vec!["/bin/sleep".to_owned(), "30".to_owned()];
    let job = BackgroundStart::new("1", argv, running.root.path()).with_wake(true);

    let error = running.background.start_for(&job).await.unwrap_err();

    assert!(error.to_string().contains("no session is listening"));
    assert!(running.background.entries().is_empty());
}
