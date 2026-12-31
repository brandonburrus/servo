//! An executor that can be told to start everything without a network.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_sdk::{
    Capabilities, Denial, ExecChild, Executor, ExecutorInfo, Listener, NetworkMode, Reaped, Result,
    SandboxPosture, SpawnSpec,
};

/// Starts what `inner` starts, without a network while `offline` says so.
pub struct Offline {
    inner: Arc<dyn Executor>,
    offline: Arc<AtomicBool>,
}

impl std::fmt::Debug for Offline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offline")
            .field("inner", &self.inner.id())
            .field("offline", &self.offline)
            .finish()
    }
}

impl Offline {
    #[must_use]
    pub fn new(inner: Arc<dyn Executor>, offline: Arc<AtomicBool>) -> Self {
        Self { inner, offline }
    }

    fn is_on(&self) -> bool {
        self.offline.load(Ordering::SeqCst)
    }
}

impl Executor for Offline {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn info(&self) -> ExecutorInfo {
        self.inner.info()
    }

    fn posture(&self) -> SandboxPosture {
        let mut posture = self.inner.posture();
        if posture.sandboxed && self.is_on() {
            posture.network.mode = NetworkMode::Off;
            posture.egress_broker = None;
        }
        posture
    }

    fn runs_programs(&self) -> bool {
        self.inner.runs_programs()
    }

    fn spawn(&self, mut spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        spec.offline |= self.is_on();
        self.inner.spawn(spec)
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.inner.reap(guard)
    }

    fn prepare(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.inner.prepare()
    }

    fn grant_for(&self, denials: &[Denial]) -> Option<Capabilities> {
        let mut grant = self.inner.grant_for(denials)?;
        // The rerun is offline as well, so a question about the network would lead nowhere.
        if self.is_on() {
            grant.network = None;
        }
        (!grant.is_empty()).then_some(grant)
    }

    fn listening(&self, ports: &[u16]) -> Result<Vec<Listener>> {
        self.inner.listening(ports)
    }
}

#[cfg(test)]
mod tests;
