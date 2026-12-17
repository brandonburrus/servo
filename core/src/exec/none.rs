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
        SandboxPosture {
            executor: self.id().to_owned(),
            available: true,
            sandboxed: false,
            summary: "no sandbox: commands run with your files and your network".to_owned(),
            workspace: Some(self.context.workspace.clone()),
            writable_paths: Vec::new(),
            protected_paths: Vec::new(),
            // This executor enforces no network rules, whatever was configured.
            network: NetworkPolicy {
                mode: NetworkMode::Open,
                allow: Vec::new(),
                deny: Vec::new(),
            },
            egress_broker: None,
            hosted_boundary_outside_containment: false,
            escalation_grants: 0,
        }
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
mod tests {
    use servo_agent_sdk::HostPort;

    use super::*;

    #[test]
    fn the_executor_says_it_confines_nothing() {
        let executor = LocalExecutor::new();
        assert_eq!(executor.id(), DEFAULT_SANDBOX_MODE);
        let info = executor.info();
        assert!(!info.sandboxed, "commands run with the user's own files");
        assert!(info.summary.contains("no sandbox"), "{info:?}");
    }

    #[test]
    fn the_posture_reports_the_network_the_executor_actually_enforces() {
        let mut context = ExecutorContext::new(std::env::temp_dir());
        let enforced = NetworkPolicy {
            mode: NetworkMode::Open,
            allow: Vec::new(),
            deny: Vec::new(),
        };
        for policy in [
            NetworkPolicy::default(),
            NetworkPolicy {
                mode: NetworkMode::Allowlist,
                allow: vec![HostPort::parse("api.example.com:443").expect("a valid allow rule")],
                deny: vec![HostPort::parse("blocked.example.com").expect("a valid deny rule")],
            },
        ] {
            context.policy = policy;
            let posture = LocalExecutor::with_context(context.clone()).posture();
            assert!(!posture.sandboxed);
            assert_eq!(
                posture.network, enforced,
                "the none executor enforces no configured network rules"
            );
        }
    }
}
