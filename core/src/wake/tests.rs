use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    BackgroundEntry, BackgroundKill, BackgroundProcesses as _, BackgroundStart, BackgroundState,
    BackgroundStatus, BackgroundWakeEvent, CallId, ChildSpec, Command, CommandEffect, CommandIo,
    Invocation, Result, SessionId, SessionOps, SessionRef, Spawned,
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

    fn background(&self) -> Option<Arc<dyn servo_agent_plugin_sdk::BackgroundProcesses>> {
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

    /// Let the held job `id` end.
    fn end(&self, id: &str) {
        std::fs::write(self.root.path().join(format!("end-{id}")), "").unwrap();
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
/// Jobs that run until the test ends them with [`Running::end`], so that a slow machine
/// cannot let one end before the wake is armed.
const HELD_1: (Option<&str>, &str) = (None, "until [ -e end-1 ]; do sleep 0.02; done");
const HELD_2: (Option<&str>, &str) = (None, "until [ -e end-2 ]; do sleep 0.02; done; exit 3");

#[tokio::test]
async fn several_ids_are_waited_for_together_and_told_in_one_message() {
    let mut running = Running::start(&[(Some("build the docs!"), HELD_1.1), HELD_2]).await;

    let (code, out, _) = running.wake("1 2 1").await;

    assert_eq!((code, out.as_str()), (0, "wake armed for 1, 2\n"));
    assert_eq!(running.armed(), ["1", "2"]);
    running.end("1");
    running.ended("1").await;
    running.end("2");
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
    let mut running = Running::start(&[(None, "exit 0"), HELD_2]).await;
    running.ended("1").await;

    let (code, out, _) = running.wake("1 2").await;

    assert_eq!(code, 0);
    assert_eq!(
        out,
        "wake armed for 2\n1 already ended (exited 0); no wake armed\n"
    );
    running.end("2");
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
        ("--in 59s", "--in takes a time from 1m to 24h, such as 10m"),
        ("--in=25h", "--in takes a time from 1m to 24h, such as 10m"),
        ("--in", "--in takes a time from 1m to 24h, such as 10m"),
        ("--in 5m --in 6m", "--in was given twice"),
        (
            "01K3TA --in 5m",
            "--in waits for time alone, so it takes nothing beside it",
        ),
        ("01K3TA all", "all and any take no id beside them"),
        ("01K3TA any", "all and any take no id beside them"),
        (
            "01K3TA --only agents",
            "--only narrows all or any, not an id",
        ),
        (
            "01K3TA --on-output done",
            "--on-output takes the id of one command",
        ),
        (
            "2 01K3TA --on-output done",
            "--on-output takes the id of one command",
        ),
        ("2 --all", "unknown option --all"),
        (
            "1 --in 5m",
            "--in waits for time alone, so it takes nothing beside it",
        ),
        (
            "--in 5m --within 6m",
            "--in waits for time alone, so it takes nothing beside it",
        ),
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
    assert!(spec.summary.contains("you can safely end your turn"));
    for word in ["all", "any"] {
        assert_eq!(
            spec.subcommand_help(&[word.to_owned(), "--help".to_owned()]),
            Some(spec.help.as_str())
        );
    }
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
    let mut running = Running::start(&[HELD_1]).await;
    running
        .add("2", "exec sleep 30", |job| job.with_excluded(true))
        .await;

    for line in ["all", "any", "--only commands"] {
        assert_eq!(running.wake(line).await.1, "wake armed for 1\n", "{line}");
    }
    assert_eq!(running.armed(), ["1"]);
    running.end("1");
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
    let mut running = Running::start(&[HELD_1, HELD_2]).await;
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
    running.end("1");
    let first = running.message().await;
    assert!(
        first.contains("Excluded jobs that ended too:\n- 3 (dev): exited 1 after 0s\n"),
        "{first}"
    );
    running.wake("2").await;
    running.end("2");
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

#[tokio::test]
async fn a_wake_whose_time_is_up_names_what_ended_and_what_still_runs() {
    let mut running = Running::start(&[HELD_1, (Some("wait pr"), "exec sleep 30")]).await;

    let (_, out, _) = running.wake("1 2 --within 1s").await;
    running.end("1");

    assert_eq!(out, "wake armed for 1, 2\n");
    assert_eq!(
        running.message().await,
        "1s is up. Still running:\n\
         - 2 (wait-pr): running for 1s\n\
         Ended:\n\
         - 1: exited 0 after 0s\n\
         Nothing was stopped. This wake is used up: run wake again to keep waiting.\n\
         Use job logs <id> for the output, then continue."
    );
    assert!(!running.background.has_pending_wake());
    assert!(running.armed().is_empty());
    // Nothing was stopped, and the wake can be armed again.
    assert_eq!(running.background.active_ids(), ["2"]);
    assert_eq!(running.wake("2").await.1, "wake armed for 2\n");
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn a_wake_that_fires_first_forgets_its_time() {
    let mut running = Running::start(&[HELD_1]).await;
    running.wake("--within=1s").await;
    running.end("1");
    assert!(running.message().await.contains("ended:\n- 1: exited 0"));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(running.events.try_recv().is_err());
}

#[tokio::test]
async fn a_time_limit_says_nothing_when_the_model_stopped_everything() {
    let mut running = Running::start(&[RUNS_ON]).await;
    running.wake("1 --within 1s").await;
    running.background.set_passes(Arc::new(AllModel));
    let kill = BackgroundKill::new("1").with_origin(Some(CallId::new("c")));
    running.background.kill_for(&kill).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(running.events.try_recv().is_err());
    assert!(!running.background.has_pending_wake());
}

struct AllModel;

impl crate::background::Passes for AllModel {
    fn issue(&self, _: Option<&CallId>) -> crate::background::JobPass {
        crate::background::JobPass::default()
    }

    fn by_model(&self, _: &CallId) -> bool {
        true
    }
}

#[test]
fn a_time_is_a_number_of_seconds_minutes_or_hours() {
    for (typed, seconds) in [("90s", 90), ("20m", 1200), ("1h", 3600)] {
        assert_eq!(
            super::time(typed),
            Some(Duration::from_secs(seconds)),
            "{typed}"
        );
    }
    for typed in ["", "s", "0s", "1d", "1.5h", "-1s", "10", "1 h", "é"] {
        assert_eq!(super::time(typed), None, "{typed}");
    }
    assert_eq!(super::time("18446744073709551615h"), None);
}

#[tokio::test]
async fn a_time_that_cannot_be_read_is_refused() {
    let running = Running::start(&[]).await;
    for (line, said) in [
        ("--within", "--within takes a time such as 90s, 20m, or 1h"),
        (
            "--within soon",
            "--within takes a time such as 90s, 20m, or 1h",
        ),
        ("--within 1s --within 2s", "--within was given twice"),
    ] {
        let (code, _, err) = running.wake(line).await;
        assert_eq!(code, 2, "{line}");
        assert!(err.starts_with(&format!("wake: {said}\n")), "{err}");
    }
}

/// What a wake on output is told.
const PRINTED: &str = "Background job 1 (dev-server) printed the text you waited for. It is \
     still running.\nUse job logs 1 for the output, then continue.";

/// A job that writes what `script` does and goes on running.
async fn serving(script: &str) -> Running {
    Running::start(&[(Some("dev server"), &format!("{script}; exec sleep 30"))]).await
}

#[tokio::test]
async fn a_wake_on_output_fires_when_a_line_with_the_text_is_written() {
    let mut running =
        serving("sleep 0.3; printf 'listening '; sleep 0.2; printf 'on 3000\\n'").await;

    let (code, out, _) = running.wake("1 --on-output 3000").await;

    assert_eq!((code, out.as_str()), (0, "wake armed for 1\n"));
    assert_eq!(running.message().await, PRINTED);
    assert!(!running.background.has_pending_wake());
    assert_eq!(running.background.active_ids(), ["1"]);
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn a_line_that_is_in_the_log_already_is_printed_and_arms_nothing() {
    let running = serving("printf '\\033[32mready\\033[0m on port 80\\n'").await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (code, out, _) = running.wake("1 --on-output=ready").await;

    assert_eq!((code, out.as_str()), (0, "ready on port 80\n"));
    assert!(!running.background.has_pending_wake());
    // Matching is exact, so another case does not count.
    assert_eq!(
        running.wake("1 --on-output Ready").await.1,
        "wake armed for 1\n"
    );
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn a_long_line_is_cut() {
    let running = serving("printf 'ready%0600d\\n' 0").await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (_, out, _) = running.wake("1 --on-output ready").await;

    assert_eq!(out.trim_end().len(), 500);
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn a_job_that_ends_without_the_text_wakes_as_an_ended_one() {
    let mut running = Running::start(&[HELD_1]).await;
    running.wake("1 --on-output ready").await;
    running.end("1");
    assert!(running.message().await.contains("ended:\n- 1: exited 0"));
}

#[tokio::test]
async fn a_wake_on_output_takes_a_time_limit_too() {
    let mut running = serving("true").await;
    running.wake("1 --on-output never --within 1s").await;
    assert!(
        running
            .message()
            .await
            .starts_with("1s is up. Still running:\n- 1 (dev-server)")
    );
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn on_output_takes_one_command_and_some_text() {
    let running = Running::start(&[]).await;
    let one = "--on-output takes the id of one command";
    let text = "--on-output takes the text to wait for";
    for (line, said) in [
        ("--on-output x", one),
        ("all --on-output x", one),
        ("any --on-output x", one),
        ("1 2 --on-output x", one),
        ("1 --on-output", text),
        ("1 --on-output=", text),
        (
            "1 --on-output x --on-output y",
            "--on-output was given twice",
        ),
    ] {
        let (code, _, err) = running.wake(line).await;
        assert_eq!(code, 2, "{line}");
        assert!(err.starts_with(&format!("wake: {said}\n")), "{line}: {err}");
    }
    let (code, _, err) = running.wake("7 --on-output x").await;
    assert_eq!(code, 1, "{err}");
}

#[test]
fn a_secret_cannot_be_guessed_from_whether_a_line_matches() {
    let redact = |line: &str| line.replace("hunter2", "[redacted]");
    assert!(!super::line_has("key hunter2\n", "hunter", redact));
    assert!(!super::line_has("key hun\u{1b}[1mter2\n", "hunter", redact));
    assert!(super::line_has("key hunter2\n", "key", redact));
}

#[tokio::test]
async fn a_log_past_its_cap_is_warned_about() {
    let running = Running::start(&[]).await;
    running.background.set_log_cap(8);
    running
        .add("1", "echo 1234567; echo ready; exec sleep 30", |job| job)
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (code, out, err) = running.wake("1 --on-output ready").await;

    assert_eq!((code, out.as_str()), (0, "wake armed for 1\n"));
    assert!(err.contains("past its size cap"), "{err}");
    running.background.stop_all().await.unwrap();
}

#[tokio::test]
async fn a_job_that_has_ended_still_has_its_log_read_first() {
    let running = Running::start(&[(None, "printf 'ready'")]).await;
    running.ended("1").await;

    assert_eq!(running.wake("1 --on-output ready").await.1, "ready\n");
    assert_eq!(
        running.wake("1 --on-output nothing").await.1,
        "1 already ended (exited 0); no wake armed\n"
    );
}

#[tokio::test(start_paused = true)]
async fn a_wake_on_time_alone_needs_nothing_that_runs() {
    let mut running = Running::start(&[]).await;
    assert_eq!(
        running.wake("--in 10m").await,
        (0, "wake armed in 10m\n".to_owned(), String::new())
    );
    assert!(running.background.has_pending_wake());
    let timer = running.background.timer().unwrap();
    assert_eq!(timer.time, Duration::from_secs(600));
    tokio::time::sleep(Duration::from_secs(601)).await;
    let event = running.events.try_recv().unwrap();
    assert_eq!(
        event.trigger(),
        servo_agent_plugin_sdk::WakeTrigger::Timer { seconds: 600 }
    );
    assert_eq!(
        crate::wake_prompt(&event),
        "10m is up, which you asked to wait.\nThis wake is used up: run wake again to keep \
         waiting, or continue with what you waited for."
    );
    assert!(!running.background.has_pending_wake());
    assert!(running.background.timer().is_none());
}

#[tokio::test(start_paused = true)]
async fn a_second_one_takes_the_place_of_the_first() {
    let mut running = Running::start(&[]).await;
    running.wake("--in 5m").await;
    assert_eq!(
        running.wake("--in 1h").await.1,
        "wake armed in 1h, in place of the one for 5m\n"
    );
    tokio::time::sleep(Duration::from_secs(1_000)).await;
    assert!(running.events.try_recv().is_err());
    tokio::time::sleep(Duration::from_secs(3_000)).await;
    assert!(running.events.try_recv().is_ok());
    assert!(running.events.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn one_that_is_stopped_or_ends_with_its_session_starts_no_turn() {
    let mut running = Running::start(&[]).await;
    running.wake("--in 5m").await;
    assert!(running.background.stop_timer());
    assert!(!running.background.stop_timer());
    running.wake("--in 5m").await;
    running.background.stop_all().await.unwrap();
    assert!(!running.background.has_pending_wake());
    running.wake("--in 5m").await;
    running.background.call_off_wakes();
    tokio::time::sleep(Duration::from_secs(1_000)).await;
    assert!(running.events.try_recv().is_err());
}

#[tokio::test]
async fn an_excluded_job_that_ended_is_told_with_it() {
    let mut running = Running::start(&[]).await;
    running
        .add("1", "exit 1", |job| job.with_excluded(true))
        .await;
    running.ended("1").await;
    // Only now, since the job takes real time.
    tokio::time::pause();
    running.wake("--in 1m").await;
    tokio::time::sleep(Duration::from_secs(61)).await;
    let message = crate::wake_prompt(&running.events.try_recv().unwrap());
    assert!(
        message.starts_with(
            "1m is up, which you asked to wait.\nExcluded jobs that ended:\n- 1: exited 1"
        ),
        "{message}"
    );
}

/// Each look is a turn, and nothing else would end them.
#[tokio::test(start_paused = true)]
async fn no_more_are_armed_after_fifty_until_the_owner_says_something() {
    let mut running = Running::start(&[]).await;
    for _ in 0..50 {
        assert_eq!(running.wake("--in 1m").await.0, 0);
        tokio::time::sleep(Duration::from_secs(61)).await;
        assert!(running.events.try_recv().is_ok());
    }
    let (code, out, err) = running.wake("--in 1m").await;
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("until they send a message"), "{err}");
    assert!(!running.background.has_pending_wake());
    running.background.heard_owner();
    assert_eq!(running.wake("--in 1m").await.0, 0);
}

#[test]
fn a_workflow_that_is_named_needs_no_wake() {
    let state = servo_agent_plugin_sdk::WorkflowState::Running;
    let entry = BackgroundEntry::workflow("3", "sort-issues", state, 0, None);
    let said = super::report(std::slice::from_ref(&entry), true).expect("an answer");
    let why = "workflow 3 tells you by itself when it needs you and when it ends; no wake armed";
    assert_eq!(said, [why]);
    assert!(
        super::report(&[entry], false)
            .expect("an answer")
            .is_empty()
    );
}

#[test]
fn a_line_is_parted_into_sessions_and_what_else_it_waits_for() {
    let apart = |line: &str| {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        let (on, rest) = super::OnSessions::apart(&words);
        (on.ids.join(" "), on.all, rest.join(" "))
    };
    let parted = |ids: &str, all, rest: &str| (ids.to_owned(), all, rest.to_owned());
    assert_eq!(
        apart("2 01K3TA --within 20m 01k3ta --all"),
        parted("01K3TA", true, "2 --within 20m")
    );
    // The value of an option is no ID.
    assert_eq!(
        apart("3 --on-output 0 --within 05m"),
        parted("", false, "3 --on-output 0 --within 05m")
    );
}
