//! Asking the configured `worktree_remove` hooks where no session is open: for `servo
//! worktree rm`, and for the worktree of a session that is deleted.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use servo_agent_core::{
    HandlersRun, PluginSet, PromptSetup, RedactionBoundary, SandboxConfig, run_handlers,
};
use servo_agent_sdk::signals::SignalWatcher;
use servo_agent_sdk::{HookPayload, HookPoint, RegisteredHook};

use crate::args::Fail;
use crate::assemble::effective_hook_timeouts;
use crate::blocking::block_on;
use crate::sandbox::{Bare, SandboxPaths};

/// The hooks a config names, and what asking them takes.
pub(crate) struct BareHooks {
    hooks: Vec<RegisteredHook>,
    timeouts: BTreeMap<String, Duration>,
    redaction: RedactionBoundary,
    /// Makes what the programs of a project run in, for the folder it is given.
    confines: Confines,
}

/// It is asked for only when there is a hook to run.
pub(crate) type Confines = Box<dyn Fn(&Path) -> Result<Bare, Fail> + Send + Sync>;

/// A worktree that is about to be removed.
pub(crate) struct Removal<'a> {
    pub(crate) path: &'a Path,
    pub(crate) branch: Option<&'a str>,
    /// Where Servo makes worktrees.
    pub(crate) root: Option<PathBuf>,
    /// The folder the command was run in, or the repository when it was run elsewhere.
    pub(crate) cwd: &'a Path,
}

/// What the hooks said.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Said {
    /// None of them is against it.
    Go,
    /// One of them is, for this reason.
    Blocked(String),
    /// The process was told to stop before they had all answered.
    Interrupted,
}

impl BareHooks {
    /// The hooks of `setup`. The programs of a project run in what `sandbox` describes, with
    /// what may be handed on of `env`.
    pub(crate) fn of(
        setup: &PromptSetup,
        plugins: &Arc<PluginSet>,
        sandbox: SandboxConfig,
        paths: SandboxPaths,
        env: BTreeMap<String, String>,
    ) -> Self {
        let sensitive = setup.sensitive_values.clone();
        let set = Arc::clone(plugins);
        let confines = move |cwd: &Path| {
            let cwd = cwd.to_path_buf();
            let paths = SandboxPaths {
                cwd,
                ..paths.clone()
            };
            Bare::new(&set, &sandbox, &paths, &env, &sensitive)
        };
        Self {
            hooks: plugins.hooks().to_vec(),
            timeouts: effective_hook_timeouts(plugins, &setup.plugins),
            redaction: plugins
                .redaction()
                .with_seeds(setup.sensitive_values.iter()),
            confines: Box::new(confines),
        }
    }

    /// Whether anything is configured for `point`.
    pub(crate) fn has(&self, point: HookPoint) -> bool {
        self.hooks.iter().any(|hook| hook.point() == point)
    }

    /// Ask whether `removal` may go on. What failed is added to `faults`, a line each: a
    /// hook that fails blocks nothing.
    pub(crate) fn may_remove(&self, removal: Removal<'_>, faults: &mut Vec<String>) -> Said {
        let point = HookPoint::WorktreeRemove;
        // Without a hook, nothing here should touch how the process takes a signal.
        if !self.has(point) {
            return Said::Go;
        }
        let mut payload = HookPayload::new(point);
        payload.path = Some(removal.path.display().to_string());
        payload.root = removal.root.map(|root| root.display().to_string());
        payload.branch = removal.branch.map(str::to_owned);
        // Without it a project's program does not run, and its handler says so.
        let bare = (self.confines)(removal.cwd);
        let confinement = bare.as_ref().ok().map(|bare| bare.confinement.clone());
        let asked = block_on(async {
            let mut signals = SignalWatcher::install();
            let told_to_stop = async {
                match &mut signals {
                    Some(signals) => signals.recv().await,
                    None => None,
                }
            };
            let asking = run_handlers(
                &self.hooks,
                &self.timeouts,
                payload,
                removal.cwd,
                &self.redaction,
                confinement,
            );
            // A hook runs in a process group of its own, so a Ctrl+C does not reach it.
            // Giving up on the answer ends it.
            tokio::select! {
                biased;
                Some(_) = told_to_stop => None,
                run = asking => Some(run),
            }
        });
        let Some(HandlersRun {
            verdict,
            faults: failed,
        }) = asked
        else {
            return Said::Interrupted;
        };
        if let (Err(fail), false) = (&bare, failed.is_empty()) {
            faults.push(fail.problem().to_owned());
        }
        faults.extend(failed.into_iter().map(|fault| {
            format!(
                "the {point} hook {} failed, so it had no say: {}",
                fault.handler, fault.message
            )
        }));
        match verdict.reason() {
            None => Said::Go,
            Some(reason) if reason.trim().is_empty() => {
                Said::Blocked("it gave no reason".to_owned())
            }
            Some(reason) => Said::Blocked(reason.to_owned()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
