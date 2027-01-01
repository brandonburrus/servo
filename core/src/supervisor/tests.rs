use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;

use super::*;

struct FakeChild {
    signals: Arc<Mutex<Vec<Signal>>>,
    waits: Arc<AtomicUsize>,
    gate: Option<Arc<Notify>>,
    record_fails: bool,
    recorded: Arc<Mutex<Vec<PathBuf>>>,
}

#[async_trait]
impl ExecChild for FakeChild {
    fn stdin(&mut self) -> Option<Box<dyn AsyncWrite + Send + Unpin>> {
        None
    }

    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin> {
        Box::new(tokio::io::empty())
    }

    fn signal_group(&self, signal: Signal) -> servo_agent_plugin_sdk::Result<()> {
        self.signals.lock().unwrap().push(signal);
        Ok(())
    }

    fn guard(&self, path: &Path) -> servo_agent_plugin_sdk::Result<()> {
        if self.record_fails {
            return Err(Error::Process("cannot write the record".to_owned()));
        }
        self.recorded.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }

    async fn wait(&mut self) -> servo_agent_plugin_sdk::Result<ExitStatus> {
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        self.waits.fetch_add(1, Ordering::SeqCst);
        Ok(ExitStatus::new(Some(0), None))
    }
}

type FakeParts = (
    FakeChild,
    Arc<Mutex<Vec<Signal>>>,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<PathBuf>>>,
);

fn fake(record_fails: bool) -> FakeParts {
    let signals = Arc::new(Mutex::new(Vec::new()));
    let waits = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::new(Mutex::new(Vec::new()));
    (
        FakeChild {
            signals: Arc::clone(&signals),
            waits: Arc::clone(&waits),
            gate: None,
            record_fails,
            recorded: Arc::clone(&recorded),
        },
        signals,
        waits,
        recorded,
    )
}

#[tokio::test]
async fn commands_in_one_guard_directory_take_distinct_names_forever() {
    let records = tempfile::tempdir().unwrap();
    let (child, _, _, _) = fake(false);
    let mut first = Supervisor::start(Box::new(child), Some(records.path()))
        .await
        .unwrap();
    let first_path = first.guard.clone().unwrap();

    let (child, _, _, _) = fake(false);
    let mut second = Supervisor::start(Box::new(child), Some(records.path()))
        .await
        .unwrap();
    let second_path = second.guard.clone().unwrap();
    assert_ne!(first_path, second_path);
    assert!(first_path.exists() && second_path.exists());

    second.disarm();
    first.disarm();
    assert!(!first_path.exists() && !second_path.exists());

    let (child, _, _, _) = fake(false);
    let mut third = Supervisor::start(Box::new(child), Some(records.path()))
        .await
        .unwrap();
    let third_path = third.guard.clone().unwrap();
    assert_ne!(
        third_path, first_path,
        "a released ordinal is not handed out again"
    );
    assert_ne!(third_path, second_path);
    third.disarm();
}

#[tokio::test]
async fn a_record_failure_kills_reaps_and_removes_the_reservation() {
    let records = tempfile::tempdir().unwrap();
    let (child, signals, waits, _) = fake(true);
    let failure = Supervisor::start(Box::new(child), Some(records.path()))
        .await
        .expect_err("the record could not be written");
    assert!(matches!(failure.kind, GuardFailureKind::Record(_)));
    assert_eq!(*signals.lock().unwrap(), [Signal::Kill]);
    assert_eq!(waits.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read_dir(records.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_reservation_failure_kills_and_reaps_the_spawned_child() {
    let records = tempfile::tempdir().unwrap();
    let missing = records.path().join("missing");
    let (child, signals, waits, _) = fake(false);
    let failure = Supervisor::start(Box::new(child), Some(&missing))
        .await
        .expect_err("the directory does not exist");
    assert!(matches!(failure.kind, GuardFailureKind::Reserve(_)));
    assert_eq!(failure.path.parent(), Some(missing.as_path()));
    assert_eq!(*signals.lock().unwrap(), [Signal::Kill]);
    assert_eq!(waits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn dropping_a_supervisor_kills_then_reaps_before_removing_the_guard() {
    let records = tempfile::tempdir().unwrap();
    let gate = Arc::new(Notify::new());
    let signals = Arc::new(Mutex::new(Vec::new()));
    let waits = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let child = FakeChild {
        signals: Arc::clone(&signals),
        waits: Arc::clone(&waits),
        gate: Some(Arc::clone(&gate)),
        record_fails: false,
        recorded,
    };
    let supervisor = Supervisor::start(Box::new(child), Some(records.path()))
        .await
        .unwrap();
    let guard = supervisor.guard.clone().unwrap();
    drop(supervisor);

    assert_eq!(*signals.lock().unwrap(), [Signal::Kill]);
    tokio::task::yield_now().await;
    assert_eq!(
        waits.load(Ordering::SeqCst),
        0,
        "the child cannot be reaped before it exits"
    );
    assert!(
        guard.exists(),
        "the guard stays while the group can still run"
    );
    gate.notify_one();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while guard.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the guard was never removed"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(waits.load(Ordering::SeqCst), 1);
}

/// What the child started can outlive it, so the group is killed even when the child
/// itself stops when asked.
#[tokio::test]
async fn stopping_a_child_that_exits_in_time_still_kills_its_group() {
    let (child, signals, waits, _) = fake(false);
    let mut supervisor = Supervisor::start(Box::new(child), None)
        .await
        .expect("nothing to record");

    let status = supervisor
        .stop(Duration::from_secs(5))
        .await
        .expect("the child exits");

    assert_eq!(status, ExitStatus::new(Some(0), None));
    assert_eq!(waits.load(Ordering::SeqCst), 1);
    assert_eq!(*signals.lock().unwrap(), [Signal::Int, Signal::Kill]);
    supervisor.disarm();
}
