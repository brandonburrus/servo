//! A command that outlives the default timeout goes on as a background job.

use servo_agent_plugin_sdk::{
    BackgroundProcesses as _, BackgroundState, BackgroundStatus, BackgroundWakeEvent, Redaction,
    Redactor, StreamRedaction,
};
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::plugins::RedactionBoundary;

/// Hides `hunter22`, also when it arrives in pieces.
struct Hides;

const SECRET: &str = "hunter22";

impl Redactor for Hides {
    fn id(&self) -> &str {
        "hides"
    }

    fn redact(&self, text: &str, _known: &[String]) -> Redaction {
        let count = text.matches(SECRET).count();
        Redaction::new(text.replace(SECRET, "[redacted]"), count)
    }

    fn redact_stream(&self, text: &str, _known: &[String]) -> StreamRedaction {
        let held = (1..SECRET.len())
            .rev()
            .find(|&held| text.ends_with(&SECRET[..held]));
        let safe = text.len() - held.unwrap_or(0);
        StreamRedaction::new(text[..safe].replace(SECRET, "[redacted]"), safe)
    }
}

/// A shell of a session with a default timeout of a second, and what wakes it.
struct Place {
    root: tempfile::TempDir,
    shell: Shell,
    background: Arc<Background>,
    woken: UnboundedReceiver<BackgroundWakeEvent>,
    pass: Option<crate::plugins::RedactionPass>,
}

impl Place {
    fn new() -> Self {
        Self::with(|_| {}, false)
    }

    fn with(change: impl FnOnce(&mut ShellSettings), hides: bool) -> Self {
        let root = tempfile::tempdir().expect("temp dir");
        let session = root.path().join("session");
        for dir in ["run", "tmp"] {
            std::fs::create_dir_all(session.join(dir)).expect("a session folder");
        }
        let mut settings = ShellSettings::new(root.path());
        settings.default_timeout_s = 1;
        settings.guard_dir = Some(session.join("run"));
        settings.temp_dir = Some(session.join("tmp"));
        settings.outputs_dir = Some(session.join("outputs"));
        settings.session_dir = Some(session);
        change(&mut settings);
        let shell = Shell::with_env(
            Arc::new(LocalExecutor::new()),
            settings,
            [(
                "PATH".to_owned(),
                std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned()),
            )],
        );
        let background = shell.background().expect("a session has one");
        let (tx, woken) = tokio::sync::mpsc::unbounded_channel();
        background.set_wake_listener(Some(Arc::new(move |event| {
            let _ = tx.send(event);
        })));
        let boundary = RedactionBoundary::new(hides.then(|| Arc::new(Hides) as _), None);
        let pass = boundary.pass();
        background.set_redaction(boundary);
        Self {
            root,
            shell,
            background,
            woken,
            pass,
        }
    }

    fn session(&self) -> PathBuf {
        self.root.path().join("session")
    }

    async fn run(&self, call: ShellCall<'_>) -> Outcome {
        self.run_until(call, &CancellationToken::new()).await
    }

    async fn run_until(&self, call: ShellCall<'_>, cancel: &CancellationToken) -> Outcome {
        self.shell
            .run_with_redaction(call, cancel, None, self.pass.as_ref())
            .await
            .expect("the command runs")
    }

    /// Run `command` until it is a job, and give what the call answered.
    async fn hand_over(&self, command: &str) -> Outcome {
        let outcome = self
            .run(ShellCall {
                soft: Some(&soft(command)),
                ..ShellCall::new("call_test", command)
            })
            .await;
        assert_eq!(outcome.job.as_deref(), Some("1"), "{outcome:?}");
        outcome
    }

    /// How job 1 ended, and all of its log.
    async fn ended(&self) -> (BackgroundStatus, String) {
        let status = self
            .background
            .wait("1", Some(Duration::from_secs(20)))
            .await
            .expect("the job ends");
        assert!(status.ended_at_ms.is_some(), "{status:?}");
        let log = std::fs::read(self.session().join("jobs/1.log")).expect("its log");
        (status, String::from_utf8_lossy(&log).into_owned())
    }

    /// The process records of commands and of jobs.
    fn guards(&self) -> (usize, usize) {
        let count = |dir: &str| {
            std::fs::read_dir(self.session().join(dir)).map_or(0, |entries| entries.count())
        };
        (count("run"), count("jobs/run"))
    }
}

fn soft(line: &str) -> Handover<'static> {
    Handover {
        label: "Run it".to_owned(),
        line: line.to_owned(),
        scope: None,
    }
}

#[tokio::test]
async fn a_command_past_the_default_timeout_goes_on_as_a_job_and_wakes_at_its_end() {
    let mut place = Place::new();
    let line = "echo before; until [ -e go ]; do sleep 0.05; done; echo after; exit 3";
    let outcome = place.hand_over(line).await;

    assert_eq!(outcome.output, "before\n");
    assert_eq!(outcome.stopped, None);
    assert_eq!((outcome.status.code, outcome.status.signal), (None, None));
    assert_eq!(outcome.output_path, None, "nothing was left out");
    assert!(outcome.duration >= Duration::from_secs(1));
    assert!(outcome.header().starts_with("running job=1 1."));
    assert_eq!(place.guards(), (0, 1), "its record moved");

    let [job] = place.background.entries().try_into().expect("one job");
    assert_eq!(job.label.as_deref(), Some("Run it"));
    assert_eq!(job.line.as_deref(), Some(line));
    assert!(job.wake_armed);
    assert!(place.woken.try_recv().is_err(), "it still runs");

    std::fs::write(place.root.path().join("go"), "").expect("write");
    let (status, log) = place.ended().await;
    assert!(
        matches!(status.state, BackgroundState::Exited(exit) if exit.code == Some(3)),
        "{status:?}"
    );
    assert_eq!(log, "before\nafter\n");
    assert_eq!(place.guards(), (0, 0));
    let woken = place.woken.recv().await.expect("a wake");
    assert_eq!(woken.jobs.len(), 1);
}

#[tokio::test]
async fn only_a_call_that_may_and_sets_no_timeout_goes_on() {
    let place = Place::new();
    let soft = soft("sleep 30");
    let own = ShellCall {
        soft: Some(&soft),
        ..call("sleep 30", 1)
    };
    let hard = ShellCall::new("call_test", "sleep 30");
    for call in [own, hard] {
        let outcome = place.run(call).await;
        assert_eq!(outcome.stopped, Some(Stop::Timeout));
        assert_eq!(outcome.job, None);
    }
    assert!(place.background.entries().is_empty());
}

#[tokio::test]
async fn a_command_that_cannot_be_a_job_is_killed_as_before() {
    let deaf = Place::new();
    deaf.background.set_wake_listener(None);
    let unwritable = Place::new();
    std::fs::write(unwritable.session().join("jobs"), "a file").expect("write");
    for place in [deaf, unwritable] {
        let outcome = place
            .run(ShellCall {
                soft: Some(&soft("x")),
                ..ShellCall::new("call_test", "echo said; sleep 30")
            })
            .await;
        assert_eq!(outcome.stopped, Some(Stop::Timeout));
        assert_eq!(outcome.output, "said\n");
        assert!(place.background.entries().is_empty());
        assert_eq!(place.guards().0, 0);
    }
}

#[tokio::test]
async fn an_interrupt_no_longer_stops_what_became_a_job() {
    let place = Place::new();
    let cancel = CancellationToken::new();
    let line = "until [ -e go ]; do sleep 0.05; done; echo done";
    let outcome = place
        .run_until(
            ShellCall {
                soft: Some(&soft(line)),
                ..ShellCall::new("call_test", line)
            },
            &cancel,
        )
        .await;
    assert_eq!(outcome.job.as_deref(), Some("1"));
    cancel.cancel();
    std::fs::write(place.root.path().join("go"), "").expect("write");
    assert_eq!(place.ended().await.1, "done\n");
}

#[tokio::test]
async fn a_cut_output_names_the_log_which_has_all_of_it() {
    for hides in [false, true] {
        let place = Place::with(|settings| settings.inline_output_lines = 10, hides);
        let line = "seq 1 2000; until [ -e go ]; do sleep 0.05; done; echo last";
        let outcome = place.hand_over(line).await;
        assert!(
            outcome
                .output
                .contains("omitted; full output: $SESSION/jobs/1.log]"),
            "{}",
            outcome.output
        );
        assert!(outcome.output.ends_with("2000\n"), "{}", outcome.output);
        assert_eq!(
            outcome.output_path,
            Some(place.session().join("jobs/1.log"))
        );
        let saved = std::fs::read_dir(place.session().join("outputs")).expect("its folder");
        assert_eq!(saved.count(), 0, "the saved output moved");

        std::fs::write(place.root.path().join("go"), "").expect("write");
        let (status, log) = place.ended().await;
        let whole: String = (1..=2000).map(|line| format!("{line}\n")).collect();
        assert_eq!(log, format!("{whole}last\n"));
        assert!(!status.truncated);
    }
}

#[tokio::test]
async fn output_that_was_not_saved_whole_leaves_a_gap_that_the_log_names() {
    type Change = fn(&mut ShellSettings);
    let cases: [(Change, &str); 2] = [
        (|settings| settings.max_output_bytes = 100, "capped at 100"),
        (|settings| settings.outputs_dir = None, "was not saved"),
    ];
    for (change, said) in cases {
        let place = Place::with(
            |settings| {
                settings.inline_output_lines = 10;
                change(settings);
            },
            false,
        );
        let line = "seq 1 5000; until [ -e go ]; do sleep 0.05; done; echo last";
        place.hand_over(line).await;
        std::fs::write(place.root.path().join("go"), "").expect("write");
        let (status, log) = place.ended().await;
        assert!(log.starts_with("1\n2\n"), "{log}");
        assert!(log.contains(said), "{log}");
        assert!(log.ends_with("last\n"), "{log}");
        assert!(status.truncated);
    }
}

/// The limit falls into a secret, a line, and a character.
#[tokio::test]
async fn what_the_limit_splits_is_whole_in_the_log() {
    for cut in [false, true] {
        let place = Place::with(
            |settings| settings.inline_output_lines = if cut { 4 } else { 400 },
            true,
        );
        let line = "seq 1 9; printf 'key hunt'; until [ -e go ]; do sleep 0.05; done; \
                    printf 'er22 \\303'; sleep 0.2; printf '\\251 end\\n'";
        let outcome = place.hand_over(line).await;
        assert!(outcome.output.ends_with("key "), "{:?}", outcome.output);
        std::fs::write(place.root.path().join("go"), "").expect("write");
        assert_eq!(
            place.ended().await.1,
            "1\n2\n3\n4\n5\n6\n7\n8\n9\nkey [redacted] é end\n"
        );
    }

    let place = Place::new();
    let line = "printf 'caf\\303'; until [ -e go ]; do sleep 0.05; done; printf '\\251\\n'";
    assert_eq!(place.hand_over(line).await.output, "caf");
    std::fs::write(place.root.path().join("go"), "").expect("write");
    assert_eq!(place.ended().await.1, "café\n");
}

#[tokio::test]
async fn binary_output_is_described_and_goes_into_the_log() {
    let place = Place::new();
    let line = "printf '\\000\\001\\000'; until [ -e go ]; do sleep 0.05; done";
    let outcome = place.hand_over(line).await;
    assert!(outcome.binary);
    assert_eq!(
        outcome.output,
        "[binary output, 3 bytes; full output: $SESSION/jobs/1.log]"
    );
    std::fs::write(place.root.path().join("go"), "").expect("write");
    assert_eq!(place.ended().await.1, "\0\u{1}\0");
}

#[tokio::test]
async fn a_named_shell_stays_as_it_was_and_the_command_can_still_end() {
    let place = Place::new();
    let state = ShellState::default();
    let line = "export A=1; until [ -e go ]; do sleep 0.05; done; echo done";
    let outcome = place
        .run(ShellCall {
            soft: Some(&soft(line)),
            named: Some(&state),
            ..ShellCall::new("call_test", line)
        })
        .await;
    assert_eq!(
        outcome.state,
        Some(Err("the command became job 1".to_owned()))
    );
    std::fs::write(place.root.path().join("go"), "").expect("write");
    let (status, log) = place.ended().await;
    assert!(
        matches!(status.state, BackgroundState::Exited(exit) if exit.code == Some(0)),
        "{status:?}"
    );
    assert_eq!(log, "done\n");
}

#[tokio::test]
async fn a_job_that_was_a_command_stops_with_the_session() {
    let place = Place::new();
    place.hand_over("sleep 60").await;
    place.background.stop_all().await.expect("it stops");
    let (status, _) = place.ended().await;
    assert!(matches!(status.state, BackgroundState::Killed(_)));
    assert_eq!(place.guards(), (0, 0));
}
