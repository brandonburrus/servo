//! One owner for a spawned command's process group and its guard record.
//!
//! An executor only spawns, signals and waits. Deciding when to stop a child,
//! reaping it on a dropped call, and reserving a record name safely is shared
//! by every command path so none of it can drift between them.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use servo_agent_sdk::{Denial, Error, ExecChild, ExitStatus, Signal};

/// Ordinals handed out per guard directory.
///
/// Two command paths sharing a directory share this counter, so their records
/// walk one sequence rather than colliding on each other's names.
fn ordinals() -> &'static Mutex<BTreeMap<PathBuf, u64>> {
    static ORDINALS: OnceLock<Mutex<BTreeMap<PathBuf, u64>>> = OnceLock::new();
    ORDINALS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn next_ordinal(dir: &Path) -> u64 {
    let mut ordinals = ordinals().lock().unwrap_or_else(|error| error.into_inner());
    let ordinal = ordinals.entry(dir.to_path_buf()).or_insert(0);
    let current = *ordinal;
    *ordinal = current.wrapping_add(1);
    current
}

/// Why a command could not be given a guard record.
#[derive(Debug)]
pub(crate) enum GuardFailureKind {
    /// No exclusive path could be created in the guard directory.
    Reserve(std::io::Error),
    /// The executor could not write its group into the reserved path.
    Record(Box<Error>),
}

/// A guard that could not be established, naming the path it tried.
#[derive(Debug)]
pub(crate) struct GuardFailure {
    pub(crate) path: PathBuf,
    pub(crate) kind: GuardFailureKind,
}

/// Reserve a path that no other live or killed command holds.
///
/// Names use this process's pid and a directory-scoped ordinal. A killed servo
/// can leave a record on the same pid, so each candidate is created exclusively
/// and an already-taken name advances to the next ordinal rather than being
/// truncated. The file is owner-only from creation because it names a process
/// group a later resume will signal.
fn reserve(dir: &Path) -> Result<PathBuf, GuardFailure> {
    loop {
        let ordinal = next_ordinal(dir);
        let path = dir.join(format!("{}-{ordinal}.guard", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(GuardFailure {
                    path,
                    kind: GuardFailureKind::Reserve(error),
                });
            }
        }
    }
}

/// Kill a child that could not be recorded and wait for it before reporting.
async fn discard_unrecorded(child: &mut Box<dyn ExecChild>) {
    let _ = child.signal_group(Signal::Kill);
    let _ = child.wait().await;
}

/// A spawned command with its process group owned and optionally recorded.
///
/// The supervisor is the only place that stops, reaps and forgets a child on
/// teardown. Dropping it kills the group, reaps it in the background and removes
/// the guard once the child is gone; with no runtime to reap in, it still kills
/// the group and leaves the guard for the executor's resume reconciliation.
pub(crate) struct Supervisor {
    child: Option<Box<dyn ExecChild>>,
    guard: Option<PathBuf>,
}

impl Supervisor {
    /// Take ownership of `child`, recording its group before anything reads or
    /// writes the command.
    ///
    /// The record is written immediately after spawn: before a byte of output is
    /// read and before stdin is touched. A failure here kills and waits for the
    /// child, removes any reservation, and reports the path that failed, because
    /// a command that cannot be recorded could outlive a killed servo unseen.
    pub(crate) async fn start(
        mut child: Box<dyn ExecChild>,
        guard_dir: Option<&Path>,
    ) -> Result<Self, GuardFailure> {
        let Some(dir) = guard_dir else {
            return Ok(Self {
                child: Some(child),
                guard: None,
            });
        };
        let path = match reserve(dir) {
            Ok(path) => path,
            Err(failure) => {
                discard_unrecorded(&mut child).await;
                return Err(failure);
            }
        };
        if let Err(error) = child.guard(&path) {
            let _ = std::fs::remove_file(&path);
            discard_unrecorded(&mut child).await;
            return Err(GuardFailure {
                path,
                kind: GuardFailureKind::Record(Box::new(error)),
            });
        }
        Ok(Self {
            child: Some(child),
            guard: Some(path),
        })
    }

    fn child_mut(&mut self) -> &mut dyn ExecChild {
        self.child
            .as_deref_mut()
            .expect("the supervisor still owns its child")
    }

    /// A writable stdin, or `None` when the spec asked for none.
    pub(crate) fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
        self.child_mut().stdin()
    }

    /// The child's merged output stream.
    pub(crate) fn output(&mut self) -> Box<dyn tokio::io::AsyncRead + Send + Unpin> {
        self.child_mut().output()
    }

    /// Signal the child's whole process group.
    pub(crate) fn signal_group(&self, signal: Signal) -> servo_agent_sdk::Result<()> {
        self.child
            .as_ref()
            .expect("the supervisor still owns its child")
            .signal_group(signal)
    }

    /// Wait for the child to exit.
    pub(crate) async fn wait(&mut self) -> servo_agent_sdk::Result<ExitStatus> {
        self.child_mut().wait().await
    }

    /// What the sandbox refused this child.
    pub(crate) async fn denials(&mut self) -> Vec<Denial> {
        self.child_mut().denials().await
    }

    /// Stop a running command: SIGINT, a bounded grace, then SIGKILL.
    ///
    /// A failed SIGINT is ignored because the child may have exited while the
    /// timer won the race; the wait then reports what actually happened.
    pub(crate) async fn stop(
        &mut self,
        grace: std::time::Duration,
    ) -> servo_agent_sdk::Result<ExitStatus> {
        let _ = self.signal_group(Signal::Int);
        if let Ok(status) = tokio::time::timeout(grace, self.wait()).await {
            return status;
        }
        self.signal_group(Signal::Kill)?;
        self.wait().await
    }

    /// The command finished and was already waited on: remove its record and
    /// stop owning the child so dropping it cannot signal a group that may have
    /// been reused.
    pub(crate) fn disarm(&mut self) {
        self.child = None;
        if let Some(path) = self.guard.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let _ = child.signal_group(Signal::Kill);
        let guard = self.guard.take();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        handle.spawn(async move {
            let _ = child.wait().await;
            if let Some(path) = guard {
                let _ = tokio::fs::remove_file(path).await;
            }
        });
    }
}

impl fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Supervisor")
            .field("guard", &self.guard)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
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

        fn signal_group(&self, signal: Signal) -> servo_agent_sdk::Result<()> {
            self.signals.lock().unwrap().push(signal);
            Ok(())
        }

        fn guard(&self, path: &Path) -> servo_agent_sdk::Result<()> {
            if self.record_fails {
                return Err(Error::Process("cannot write the record".to_owned()));
            }
            self.recorded.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }

        async fn wait(&mut self) -> servo_agent_sdk::Result<ExitStatus> {
            if let Some(gate) = &self.gate {
                gate.notified().await;
            }
            self.waits.fetch_add(1, Ordering::SeqCst);
            Ok(ExitStatus {
                code: Some(0),
                signal: None,
            })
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
}
