//! One owner for a spawned command's process group and its guard record.
//!
//! An executor only spawns, signals and waits. Deciding when to stop a child,
//! reaping it on a dropped call, and reserving a record name safely is shared
//! by every command path so none of it can drift between them.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use servo_agent_plugin_sdk::{Denial, Error, ExecChild, ExitStatus, ProcessSignal, Signal};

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

    /// The child's standard error, when the spec asked for it apart.
    pub(crate) fn errors(&mut self) -> Option<Box<dyn tokio::io::AsyncRead + Send + Unpin>> {
        self.child_mut().errors()
    }

    /// Signal the child's whole process group.
    pub(crate) fn signal_group(&self, signal: Signal) -> servo_agent_plugin_sdk::Result<()> {
        self.child
            .as_ref()
            .expect("the supervisor still owns its child")
            .signal_group(signal)
    }

    /// Wait for the child to exit.
    pub(crate) async fn wait(&mut self) -> servo_agent_plugin_sdk::Result<ExitStatus> {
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
    ///
    /// The child exiting does not end its group. A shell starts what it puts in the
    /// background with SIGINT ignored, so the rest of the group is killed then too.
    /// That signal usually finds nobody, which is no failure.
    pub(crate) async fn stop(
        &mut self,
        grace: std::time::Duration,
    ) -> servo_agent_plugin_sdk::Result<ExitStatus> {
        let _ = self.signal_group(Signal::Int);
        if let Ok(status) = tokio::time::timeout(grace, self.wait()).await {
            let _ = self.signal_group(Signal::Kill);
            return status;
        }
        self.signal_group(Signal::Kill)?;
        self.wait().await
    }

    /// What signals the group for as long as it runs, whoever waits for it.
    pub(crate) fn signal_handle(&self) -> Option<Arc<dyn ProcessSignal>> {
        self.child.as_ref().and_then(|child| child.signal_handle())
    }

    /// Keep the record of the group at `path` from here on.
    ///
    /// It is renamed, so there is one record at every moment, with the time that the
    /// command started.
    pub(crate) fn move_guard(&mut self, path: &Path) -> servo_agent_plugin_sdk::Result<()> {
        match &self.guard {
            Some(guard) => std::fs::rename(guard, path).map_err(|error| {
                Error::Process(format!("its process record could not be moved: {error}"))
            })?,
            None => self
                .child
                .as_ref()
                .expect("the supervisor still owns its child")
                .guard(path)?,
        }
        self.guard = Some(path.to_path_buf());
        Ok(())
    }

    /// Let go of a running child, which whoever takes it has to wait for and whose
    /// record is theirs to remove.
    pub(crate) fn release(mut self) -> Box<dyn ExecChild> {
        self.guard = None;
        self.child
            .take()
            .expect("the supervisor still owns its child")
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
mod tests;
