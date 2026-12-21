//! The `none` executor: an ordinary child process, confined by nothing.
//!
//! This is what `sandbox.mode = "none"` selects on Linux. It keeps the process
//! group guard and reap machinery in the SDK so sandbox plugins share it.

#[cfg(unix)]
use std::path::Path;

#[cfg(not(unix))]
use servo_agent_sdk::Error;
#[cfg(unix)]
use servo_agent_sdk::ProcessExecutor;
use servo_agent_sdk::{
    Executor, ExecutorContext, ExecutorFactory, ExecutorInfo, NetworkMode, NetworkPolicy, Reaped,
    Result, SandboxPosture, SpawnSpec,
};

use crate::config::DEFAULT_SANDBOX_MODE;

/// The unconfined executor: commands run as ordinary child processes.
#[derive(Clone, Debug)]
pub struct LocalExecutor {
    #[cfg(unix)]
    inner: ProcessExecutor,
    context: ExecutorContext,
}

impl Default for LocalExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalExecutor {
    /// A new executor. It holds no state; every command is independent.
    #[must_use]
    pub fn new() -> Self {
        let context = ExecutorContext::new(
            std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
            None,
            None,
            None,
            std::env::temp_dir(),
        );
        Self::with_context(context)
    }

    /// The unconfined executor, described by the context it runs commands for.
    #[must_use]
    pub fn with_context(context: ExecutorContext) -> Self {
        Self {
            #[cfg(unix)]
            inner: ProcessExecutor::new(
                DEFAULT_SANDBOX_MODE,
                ExecutorInfo::new(
                    false,
                    "no sandbox: commands run with your files and your network",
                ),
            ),
            context,
        }
    }
}

impl Executor for LocalExecutor {
    fn id(&self) -> &str {
        DEFAULT_SANDBOX_MODE
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(
            false,
            "no sandbox: commands run with your files and your network",
        )
    }

    fn posture(&self) -> SandboxPosture {
        SandboxPosture::new(
            self.id().to_owned(),
            true,
            false,
            "no sandbox: commands run with your files and your network".to_owned(),
            Some(self.context.workspace.clone()),
            Vec::new(),
            Vec::new(),
            NetworkPolicy {
                mode: NetworkMode::Open,
                allow: Vec::new(),
                deny: Vec::new(),
            },
            None,
            false,
            0,
        )
    }

    #[cfg(unix)]
    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn servo_agent_sdk::ExecChild>> {
        self.inner.spawn(spec)
    }

    #[cfg(not(unix))]
    fn spawn(&self, _spec: SpawnSpec) -> Result<Box<dyn servo_agent_sdk::ExecChild>> {
        Err(Error::Invalid(
            "the none executor is unavailable: this build has no process executor".to_owned(),
        ))
    }

    #[cfg(unix)]
    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.inner.reap(guard)
    }

    #[cfg(not(unix))]
    fn reap(&self, _guard: &Path) -> Result<Reaped> {
        Ok(Reaped::Gone)
    }
}

/// The factory for the built-in `none` executor.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LocalExecutorFactory;

impl ExecutorFactory for LocalExecutorFactory {
    fn id(&self) -> &str {
        DEFAULT_SANDBOX_MODE
    }

    fn availability(&self) -> std::result::Result<(), String> {
        Ok(())
    }

    fn create(&self, context: &ExecutorContext) -> Result<std::sync::Arc<dyn Executor>> {
        Ok(std::sync::Arc::new(LocalExecutor::with_context(
            context.clone(),
        )))
    }
}

#[cfg(test)]
mod tests;
