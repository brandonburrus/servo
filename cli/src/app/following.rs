//! The executor of a session nothing reloads.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::{
    Capabilities, Denial, Error, ExecChild, Executor, ExecutorInfo, FileRule, Reaped, Result,
    SandboxPosture, SpawnSpec,
};

/// Makes an executor that guards these files.
pub(crate) type Make = Box<dyn Fn(Vec<FileRule>) -> Result<Arc<dyn Executor>> + Send + Sync>;
/// The files to guard now.
pub(crate) type InForce = Box<dyn Fn() -> Result<Vec<FileRule>> + Send + Sync>;

/// An executor keeps the file entries it was made with, and a reload gives the
/// session that reloads a new one. An agent is never reloaded, so its executor is
/// made again here when the entries have changed, and a change holds from its next
/// command.
pub(crate) struct Following {
    id: String,
    in_force: InForce,
    make: Make,
    made: Mutex<Made>,
}

struct Made {
    rules: Vec<FileRule>,
    executor: Arc<dyn Executor>,
    /// Why the entries in force cannot be kept. Nothing starts while that is so.
    broken: Option<String>,
    /// Those made before, which still serve the network of what they started.
    earlier: Vec<Arc<dyn Executor>>,
}

impl Following {
    /// Start with `executor`, which guards `rules`.
    pub(crate) fn new(
        rules: Vec<FileRule>,
        executor: Arc<dyn Executor>,
        in_force: InForce,
        make: Make,
    ) -> Self {
        Self {
            id: executor.id().to_owned(),
            in_force,
            make,
            made: Mutex::new(Made {
                rules,
                executor,
                broken: None,
                earlier: Vec::new(),
            }),
        }
    }

    fn made(&self) -> MutexGuard<'_, Made> {
        self.made.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn current(&self) -> Arc<dyn Executor> {
        Arc::clone(&self.made().executor)
    }

    fn catch_up(&self) {
        let mut made = self.made();
        let changed = (self.in_force)().and_then(|rules| {
            if rules == made.rules {
                return Ok(None);
            }
            (self.make)(rules.clone()).map(|executor| Some((rules, executor)))
        });
        match changed {
            Ok(changed) => {
                made.broken = None;
                if let Some((rules, executor)) = changed {
                    let before = std::mem::replace(&mut made.executor, executor);
                    made.earlier.push(before);
                    made.rules = rules;
                }
            }
            Err(error) => made.broken = Some(error.to_string()),
        }
    }
}

impl Executor for Following {
    fn id(&self) -> &str {
        &self.id
    }

    fn info(&self) -> ExecutorInfo {
        self.current().info()
    }

    fn posture(&self) -> SandboxPosture {
        self.current().posture()
    }

    fn runs_programs(&self) -> bool {
        self.current().runs_programs()
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        let made = self.made();
        if let Some(why) = &made.broken {
            return Err(Error::Invalid(format!(
                "the permissions.files entries cannot be kept: {why}"
            )));
        }
        let executor = Arc::clone(&made.executor);
        drop(made);
        executor.spawn(spec)
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.current().reap(guard)
    }

    /// Every caller awaits this before [`spawn`](Executor::spawn), so it is where
    /// the entries are looked at.
    fn prepare(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.catch_up();
        let executor = self.current();
        Box::pin(async move { executor.prepare().await })
    }

    fn grant_for(&self, denials: &[Denial]) -> Option<Capabilities> {
        self.current().grant_for(denials)
    }
}

#[cfg(test)]
mod tests;
